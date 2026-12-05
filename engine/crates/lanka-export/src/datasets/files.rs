//! File writers of a dataset export (blocking I/O; the caller runs them on
//! the blocking pool): observations to Parquet and gzipped CSV in one pass,
//! features to a gzipped GeoJSON `FeatureCollection`.
//!
//! The observation table is the logical record of 02 §4 in long form, one
//! row per observation, sorted by `(indicator, geo, period, dims)`:
//!
//! | column | type | |
//! |---|---|---|
//! | `dataset` … `time_start` | | see [`columns`] |
//! | `dim_<id>` | string | one column per dimension the version uses, sorted by id; empty when the row does not carry it |
//! | `value` … `obs_id` | | see [`columns`] |
//!
//! Dimensions are expanded into columns (`dim_sex`, `dim_age`) rather than a
//! map: that is what pandas, DuckDB, R and spreadsheets read without help,
//! and the `dim_` prefix keeps them apart from the fixed columns.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use arrow_array::{
    ArrayRef, Date32Array, Float64Array, Int16Array, Int64Array, RecordBatch, StringArray,
};
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use chrono::NaiveDate;
use flate2::Compression as GzLevel;
use flate2::write::GzEncoder;
use parquet::arrow::ArrowWriter;
use parquet::basic::{Compression, ZstdLevel};
use parquet::file::metadata::KeyValue;
use parquet::file::properties::WriterProperties;

/// Rows per Parquet row group (and per write batch).
pub const ROW_GROUP: usize = 131_072;

/// One column of the observation table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    /// Frictionless type: string | integer | number | date
    pub ftype: &'static str,
    pub description: String,
}

const HEAD: [(&str, &str, &str); 6] = [
    ("dataset", "string", "Dataset id"),
    ("indicator", "string", "Indicator id"),
    (
        "geo",
        "string",
        "Geography code: an admin p-code, or `scheme:code` for other schemes",
    ),
    (
        "geo_level",
        "integer",
        "Level of the geography within its scheme (admin: 0 country … 4 GN division)",
    ),
    (
        "period",
        "string",
        "Reference period in the model's syntax (`2024`, `2024-03`, `2024-Q1`, `2024/25`, `2024-Maha`)",
    ),
    ("time_start", "date", "First day of the period (ISO 8601)"),
];

const TAIL: [(&str, &str, &str); 9] = [
    (
        "value",
        "number",
        "The value in `unit` × 10^`unit_mult`; empty when missing or suppressed",
    ),
    (
        "unit",
        "string",
        "Unit of measure (UCUM; ISO 4217 for money)",
    ),
    ("unit_mult", "integer", "Power of ten applied to `value`"),
    (
        "lo",
        "number",
        "Lower bound of the interval (estimated indicators)",
    ),
    (
        "hi",
        "number",
        "Upper bound of the interval (estimated indicators)",
    ),
    (
        "basis",
        "string",
        "How the value came to exist: reported | computed | estimated | forecast",
    ),
    (
        "status",
        "string",
        "State of the value: normal | provisional | revised | break | low_reliability | missing | nil | suppressed",
    ),
    (
        "flags",
        "string",
        "Quality and method flags, `;`-separated names (02 §4); empty when none",
    ),
    (
        "obs_id",
        "integer",
        "Observation id: `/v2/observations/{obs_id}/provenance` explains the value",
    ),
];

/// The table's columns for a version using dimensions `dims` (sorted ids).
#[must_use]
pub fn columns(dims: &[String]) -> Vec<Column> {
    let col = |(n, t, d): &(&str, &'static str, &str)| Column {
        name: (*n).to_owned(),
        ftype: t,
        description: (*d).to_owned(),
    };
    HEAD.iter()
        .map(col)
        .chain(dims.iter().map(|d| Column {
            name: format!("dim_{d}"),
            ftype: "string",
            description: format!("Code of dimension `{d}`"),
        }))
        .chain(TAIL.iter().map(col))
        .collect()
}

/// One observation, ready to write (codes rendered, value rounded).
#[derive(Debug, Clone, PartialEq)]
pub struct ObsOut {
    pub indicator: String,
    pub geo: String,
    pub geo_level: i16,
    pub period: String,
    pub time_start: NaiveDate,
    /// Aligned with the writer's dimension list.
    pub dims: Vec<Option<String>>,
    pub value: Option<f64>,
    pub unit: Option<String>,
    pub unit_mult: i16,
    pub lo: Option<f64>,
    pub hi: Option<f64>,
    pub basis: &'static str,
    pub status: &'static str,
    pub flags: Option<String>,
    pub obs_id: i64,
}

fn arrow_type(ftype: &str) -> DataType {
    match ftype {
        "integer" => DataType::Int64,
        "number" => DataType::Float64,
        "date" => DataType::Date32,
        _ => DataType::Utf8,
    }
}

fn schema(cols: &[Column]) -> Schema {
    Schema::new(
        cols.iter()
            .map(|c| {
                let t = match c.name.as_str() {
                    "geo_level" | "unit_mult" => DataType::Int16,
                    _ => arrow_type(c.ftype),
                };
                let required = matches!(
                    c.name.as_str(),
                    "dataset"
                        | "indicator"
                        | "geo"
                        | "geo_level"
                        | "period"
                        | "time_start"
                        | "unit_mult"
                        | "basis"
                        | "status"
                        | "obs_id"
                );
                Field::new(&c.name, t, !required)
            })
            .collect::<Vec<_>>(),
    )
}

fn days(d: NaiveDate) -> i32 {
    let epoch = NaiveDate::from_ymd_opt(1970, 1, 1).unwrap_or_default();
    i32::try_from((d - epoch).num_days()).unwrap_or(i32::MIN)
}

/// RFC 4180 field: quoted when it holds a comma, quote or line break.
#[must_use]
pub fn csv_field(s: &str) -> std::borrow::Cow<'_, str> {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\"")).into()
    } else {
        s.into()
    }
}

fn num(v: Option<f64>) -> String {
    v.map(|x| x.to_string()).unwrap_or_default()
}

/// Writes `data.parquet` and `data.csv.gz` side by side.
pub struct ObsWriter {
    dataset: String,
    ndims: usize,
    schema: SchemaRef,
    parquet: ArrowWriter<BufWriter<File>>,
    csv: GzEncoder<BufWriter<File>>,
    rows: u64,
}

impl ObsWriter {
    /// `kv` goes into the Parquet footer (`ldl:` keys: dataset, dsv, licence…).
    pub fn create(
        dir: &Path,
        dataset: &str,
        dims: &[String],
        kv: Vec<(String, String)>,
    ) -> Result<Self> {
        let cols = columns(dims);
        let schema: SchemaRef = Arc::new(schema(&cols));
        let props = WriterProperties::builder()
            .set_compression(Compression::ZSTD(ZstdLevel::try_new(9)?))
            .set_created_by("lanka-data-layer bulk export v1".to_owned())
            .set_key_value_metadata(Some(
                kv.into_iter().map(|(k, v)| KeyValue::new(k, v)).collect(),
            ))
            .set_max_row_group_row_count(Some(ROW_GROUP))
            .build();
        let pq = File::create(dir.join("data.parquet")).context("creating data.parquet")?;
        let parquet = ArrowWriter::try_new(
            BufWriter::with_capacity(1 << 20, pq),
            Arc::clone(&schema),
            Some(props),
        )?;
        let csv = File::create(dir.join("data.csv.gz")).context("creating data.csv.gz")?;
        let mut csv = GzEncoder::new(BufWriter::with_capacity(1 << 20, csv), GzLevel::new(9));
        let header: Vec<String> = cols.iter().map(|c| c.name.clone()).collect();
        csv.write_all(header.join(",").as_bytes())?;
        csv.write_all(b"\r\n")?;
        Ok(Self {
            dataset: dataset.to_owned(),
            ndims: dims.len(),
            schema,
            parquet,
            csv,
            rows: 0,
        })
    }

    pub fn write(&mut self, rows: &[ObsOut]) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let strs = |f: &dyn Fn(&ObsOut) -> Option<&str>| -> ArrayRef {
            Arc::new(rows.iter().map(f).collect::<StringArray>())
        };
        let f64s = |f: &dyn Fn(&ObsOut) -> Option<f64>| -> ArrayRef {
            Arc::new(rows.iter().map(f).collect::<Float64Array>())
        };
        let mut arrays: Vec<ArrayRef> = vec![
            Arc::new(StringArray::from_iter_values(std::iter::repeat_n(
                self.dataset.as_str(),
                rows.len(),
            ))),
            strs(&|r| Some(r.indicator.as_str())),
            strs(&|r| Some(r.geo.as_str())),
            Arc::new(Int16Array::from_iter_values(
                rows.iter().map(|r| r.geo_level),
            )),
            strs(&|r| Some(r.period.as_str())),
            Arc::new(Date32Array::from_iter_values(
                rows.iter().map(|r| days(r.time_start)),
            )),
        ];
        for i in 0..self.ndims {
            arrays.push(strs(&|r| r.dims.get(i).and_then(|d| d.as_deref())));
        }
        arrays.extend([
            f64s(&|r| r.value),
            strs(&|r| r.unit.as_deref()),
            Arc::new(Int16Array::from_iter_values(
                rows.iter().map(|r| r.unit_mult),
            )) as ArrayRef,
            f64s(&|r| r.lo),
            f64s(&|r| r.hi),
            strs(&|r| Some(r.basis)),
            strs(&|r| Some(r.status)),
            strs(&|r| r.flags.as_deref()),
            Arc::new(Int64Array::from_iter_values(rows.iter().map(|r| r.obs_id))),
        ]);
        let batch = RecordBatch::try_new(Arc::clone(&self.schema), arrays)?;
        self.parquet.write(&batch)?;

        let mut line = String::with_capacity(256);
        for r in rows {
            line.clear();
            for s in [
                self.dataset.as_str(),
                &r.indicator,
                &r.geo,
                &r.geo_level.to_string(),
                &r.period,
                &r.time_start.format("%Y-%m-%d").to_string(),
            ] {
                line.push_str(&csv_field(s));
                line.push(',');
            }
            for i in 0..self.ndims {
                if let Some(Some(d)) = r.dims.get(i) {
                    line.push_str(&csv_field(d));
                }
                line.push(',');
            }
            for s in [
                num(r.value),
                r.unit
                    .as_deref()
                    .map(|u| csv_field(u).into_owned())
                    .unwrap_or_default(),
                r.unit_mult.to_string(),
                num(r.lo),
                num(r.hi),
                r.basis.to_owned(),
                r.status.to_owned(),
                r.flags.clone().unwrap_or_default(),
            ] {
                line.push_str(&s);
                line.push(',');
            }
            line.push_str(&r.obs_id.to_string());
            line.push_str("\r\n");
            self.csv.write_all(line.as_bytes())?;
        }
        self.rows += rows.len() as u64;
        Ok(())
    }

    /// Closes both files (fsynced); returns the row count.
    pub fn finish(self) -> Result<u64> {
        let pq = self.parquet.into_inner()?;
        pq.into_inner()
            .map_err(|e| anyhow::anyhow!("flushing data.parquet: {}", e.error()))?
            .sync_all()?;
        let csv = self.csv.finish()?;
        csv.into_inner()
            .map_err(|e| anyhow::anyhow!("flushing data.csv.gz: {}", e.error()))?
            .sync_all()?;
        Ok(self.rows)
    }
}

/// Writes `features.geojson.gz`: one `FeatureCollection`, a feature per line.
pub struct GeoJsonWriter {
    gz: GzEncoder<BufWriter<File>>,
    n: u64,
}

impl GeoJsonWriter {
    pub fn create(path: &Path) -> Result<Self> {
        let f = File::create(path).with_context(|| format!("creating {}", path.display()))?;
        let mut gz = GzEncoder::new(BufWriter::with_capacity(1 << 20, f), GzLevel::new(9));
        gz.write_all(br#"{"type":"FeatureCollection","features":["#)?;
        Ok(Self { gz, n: 0 })
    }

    /// Each item is one GeoJSON `Feature` object as text.
    pub fn write(&mut self, features: &[String]) -> Result<()> {
        for f in features {
            self.gz
                .write_all(if self.n == 0 { b"\n" } else { b",\n" })?;
            self.gz.write_all(f.as_bytes())?;
            self.n += 1;
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<u64> {
        self.gz.write_all(b"\n]}\n")?;
        self.gz
            .finish()?
            .into_inner()
            .map_err(|e| anyhow::anyhow!("flushing features.geojson.gz: {}", e.error()))?
            .sync_all()?;
        Ok(self.n)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use arrow_array::Array;
    use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;

    use super::*;

    fn row(ind: &str, geo: &str, sex: Option<&str>, v: Option<f64>) -> ObsOut {
        ObsOut {
            indicator: ind.into(),
            geo: geo.into(),
            geo_level: 2,
            period: "2024".into(),
            time_start: NaiveDate::from_ymd_opt(2024, 1, 1).unwrap_or_default(),
            dims: vec![sex.map(Into::into)],
            value: v,
            unit: Some("{person}".into()),
            unit_mult: 0,
            lo: None,
            hi: None,
            basis: "reported",
            status: if v.is_some() { "normal" } else { "missing" },
            flags: (geo == "LK12").then(|| "OCR;SMALL_N".to_owned()),
            obs_id: 7,
        }
    }

    fn tmpdir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("lanka-export-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap_or_else(|e| panic!("{e}"));
        d
    }

    #[test]
    fn columns_expand_dims_between_head_and_tail() {
        let names: Vec<String> = columns(&["age".into(), "sex".into()])
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(
            names,
            [
                "dataset",
                "indicator",
                "geo",
                "geo_level",
                "period",
                "time_start",
                "dim_age",
                "dim_sex",
                "value",
                "unit",
                "unit_mult",
                "lo",
                "hi",
                "basis",
                "status",
                "flags",
                "obs_id"
            ]
        );
    }

    #[test]
    fn parquet_and_csv_hold_the_same_rows() {
        let dir = tmpdir("obs");
        let mut w = ObsWriter::create(
            &dir,
            "ds-a",
            &["sex".into()],
            vec![("ldl:dsv".into(), "dsv_1".into())],
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let rows = vec![
            row("x.pop", "LK11", Some("F"), Some(1.5)),
            row("x.pop", "LK12", None, None),
            row("x.pop", "LK13, \"A\"", Some("M"), Some(2_375_415.0)),
        ];
        w.write(&rows).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(w.finish().unwrap_or_default(), 3);

        let mut csv = String::new();
        flate2::read::GzDecoder::new(
            File::open(dir.join("data.csv.gz")).unwrap_or_else(|e| panic!("{e}")),
        )
        .read_to_string(&mut csv)
        .unwrap_or_else(|e| panic!("{e}"));
        let lines: Vec<&str> = csv.split("\r\n").collect();
        assert_eq!(
            lines[0],
            "dataset,indicator,geo,geo_level,period,time_start,dim_sex,value,unit,unit_mult,lo,hi,basis,status,flags,obs_id"
        );
        assert_eq!(
            lines[1],
            "ds-a,x.pop,LK11,2,2024,2024-01-01,F,1.5,{person},0,,,reported,normal,,7"
        );
        assert_eq!(
            lines[2],
            "ds-a,x.pop,LK12,2,2024,2024-01-01,,,{person},0,,,reported,missing,OCR;SMALL_N,7"
        );
        assert!(lines[3].starts_with("ds-a,x.pop,\"LK13, \"\"A\"\"\",2,"));
        assert!(lines[3].contains(",M,2375415,"));
        assert_eq!(lines[4], "");

        let f = File::open(dir.join("data.parquet")).unwrap_or_else(|e| panic!("{e}"));
        let b = ParquetRecordBatchReaderBuilder::try_new(f).unwrap_or_else(|e| panic!("{e}"));
        let kv = b
            .metadata()
            .file_metadata()
            .key_value_metadata()
            .cloned()
            .unwrap_or_default();
        assert!(
            kv.iter()
                .any(|k| k.key == "ldl:dsv" && k.value.as_deref() == Some("dsv_1"))
        );
        let batches: Vec<RecordBatch> = b
            .build()
            .unwrap_or_else(|e| panic!("{e}"))
            .collect::<std::result::Result<_, _>>()
            .unwrap_or_else(|e| panic!("{e}"));
        let batch = &batches[0];
        assert_eq!(batch.num_rows(), 3);
        let v = batch
            .column_by_name("value")
            .and_then(|c| c.as_any().downcast_ref::<Float64Array>().cloned())
            .unwrap_or_else(|| panic!("value"));
        assert_eq!(v.value(0), 1.5);
        assert!(v.is_null(1));
        let sex = batch
            .column_by_name("dim_sex")
            .and_then(|c| c.as_any().downcast_ref::<StringArray>().cloned())
            .unwrap_or_else(|| panic!("dim_sex"));
        assert_eq!(sex.value(0), "F");
        assert!(sex.is_null(1));
        let ts = batch
            .column_by_name("time_start")
            .and_then(|c| c.as_any().downcast_ref::<Date32Array>().cloned())
            .unwrap_or_else(|| panic!("time_start"));
        assert_eq!(ts.value(0), 19_723); // 2024-01-01
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn geojson_is_one_feature_collection() {
        let dir = tmpdir("geojson");
        let p = dir.join("features.geojson.gz");
        let mut w = GeoJsonWriter::create(&p).unwrap_or_else(|e| panic!("{e}"));
        w.write(&[
            r#"{"type":"Feature","properties":{"a":1},"geometry":{"type":"Point","coordinates":[80,7]}}"#.into(),
            r#"{"type":"Feature","properties":{"a":2},"geometry":null}"#.into(),
        ])
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(w.finish().unwrap_or_default(), 2);
        let mut s = String::new();
        flate2::read::GzDecoder::new(File::open(&p).unwrap_or_else(|e| panic!("{e}")))
            .read_to_string(&mut s)
            .unwrap_or_else(|e| panic!("{e}"));
        let v: serde_json::Value = serde_json::from_str(&s).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(v["type"], "FeatureCollection");
        assert_eq!(v["features"].as_array().map(Vec::len), Some(2));
        let empty = dir.join("empty.geojson.gz");
        let w = GeoJsonWriter::create(&empty).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(w.finish().unwrap_or(9), 0);
        let mut s = String::new();
        flate2::read::GzDecoder::new(File::open(&empty).unwrap_or_else(|e| panic!("{e}")))
            .read_to_string(&mut s)
            .unwrap_or_else(|e| panic!("{e}"));
        let v: serde_json::Value = serde_json::from_str(&s).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(v["features"], serde_json::json!([]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

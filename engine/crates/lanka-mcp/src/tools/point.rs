//! `analyze_point`: everything known at one location — the admin units
//! (`query::reverse`, through the server's grid fast path), the value of
//! every served grid layer in the point's cell and the population within a
//! radius (the server's mapped grids: the set `/v2/point` and `/v2/radius`
//! read), and the nearest facilities (`features::nearest`).

use lanka_core::Catalog;
use lanka_core::features::{self, NearestQuery};
use lanka_core::query;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::places::level_label;
use super::{Caller, parse};
use crate::McpContext;
use crate::out::{Next, Out, ToolError, num, value_text};

/// A served grid layer's value in the point's cell (as `/v2/point`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GridValue {
    pub layer: String,
    pub period: String,
    pub dataset: String,
    pub indicator: Option<String>,
    pub dims: String,
    pub unit: String,
    /// `null` = no data in this cell.
    pub value: Option<f64>,
}

/// A count layer summed over the cells within a radius (as `/v2/radius`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GridRadius {
    pub layer: String,
    pub period: String,
    pub dataset: String,
    pub unit: String,
    pub km: f64,
    /// `sum` for count layers.
    pub stat: String,
    pub value: Option<f64>,
    /// Cells whose centre lies within the radius …
    pub cells: u64,
    /// … of which have data.
    pub cells_with_data: u64,
    pub area_km2: f64,
}

/// What the grids hold at a point.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct GridProbe {
    pub cell_id: u32,
    pub values: Vec<GridValue>,
    /// The modelled population within the radius (WorldPop), when mapped.
    pub population: Option<GridRadius>,
}

/// Facility datasets whose nearest features are listed, when published.
pub const FACILITIES: [(&str, &str); 2] =
    [("osm-hospitals", "hospitals"), ("osm-schools", "schools")];
/// The follow-up dataset for other amenities.
const AMENITIES: &str = "osm-pois-amenities";
/// Nearest features per facility dataset.
const NEAREST_PER_DATASET: i64 = 3;
/// Default and maximum radius, km.
const DEFAULT_RADIUS_KM: f64 = 5.0;

pub fn schema() -> Value {
    super::schema(
        json!({
            "lat": { "type": "number", "minimum": -90, "maximum": 90, "description": "Latitude (WGS84)" },
            "lon": { "type": "number", "minimum": -180, "maximum": 180, "description": "Longitude (WGS84)" },
            "radius_km": { "type": "number", "exclusiveMinimum": 0, "maximum": 50, "description": "Radius for the population count and the facility search, km (default 5, at most 50)" }
        }),
        &["lat", "lon"],
    )
}

#[derive(Deserialize)]
struct Args {
    lat: f64,
    lon: f64,
    radius_km: Option<f64>,
}

fn unit_row(cat: &Catalog, u: &query::AreaRef) -> Value {
    json!({
        "pcode": u.pcode, "level": u.level, "level_name": level_label(cat, u.level),
        "name_en": u.name_en, "name_si": u.name_si, "name_ta": u.name_ta,
    })
}

pub async fn analyze_point(
    ctx: &McpContext,
    cat: &Catalog,
    args: Value,
    _caller: &Caller,
) -> Result<Out, ToolError> {
    let a: Args = parse("analyze_point", args)?;
    let (lat, lon) = (a.lat, a.lon);
    if !(lat.is_finite()
        && lon.is_finite()
        && (-90.0..=90.0).contains(&lat)
        && (-180.0..=180.0).contains(&lon))
    {
        return Err(ToolError::bad(
            "lat and lon must be decimal degrees (WGS84)",
        ));
    }
    let radius = a.radius_km.unwrap_or(DEFAULT_RADIUS_KM);
    if !(radius > 0.0 && radius <= features::MAX_RADIUS_KM) {
        return Err(ToolError::coded(
            lanka_core::ProblemCode::LimitExceeded,
            format!("radius_km must be in (0, {}]", features::MAX_RADIUS_KM),
        )
        .item(
            lanka_core::ProblemItem::new("radius_km", "the radius limit")
                .extra("limit", json!(features::MAX_RADIUS_KM)),
        ));
    }

    // ── admin units ──
    let hit = match ctx.reverse.as_ref().and_then(|f| f(lat, lon)) {
        Some(r) => r,
        None => query::reverse(&ctx.pool, cat, lat, lon).await?,
    };
    let mut chain: Vec<&query::AreaRef> = hit.ancestors.iter().collect();
    chain.sort_by_key(|u| u.level);
    chain.push(&hit.unit);
    let units: Vec<Value> = chain.iter().map(|u| unit_row(cat, u)).collect();
    let mut datasets: Vec<String> = cat
        .boundary_dataset()
        .map(str::to_owned)
        .into_iter()
        .collect();
    let mut notices: Vec<String> = Vec::new();

    // ── grid values and population ──
    let probe = ctx.grids.as_ref().and_then(|f| f(lat, lon, radius));
    if let Some(p) = &probe {
        datasets.extend(p.values.iter().map(|v| v.dataset.clone()));
        datasets.extend(p.population.iter().map(|r| r.dataset.clone()));
    } else {
        notices.push(
            "grid values are not available from this server (no grid layers mapped): units and facilities only".to_owned(),
        );
    }

    // ── nearest facilities ──
    let mut nearest = serde_json::Map::new();
    let mut near_text = String::new();
    for (ds, label) in FACILITIES {
        if cat.datasets.get(ds).is_none_or(|d| d.current.is_none()) {
            continue;
        }
        let hits = features::nearest(
            &ctx.pool,
            cat,
            &NearestQuery {
                lat,
                lon,
                datasets: vec![ds.to_owned()],
                kinds: Vec::new(),
                limit: Some(NEAREST_PER_DATASET),
                radius_km: Some(radius),
            },
        )
        .await;
        let hits = match hits {
            Ok(h) => h,
            Err(e) => {
                tracing::warn!(dataset = ds, error = %e, "mcp: analyze_point nearest failed");
                notices.push(format!("nearest {label}: not available"));
                continue;
            }
        };
        datasets.push(ds.to_owned());
        let rows: Vec<Value> = hits
            .iter()
            .map(|h| {
                let p = &h.feature.properties;
                json!({
                    "key": p.key, "kind": p.kind, "name": p.name, "unit": p.unit,
                    "lon": p.rep[0], "lat": p.rep[1], "distance_m": h.feature.distance_m.map(f64::round),
                })
            })
            .collect();
        near_text.push_str(&format!(
            "nearest {label} within {} km: {}\n",
            num(radius),
            if hits.is_empty() {
                "none".to_owned()
            } else {
                hits.iter()
                    .map(|h| {
                        format!(
                            "{} ({} m)",
                            h.feature.properties.name.as_deref().unwrap_or("(unnamed)"),
                            num(h.feature.distance_m.unwrap_or(0.0).round())
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("; ")
            }
        ));
        nearest.insert(ds.to_owned(), Value::Array(rows));
    }

    // ── text ──
    let mut text = format!(
        "POINT {lat}, {lon} — {} ({}){}\nunits: {}\n",
        hit.unit.name_en,
        hit.unit.pcode,
        hit.distance_m
            .map(|d| format!(", {} m off the nearest unit", num(d)))
            .unwrap_or_default(),
        chain
            .iter()
            .map(|u| format!("{} {} ({})", level_label(cat, u.level), u.name_en, u.pcode))
            .collect::<Vec<_>>()
            .join(" > "),
    );
    if let Some(p) = &probe {
        if let Some(r) = &p.population {
            text.push_str(&format!(
                "population within {} km: {} (modelled, {} {}; {} of {} cells with data)\n",
                num(r.km),
                r.value
                    .map_or_else(|| "no data".to_owned(), |v| num(v.round())),
                r.layer,
                r.period,
                r.cells_with_data,
                r.cells
            ));
        }
        text.push_str(&format!("grid cell {}:\n", p.cell_id));
        for v in &p.values {
            text.push_str(&format!(
                "- {} {}{}: {}\n",
                v.layer,
                v.period,
                if v.dims.is_empty() {
                    String::new()
                } else {
                    format!(" [{}]", v.dims)
                },
                value_text(v.value, Some(v.unit.as_str()).filter(|u| *u != "1"), 0)
            ));
        }
    }
    text.push_str(&near_text);

    let estimate = probe
        .as_ref()
        .is_some_and(|p| p.population.is_some() || p.values.iter().any(|v| v.value.is_some()));
    let data = json!({
        "point": { "lat": lat, "lon": lon },
        "radius_km": radius,
        "units": units,
        "match": hit.match_kind,
        "distance_m": hit.distance_m,
        "cell_id": hit.cell_id,
        "grid": probe,
        "nearest": Value::Object(nearest),
    });
    let mut out = Out::new(data, text)
        .datasets(datasets)
        .estimate(estimate)
        .next(Next::new(
            "get_area_profile",
            json!({ "geo": hit.unit.pcode }),
            "every indicator held for the unit at this point",
        ));
    for n in notices {
        out = out.notice(n);
    }
    if cat.datasets.contains_key(AMENITIES) {
        out = out.next(Next::new(
            "find_features",
            json!({ "dataset": AMENITIES, "near": { "lat": lat, "lon": lon, "radius_km": radius } }),
            "other amenities near the point",
        ));
    }
    Ok(out.next(Next::link(
        format!("/v2/point?lat={lat}&lon={lon}"),
        "the grid values over REST",
    )))
}

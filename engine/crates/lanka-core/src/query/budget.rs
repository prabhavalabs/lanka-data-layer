//! Erratum for the two immutable editions built before connector 1.0.1.
//! Treasury draft 2027, vol. I, table 4.4, page 38: the recurrent
//! Commission row reads 013. Its OCR label starts "0135". Do not change
//! the genuine ministry 135 or any future editions or archived locators.
use super::{Catalog, SeriesRow};
use std::collections::HashMap;

pub(crate) struct Erratum {
    wrong: i32,
    correct: i32,
    year: i32,
    sector: bool,
}

impl Erratum {
    pub fn resolve(cat: &Catalog, dsv: &str, id: &str) -> Option<Self> {
        let (sector, dims, prefix) = match dsv {
            "dsv_910279d80f564f48" => (
                false,
                "expenditure_type=recurrent;head=135;head_type=ssu",
                "budget.",
            ),
            "dsv_bf65a48c956b67f4" => (
                true,
                "budget_sector=public_order;expenditure_type=total;head=135",
                "budget.sector_",
            ),
            _ => return None,
        };
        let year = match id.strip_prefix(prefix)? {
            "estimate" => 2027,
            "revised_estimate" => 2026,
            "actual" => 2025,
            _ => return None,
        };
        Some(Self {
            wrong: cat.dims.key(dims)?,
            correct: cat.dims.key(&dims.replace("135", "013"))?,
            year,
            sector,
        })
    }

    /// For an exact year, move the OCR key. For a multi-year frame
    /// retain the old column too if it occurs in another year.
    pub fn correct_keys(&self, keys: &mut Vec<i32>, dates: &[chrono::NaiveDate]) {
        use chrono::Datelike;
        if !dates.iter().any(|d| d.year() == self.year) || !keys.contains(&self.wrong) {
            return;
        }
        if self.sector && !keys.contains(&self.correct) {
            return;
        }
        if dates.len() == 1 {
            keys.retain(|k| *k != self.wrong);
        }
        if !keys.contains(&self.correct) {
            keys.push(self.correct);
        }
    }

    pub fn include_pair(&self, keys: &mut Vec<i32>) {
        if keys.iter().any(|k| self.affects(*k)) {
            for k in [self.wrong, self.correct] {
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
        }
    }

    // Both keys must be available before applying an exact dimension filter.
    pub fn affects(&self, key: i32) -> bool {
        key == self.wrong || key == self.correct
    }

    pub fn apply(&self, rows: &mut Vec<SeriesRow>) -> HashMap<i64, Vec<i64>> {
        use chrono::Datelike;
        let mut sources = HashMap::new();
        let Some(i) = rows
            .iter()
            .position(|r| r.dims_key == self.wrong && r.time_start.year() == self.year)
        else {
            return sources;
        };
        let row = &rows[i];
        if self.sector {
            // The derived public-order series split capital and recurrent
            // between two heads. Only combine a complete pair.
            if let Some(j) = rows.iter().position(|r| {
                r.dims_key == self.correct
                    && r.time_start == row.time_start
                    && r.geo_key == row.geo_key
            }) {
                sources.insert(rows[j].obs_id, vec![rows[j].obs_id, row.obs_id]);
                rows[j].value = rows[j].value.zip(row.value).map(|(a, b)| a + b);
                rows.swap_remove(i);
            }
        } else {
            sources.insert(row.obs_id, vec![row.obs_id]);
            rows[i].dims_key = self.correct;
        }
        sources
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(key: i32, year: i32) -> SeriesRow {
        SeriesRow {
            obs_id: key.into(),
            geo_key: 1,
            dims_key: key,
            freq: 1,
            time_start: chrono::NaiveDate::from_ymd_opt(year, 1, 1).expect("valid test date"),
            value: Some(key.into()),
            lo: None,
            hi: None,
            basis: 0,
            status: 0,
            flags: 0,
        }
    }

    #[test]
    fn only_fix_the_scanned_head_and_retain_sector_sources() {
        let mut fix = Erratum {
            wrong: 1,
            correct: 2,
            year: 2026,
            sector: false,
        };
        let mut heads = vec![row(1, 2025), row(1, 2026), row(3, 2026)];
        assert_eq!(fix.apply(&mut heads)[&1], [1]);
        assert_eq!(
            heads.iter().map(|r| r.dims_key).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        fix.sector = true;
        let mut sectors = vec![row(1, 2026), row(2, 2026)];
        assert_eq!(fix.apply(&mut sectors)[&2], [2, 1]);
        assert_eq!(sectors.len(), 1);
        assert_eq!(sectors[0].value, Some(3.0));
    }
}

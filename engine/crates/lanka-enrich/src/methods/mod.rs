//! The method library (04 §3): `rollup`, `ratio`, `features_zonal`,
//! `unit_metrics` (WP-06), `grid_zonal` (over WP-05's `lanka-grid`) and
//! `crosswalk_sum` (sums rows into groups named by a crosswalk on printed names) and
//! `median_over` (the median across one dimension, per unit: market prices by district) and
//! `growth_over` (the change on the same period of an earlier year).

use std::sync::Arc;

use anyhow::{Result, bail};

use crate::method::{Method, VersionReq, parse_method_ref};

pub mod crosswalk_sum;
pub mod features_zonal;
pub mod grid_zonal;
pub mod growth_over;
pub mod median_over;
pub mod ratio;
pub mod rollup;
pub mod unit_metrics;

/// Every method this engine version implements.
#[derive(Clone)]
pub struct Methods {
    list: Vec<Arc<dyn Method>>,
}

impl Methods {
    #[must_use]
    pub fn builtin() -> Self {
        Self {
            list: vec![
                Arc::new(rollup::Rollup),
                Arc::new(ratio::Ratio),
                Arc::new(features_zonal::FeaturesZonal),
                Arc::new(grid_zonal::GridZonal),
                Arc::new(unit_metrics::UnitMetrics),
                Arc::new(crosswalk_sum::CrosswalkSum),
                Arc::new(median_over::MedianOver),
                Arc::new(growth_over::GrowthOver),
            ],
        }
    }

    /// Adds a method (custom kernels, tests).
    #[must_use]
    pub fn with(mut self, m: Arc<dyn Method>) -> Self {
        self.list.push(m);
        self
    }

    pub fn iter(&self) -> impl Iterator<Item = &Arc<dyn Method>> {
        self.list.iter()
    }

    /// The highest version of `id` satisfying `req`.
    pub fn resolve_req(&self, id: &str, req: VersionReq) -> Result<Arc<dyn Method>> {
        let best = self
            .list
            .iter()
            .filter(|m| m.info().id == id && req.matches(m.info().version))
            .max_by_key(|m| m.info().version);
        match best {
            Some(m) => Ok(m.clone()),
            None if self.list.iter().any(|m| m.info().id == id) => bail!(
                "method {id}: no implemented version matches the requirement (have {})",
                self.list
                    .iter()
                    .filter(|m| m.info().id == id)
                    .map(|m| m.info().version.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            None => bail!("unknown method {id:?}"),
        }
    }

    /// Resolves `rollup@^1`.
    pub fn resolve(&self, reference: &str) -> Result<Arc<dyn Method>> {
        let (id, req) = parse_method_ref(reference)?;
        self.resolve_req(id, req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_by_semver() {
        let m = Methods::builtin();
        assert_eq!(m.resolve("rollup@^1").expect("r").info().id, "rollup");
        assert!(m.resolve("rollup@^2").is_err());
        assert!(m.resolve("nope@^1").is_err());
        for x in m.iter() {
            let schema: serde_json::Value =
                serde_json::from_str(x.info().params).expect("params schema is JSON");
            jsonschema::draft202012::new(&schema).expect("params schema compiles");
        }
    }
}

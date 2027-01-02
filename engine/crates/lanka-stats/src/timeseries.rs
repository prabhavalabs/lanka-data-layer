//! Do two series over time move together?
//!
//! Neighbouring months repeat each other, so a correlation of two series is
//! worth fewer independent observations than it has points. The effective
//! sample size is Pyper & Peterman (1998, eq. 1), with the
//! autocorrelations of both series up to a quarter of the length:
//! `1/N* = 1/N + 2/N · Σ_k (N−k)/N · ρxx(k)·ρyy(k)`, clamped to `[4, N]`.
//! The interval is Fisher's z on `N*`.

use libm::{atanh, sqrt, tanh};

use crate::correlate::pearson_r;
use crate::special::norm_ppf;

/// How closely two series move together.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Together {
    pub n: usize,
    /// Independent observations the pair is worth, in `[4, n]`.
    pub effective_n: f64,
    pub r: f64,
    pub ci: [f64; 2],
    pub ci_level: f64,
}

fn autocorrelation(v: &[f64], lag: usize) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    let all: f64 = v.iter().map(|x| (x - mean) * (x - mean)).sum();
    let lagged: f64 = v
        .iter()
        .zip(&v[lag..])
        .map(|(a, b)| (a - mean) * (b - mean))
        .sum();
    lagged / all
}

/// Independent observations two paired series of equal length are worth.
#[must_use]
pub fn effective_n(x: &[f64], y: &[f64]) -> f64 {
    let n = x.len().min(y.len());
    #[allow(clippy::cast_precision_loss)]
    let nf = n as f64;
    let mut inverse = 1.0 / nf;
    for k in 1..=n / 4 {
        #[allow(clippy::cast_precision_loss)]
        let weight = (n - k) as f64 / nf;
        inverse += 2.0 / nf * weight * autocorrelation(&x[..n], k) * autocorrelation(&y[..n], k);
    }
    if inverse > 0.0 {
        (1.0 / inverse).clamp(4.0_f64.min(nf), nf)
    } else {
        nf
    }
}

/// The correlation of two paired series in time order. `None` below 5 pairs
/// or when one of them never changes.
#[must_use]
pub fn together(x: &[f64], y: &[f64], level: f64) -> Option<Together> {
    let n = x.len().min(y.len());
    if n < 5 {
        return None;
    }
    let r = pearson_r(&x[..n], &y[..n]);
    if !r.is_finite() {
        return None;
    }
    let effective_n = effective_n(x, y);
    let z = atanh(r.clamp(-0.9999, 0.9999));
    let spread = norm_ppf(1.0 - (1.0 - level) / 2.0) / sqrt(effective_n - 3.0);
    Some(Together {
        n,
        effective_n,
        r,
        ci: [tanh(z - spread), tanh(z + spread)],
        ci_level: level,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::Stream;

    #[test]
    fn independent_noise_keeps_its_size_and_smooth_series_do_not() {
        let mut s = Stream::new(3, 0);
        let a: Vec<f64> = (0..120).map(|_| s.unit()).collect();
        let b: Vec<f64> = (0..120).map(|_| s.unit()).collect();
        assert!(effective_n(&a, &b) > 90.0);
        let walk = |v: &[f64]| -> Vec<f64> {
            v.iter()
                .scan(0.0, |t, x| {
                    *t += x - 0.5;
                    Some(*t)
                })
                .collect()
        };
        assert!(effective_n(&walk(&a), &walk(&b)) < 40.0);
    }

    #[test]
    fn a_line_with_itself_is_one_and_a_flat_line_is_nothing() {
        let a: Vec<f64> = (0..30).map(|i| f64::from(i % 7)).collect();
        let t = together(&a, &a, 0.95).expect("defined");
        assert!((t.r - 1.0).abs() < 1e-12 && t.ci[0] > 0.9);
        assert!(together(&a, &[2.0; 30], 0.95).is_none());
        assert!(together(&a[..4], &a[..4], 0.95).is_none());
    }
}

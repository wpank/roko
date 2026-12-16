//! The Wilson score interval: the one band roko puts around a pass rate.
//!
//! roko-gate's audit estimates, roko-learn's homeostasis estimates and the
//! sizing view, the prompt experiments' winner summaries, the loop-audit
//! simulation and `roko learn experiments` all show or judge a rate through
//! this one formula, so a rate's band reads the same wherever it appears
//! (find-345562). It lives here, the lowest crate those callers share.
//!
//! Callers keep their own normal quantile `z` and their own answer for no
//! trials: an audit bound is [0, 1] then, and a view shows (0, 0). [`wilson`]
//! leaves the no-trials answer to them; [`wilson_95`] is the views' and the
//! prompt experiments' convention.

/// The Wilson score interval of the proportion `p` at sample size `n`, at the
/// normal quantile `z` (1.96 for a two-sided 95% interval).
///
/// `n` may be fractional, an effective sample size. `None` when `n` is not
/// positive: no trials bound no rate, and the caller says what it shows then.
/// The ends are exactly 0 at `p` = 0 and exactly 1 at `p` = 1; otherwise they
/// are clamped to [0, 1].
#[must_use]
#[allow(clippy::float_cmp)] // p = 0 and p = 1 are the exact ends of the reference
pub fn wilson(p: f64, n: f64, z: f64) -> Option<(f64, f64)> {
    if n.is_nan() || n <= 0.0 {
        return None;
    }
    let z2 = z * z;
    let denom = 1.0 + z2 / n;
    let center = (p + z2 / (2.0 * n)) / denom;
    let half = z * (p * (1.0 - p) / n + z2 / (4.0 * n * n)).sqrt() / denom;
    let low = if p == 0.0 {
        0.0
    } else {
        (center - half).max(0.0)
    };
    let high = if p == 1.0 {
        1.0
    } else {
        (center + half).min(1.0)
    };
    Some((low, high))
}

/// The 95% band a view shows around `successes` of `trials`: [`wilson`] at
/// z = 1.96, and (0, 0) for no trials.
#[must_use]
#[allow(clippy::cast_precision_loss)] // trial counts are far below 2^52
pub fn wilson_95(successes: u64, trials: u64) -> (f64, f64) {
    if trials == 0 {
        return (0.0, 0.0);
    }
    let n = trials as f64;
    wilson(successes as f64 / n, n, 1.96).unwrap_or((0.0, 0.0))
}

#[cfg(test)]
mod tests {
    use super::{wilson, wilson_95};

    /// The formula the copies this module replaced computed (find-345562):
    /// `(z / denom) * sqrt(...)` with both ends clamped.
    fn replaced_copy(successes: u64, trials: u64, z: f64) -> (f64, f64) {
        let n = trials as f64;
        let p = successes as f64 / n;
        let z_sq = z * z;
        let denom = 1.0 + z_sq / n;
        let center = (p + z_sq / (2.0 * n)) / denom;
        let margin = (z / denom) * ((p * (1.0 - p) / n + z_sq / (4.0 * n * n)).sqrt());
        (
            (center - margin).clamp(0.0, 1.0),
            (center + margin).clamp(0.0, 1.0),
        )
    }

    #[test]
    fn wilson_matches_the_copies_it_replaced() {
        for trials in [1_u64, 2, 3, 5, 10, 17, 50, 100, 1_000] {
            for successes in 0..=trials {
                let (low, high) = wilson_95(successes, trials);
                let (old_low, old_high) = replaced_copy(successes, trials, 1.96);
                assert!((low - old_low).abs() < 1e-12, "{successes}/{trials}");
                assert!((high - old_high).abs() < 1e-12, "{successes}/{trials}");
            }
        }
    }

    #[test]
    fn wilson_pins_the_ends_and_leaves_no_trials_to_the_caller() {
        assert_eq!(wilson(0.0, 10.0, 1.96).map(|(low, _)| low), Some(0.0));
        assert_eq!(wilson(1.0, 10.0, 1.96).map(|(_, high)| high), Some(1.0));
        assert_eq!(wilson(0.5, 0.0, 1.96), None);
        assert_eq!(wilson(0.5, f64::NAN, 1.96), None);
        assert_eq!(wilson_95(0, 0), (0.0, 0.0));

        // 8 of 10 at 95%: the textbook (0.4902, 0.9433).
        let (low, high) = wilson(0.8, 10.0, 1.96).expect("an interval");
        assert!((low - 0.4902).abs() < 1e-4, "{low}");
        assert!((high - 0.9433).abs() < 1e-4, "{high}");
        // A fractional effective sample size narrows as it grows.
        let narrow = wilson(0.5, 400.5, 1.96).expect("an interval");
        let wide = wilson(0.5, 40.5, 1.96).expect("an interval");
        assert!(narrow.1 - narrow.0 < wide.1 - wide.0);
    }
}

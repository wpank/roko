//! The one Beta sampler roko-learn's Thompson draws use: the model router's
//! arms, section effects' include and exclude arms, and the oracle selector
//! (find-345562).
//!
//! Marsaglia and Tsang's gamma method with a squeeze test, an exact
//! exponential draw at shape 1, Box-Muller normals and open-unit uniforms, so
//! a seeded RNG gives the same draws wherever this sampler runs. The seeded
//! section-effect and cascade fixtures depend on that sequence.

use rand::Rng;

/// One draw from Beta(`alpha`, `beta`), through two gamma draws.
pub(crate) fn sample_beta<R: Rng + ?Sized>(alpha: f64, beta: f64, rng: &mut R) -> f64 {
    let x = sample_gamma(alpha.max(f64::MIN_POSITIVE), rng);
    let y = sample_gamma(beta.max(f64::MIN_POSITIVE), rng);
    let total = x + y;
    if total <= 0.0 { 0.5 } else { x / total }
}

fn sample_gamma<R: Rng + ?Sized>(shape: f64, rng: &mut R) -> f64 {
    if shape <= 0.0 {
        return 0.0;
    }

    if shape < 1.0 {
        let u = sample_open_unit(rng);
        return sample_gamma(shape + 1.0, rng) * u.powf(1.0 / shape);
    }

    if (shape - 1.0).abs() < f64::EPSILON {
        return -sample_open_unit(rng).ln();
    }

    let adjusted_shape = shape - (1.0 / 3.0);
    let scale = (1.0 / (9.0 * adjusted_shape)).sqrt();

    loop {
        let normal_sample = sample_standard_normal(rng);
        let candidate = 1.0 + scale * normal_sample;
        if candidate <= 0.0 {
            continue;
        }

        let candidate_cubed = candidate * candidate * candidate;
        let uniform_sample = sample_open_unit(rng);

        if uniform_sample < 1.0 - 0.0331 * normal_sample.powi(4) {
            return adjusted_shape * candidate_cubed;
        }

        if uniform_sample.ln()
            < 0.5 * normal_sample * normal_sample
                + adjusted_shape * (1.0 - candidate_cubed + candidate_cubed.ln())
        {
            return adjusted_shape * candidate_cubed;
        }
    }
}

fn sample_standard_normal<R: Rng + ?Sized>(rng: &mut R) -> f64 {
    let u1 = sample_open_unit(rng);
    let u2 = sample_open_unit(rng);
    (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
}

fn sample_open_unit<R: Rng + ?Sized>(rng: &mut R) -> f64 {
    rng.gen_range(f64::MIN_POSITIVE..1.0)
}

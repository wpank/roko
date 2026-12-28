//! A scorer and a gate that do nothing, for tests.
//!
//! [`NoOpScorer`] scores every signal neutral and [`NoOpGate`] passes every
//! signal. Only tests use them: roko-compose's prompt tests and roko-tests'
//! `end_to_end` take the scorer, roko-gate's verify-chain tests the gate.
//! Nothing in production does (gap-a55376 moves them out of the normal build).

use async_trait::async_trait;
use roko_core::traits::Score as ScoreFn;
use roko_core::{Context, ProtocolId, Score, Signal, Verdict, Verify};

/// A scorer that returns `Score::NEUTRAL` for every signal.
#[derive(Debug, Clone, Default)]
pub struct NoOpScorer;
impl roko_core::Cell for NoOpScorer {
    fn cell_id(&self) -> &'static str {
        "noop-scorer"
    }
    fn cell_name(&self) -> &'static str {
        "NoOpScorer"
    }
    fn protocols(&self) -> Vec<roko_core::ProtocolId> {
        vec![roko_core::ProtocolId::Score]
    }
}

impl ScoreFn for NoOpScorer {
    fn score(&self, _s: &Signal, _ctx: &Context) -> Score {
        Score::NEUTRAL
    }
    fn name(&self) -> &'static str {
        "noop_scorer"
    }
}

/// A gate that always passes.
#[derive(Debug, Clone, Default)]
pub struct NoOpGate;

impl roko_core::Cell for NoOpGate {
    fn cell_id(&self) -> &'static str {
        "noop-gate"
    }
    fn cell_name(&self) -> &'static str {
        "NoOpGate"
    }
    fn protocols(&self) -> Vec<ProtocolId> {
        vec![ProtocolId::Verify]
    }
}

#[async_trait]
impl Verify for NoOpGate {
    async fn verify(&self, _s: &Signal, _ctx: &Context) -> Verdict {
        Verdict::pass("noop_gate")
    }
    fn name(&self) -> &'static str {
        "noop_gate"
    }
}

#[cfg(test)]
mod tests {
    use roko_core::{Body, Kind};

    use super::*;

    fn mk_signal() -> Signal {
        Signal::builder(Kind::Task).body(Body::text("x")).build()
    }

    #[test]
    fn noop_scorer_is_neutral() {
        let s = NoOpScorer;
        assert_eq!(s.score(&mk_signal(), &Context::at(0)), Score::NEUTRAL);
    }

    #[tokio::test]
    async fn noop_gate_always_passes() {
        let g = NoOpGate;
        let v = g.verify(&mk_signal(), &Context::at(0)).await;
        assert!(v.passed);
        assert_eq!(v.gate, "noop_gate");
    }
}

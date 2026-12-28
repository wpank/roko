//! Property-based tests for roko-conductor core types.

use proptest::prelude::*;
use roko_conductor::circuit_breaker::{CircuitBreaker, CircuitBreakerState};

// ── CircuitBreaker properties ────────────────────────────────────────────────

proptest! {
    /// Recording exactly max_failures failures always trips the breaker.
    #[test]
    fn breaker_trips_at_max_failures(max_failures in 1u32..10) {
        let cb = CircuitBreaker::new(max_failures);
        for i in 0..max_failures {
            let tripped = cb.record_failure("plan-x", format!("fail-{i}"), i as i64 * 1000);
            if i + 1 < max_failures {
                prop_assert!(!tripped, "should not trip at failure {}", i + 1);
            } else {
                prop_assert!(tripped, "should trip at failure {}", i + 1);
            }
        }
        prop_assert!(cb.is_tripped("plan-x"));
    }

    /// Failure count matches number of record_failure calls.
    #[test]
    fn failure_count_tracks_calls(n in 0u32..20) {
        let cb = CircuitBreaker::new(100); // high threshold so it never trips
        for i in 0..n {
            cb.record_failure("plan-a", format!("reason-{i}"), i as i64);
        }
        prop_assert_eq!(cb.failure_count("plan-a"), n);
    }

    /// Reset clears all state for a plan.
    #[test]
    fn reset_clears_plan(n in 1u32..10) {
        let cb = CircuitBreaker::new(100);
        for i in 0..n {
            cb.record_failure("plan-b", format!("reason-{i}"), i as i64);
        }
        cb.reset("plan-b");
        prop_assert_eq!(cb.failure_count("plan-b"), 0);
        prop_assert!(!cb.is_tripped("plan-b"));
    }

    /// Snapshot-restore roundtrip preserves circuit breaker state.
    #[test]
    fn snapshot_restore_roundtrip(failures_a in 0u32..5, failures_b in 0u32..5) {
        let cb = CircuitBreaker::new(10);
        for i in 0..failures_a {
            cb.record_failure("plan-a", format!("a-{i}"), i as i64);
        }
        for i in 0..failures_b {
            cb.record_failure("plan-b", format!("b-{i}"), i as i64);
        }
        let state = cb.snapshot_state();
        let restored = CircuitBreaker::from_state(state);
        prop_assert_eq!(restored.failure_count("plan-a"), failures_a);
        prop_assert_eq!(restored.failure_count("plan-b"), failures_b);
    }

    /// Snapshot serialization roundtrip via serde.
    #[test]
    fn snapshot_serde_roundtrip(n in 0u32..5) {
        let cb = CircuitBreaker::new(7);
        for i in 0..n {
            cb.record_failure("plan-s", format!("reason-{i}"), i as i64 * 100);
        }
        let state = cb.snapshot_state();
        let json = serde_json::to_string(&state).expect("serialize");
        let parsed: CircuitBreakerState = serde_json::from_str(&json).expect("deserialize");
        prop_assert_eq!(state, parsed);
    }
}

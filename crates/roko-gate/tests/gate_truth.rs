//! Regression coverage for truthful gate verdicts.

use roko_core::{Body, Context, Kind, Signal, Verify};
use roko_gate::ShellGate;

fn empty_signal() -> Signal {
    Signal::builder(Kind::Task).body(Body::empty()).build()
}

#[tokio::test]
async fn shell_gate_failure_keeps_stderr_in_the_verdict() {
    let gate = ShellGate::new(
        "sh",
        vec!["-c".into(), "printf 'shell stderr\\n' >&2; exit 1".into()],
    )
    .with_timeout_ms(1_000);

    let verdict = gate.verify(&empty_signal(), &Context::now()).await;

    assert!(!verdict.passed);
    assert!(verdict.reason.contains("exit code"));
    let detail = verdict.detail.as_deref().unwrap_or("");
    assert!(detail.contains("shell stderr"));
}

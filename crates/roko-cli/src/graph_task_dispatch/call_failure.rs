//! How a failed provider call ended, decided once, where the call ends.
//!
//! A provider call that returned an unsuccessful result, or that ended in an
//! error, is classified here once, into a [`CallFailure`], from its message
//! and the tags of the result it returned (find-b8bbec). What follows from
//! the class reads the class, never the message again:
//!
//! - the attempt's verdict, its outcome and its `"class: detail"` reason
//!   ([`super::attempt::Settlement::provider_failure_of`]);
//! - what the task's next try is told ([`CallFailure::resume_notes`]): a
//!   higher turn cap after a turn cap, more time after a timeout, to write
//!   less per turn after the output limit;
//! - the error the engine sees ([`FailedCall::error`]): a turn cap is not a
//!   provider error, and a denial no retry can change fails the task at once;
//! - the bound a try ended at (a turn cap on a rung whose turns were the
//!   try's, `GraphTaskDispatcher::call_bound`), and the ladder's run of infra
//!   failures (`ladder::infra_failure_class`, through the class the settled
//!   attempt keeps).
//!
//! The detectors run once each, in one order, and the first that matches
//! decides: a turn cap, the model's output limit, the provider's usage
//! window, the attempt's wall-clock timeout, an immune denial, then the
//! shared failure classifier's kind. So a message that two of them match (a
//! reply cut at the output limit whose text also says it timed out) settles,
//! leaves its note and counts on the ladder as one class.
//!
//! The reason's class words (`turn_cap`, `output_limit`,
//! `provider_exhausted`, `timeout`, `provider`) are read by `roko diagnose`,
//! the run readers and the self-model, so they stay as they are.

use roko_agent::provider::error_classify::{
    classify_failure_text, detect_attempt_timeout, detect_output_limit, detect_provider_exhaustion,
    detect_turn_cap,
};

use super::task_run::ResumeNotes;
use super::*;
use crate::dispatch_v2::AgentResultDispatch;

/// The failure class of a try whose reply ran past its model's output
/// limit (bug-f6b99f).
pub(super) const OUTPUT_LIMIT: &str = "output_limit";

/// Why the next try of a task is told to write less, after one whose reply
/// ran past its model's output limit (bug-f6b99f).
pub(super) const OUTPUT_LIMIT_STOP: &str = "its reply ran past the model's output limit \
     (finish_reason=length); write less per turn, for example a large file in several smaller \
     edits";

/// What a failed call's message says before the reason code of an immune
/// denial: the boundary's denied result (`provider result denied by immune
/// boundary (reason: …)`) or its stream failure.
const IMMUNE_DENIAL: &str = "denied by immune boundary (reason: ";

/// The shared failure classifier's kind for a provider that refused to bill
/// the account.
const INSUFFICIENT_CREDITS: &str = "insufficient_credits";

/// How a failed provider call ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CallFailure {
    /// The agent stopped at its turn cap, after this many turns when the
    /// provider said.
    TurnCap { num_turns: Option<u32> },
    /// The model's reply ran past its output limit (bug-f6b99f).
    OutputLimit,
    /// The provider's usage window, or its credits, ran out.
    ProviderExhausted,
    /// An adapter killed the agent at the attempt's wall-clock timeout.
    Timeout,
    /// The stall watchdog cancelled the call after it made no progress: a
    /// timeout, whatever its message says (bug-4c553b).
    Stalled,
    /// The provider refused to bill the account.
    Billing,
    /// A denial no retry can change (backlog 1116), in the words the task
    /// fails with: an immune preflight denial that holds for every attempt,
    /// or a provider that rejected roko's credentials.
    PermanentDenial(String),
    /// The immune boundary denied the call's result or its stream, for this
    /// reason code; a new call can pass.
    ImmuneDenied { code: String },
    /// Any other failure, by the shared failure classifier's kind
    /// (`rate_limit`, `server_error`, `request_refused`, `unknown`, ...).
    Other { kind: &'static str },
}

impl CallFailure {
    /// Classify the call that failed with `message`, from the result it
    /// returned (`dispatch`), when it returned one: each detector runs at
    /// most once, in the order the module doc gives.
    fn classify(message: &str, dispatch: Option<&AgentResultDispatch>) -> Self {
        if let Some(hit) = detect_turn_cap(message) {
            return Self::TurnCap {
                num_turns: hit.num_turns,
            };
        }
        if detect_output_limit(message) {
            return Self::OutputLimit;
        }
        if detect_provider_exhaustion(message).is_some() {
            return Self::ProviderExhausted;
        }
        if detect_attempt_timeout(message) {
            return Self::Timeout;
        }
        // The boundary's own denial tags its result; a stream it denied
        // reaches dispatch as an error, whose words carry the reason.
        let tagged = dispatch
            .map(|dispatch| &dispatch.result.output)
            .filter(|output| output.tag("immune_denied") == Some("true"))
            .and_then(|output| output.tag("immune_reason"));
        if let Some(denial) = tagged.and_then(failover::lasting_immune_denial) {
            return Self::PermanentDenial(denial);
        }
        if let Some(code) = tagged
            .filter(|code| !code.is_empty())
            .or_else(|| immune_denial_code(message))
        {
            return Self::ImmuneDenied {
                code: code.to_string(),
            };
        }
        match classify_failure_text(&message.to_ascii_lowercase()) {
            INSUFFICIENT_CREDITS => Self::Billing,
            kind if kind == failover::AUTH_FAILURE => match dispatch {
                Some(dispatch) => {
                    Self::PermanentDenial(failover::rejected_credentials(dispatch, message))
                }
                None => Self::Other { kind },
            },
            kind => Self::Other { kind },
        }
    }

    /// The attempt outcome a call that failed so settles as (S01 §4.3). A
    /// reply cut at the model's output limit is the model's own limit, as a
    /// turn cap is, so it counts against the model on its rung (bug-f6b99f).
    pub(super) const fn outcome(&self) -> AttemptOutcome {
        match self {
            Self::TurnCap { .. } | Self::OutputLimit => AttemptOutcome::TurnCap,
            Self::ProviderExhausted => AttemptOutcome::ProviderExhausted,
            Self::Timeout | Self::Stalled => AttemptOutcome::Timeout,
            Self::Billing
            | Self::PermanentDenial(_)
            | Self::ImmuneDenied { .. }
            | Self::Other { .. } => AttemptOutcome::ProviderError,
        }
    }

    /// The class a failed attempt's reason leads with.
    pub(super) const fn reason_class(&self) -> &'static str {
        match self {
            Self::TurnCap { .. } => "turn_cap",
            Self::OutputLimit => OUTPUT_LIMIT,
            Self::ProviderExhausted => "provider_exhausted",
            Self::Timeout | Self::Stalled => "timeout",
            Self::Billing
            | Self::PermanentDenial(_)
            | Self::ImmuneDenied { .. }
            | Self::Other { .. } => "provider",
        }
    }

    /// What the task's next try is told after a call that failed so: a turn
    /// cap is raised from `max_turns`, the cap the call ran with; a timeout
    /// escalates from `timeout_ms`, the time it ran out of; a reply cut at
    /// the output limit is told to write less (bug-f6b99f). Nothing for any
    /// other failure.
    pub(super) fn resume_notes(&self, max_turns: u32, timeout_ms: u64) -> ResumeNotes {
        let mut notes = ResumeNotes::default();
        match self {
            Self::TurnCap { num_turns } => {
                notes.turn_cap = Some(TurnCapRetry {
                    cap: max_turns,
                    num_turns: *num_turns,
                });
            }
            Self::Timeout => notes.timeout_ms = Some(timeout_ms),
            Self::OutputLimit => notes.stop = Some(OUTPUT_LIMIT_STOP.to_string()),
            _ => {}
        }
        notes
    }
}

/// The reason code of an immune denial in a failed call's `message`
/// ([`IMMUNE_DENIAL`]); `None` for any other failure.
fn immune_denial_code(message: &str) -> Option<&str> {
    let (_, rest) = message.split_once(IMMUNE_DENIAL)?;
    let code = rest.split(')').next()?.trim();
    (!code.is_empty()).then_some(code)
}

/// A failed provider call: its class, and the message it was read from.
#[derive(Debug, Clone)]
pub(super) struct FailedCall {
    pub(super) failure: CallFailure,
    pub(super) message: String,
}

impl FailedCall {
    /// The call that returned `dispatch`'s unsuccessful result.
    pub(super) fn of_result(dispatch: &AgentResultDispatch) -> Self {
        let message = dispatch
            .result
            .output
            .body
            .as_text()
            .unwrap_or("provider returned an unsuccessful result")
            .to_string();
        Self {
            failure: CallFailure::classify(&message, Some(dispatch)),
            message,
        }
    }

    /// A call that ended in an error, or a call the harness failed, in
    /// `message`: there is no result to read tags from.
    pub(super) fn of_message(message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            failure: CallFailure::classify(&message, None),
            message,
        }
    }

    /// A call the stall watchdog cancelled, which failed with `message`.
    pub(super) fn stalled(message: impl Into<String>) -> Self {
        Self {
            failure: CallFailure::Stalled,
            message: message.into(),
        }
    }

    /// The class-prefixed reason the attempt records (`"<class>: <detail>"`).
    pub(super) fn reason(&self) -> String {
        turn_policy::attempt_failure_reason(self.failure.reason_class(), &self.message)
    }

    /// The error a try fails with after this call, which says whether the
    /// engine retries it: a turn cap at `max_turns`, which is no provider
    /// error and is retried at once; a denial no retry can change, which
    /// fails the task now; otherwise `backend`'s failure, which the engine
    /// retries after a provider backoff.
    pub(super) fn error(self, backend: String, max_turns: u32) -> RokoError {
        match self.failure {
            CallFailure::TurnCap { num_turns } => RokoError::TurnLimitReached {
                backend,
                limit: max_turns,
                num_turns: num_turns.unwrap_or(max_turns),
            },
            CallFailure::PermanentDenial(message) => RokoError::Gateway {
                category: failover::PROVIDER_DENIED_CATEGORY,
                retryable: false,
                message,
            },
            _ => RokoError::Agent {
                backend,
                message: self.message,
            },
        }
    }
}

impl GraphTaskDispatcher {
    /// Owe `plan_id/task_id`'s next attempt what `notes` say
    /// ([`CallFailure::resume_notes`]), each where the next try takes it.
    pub(super) fn keep_resume_notes(&self, plan_id: &str, task_id: &str, notes: ResumeNotes) {
        if let Some(retry) = notes.turn_cap {
            self.keep_turn_cap_retry(plan_id, task_id, retry);
        }
        if let Some(timeout_ms) = notes.timeout_ms {
            self.keep_timeout_retry(plan_id, task_id, timeout_ms);
        }
        if let Some(stop) = notes.stop {
            self.keep_allowance_stop(plan_id, task_id, &stop);
        }
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::graph_task_dispatch::tests::{batch_ctx, make_scripted_batch_dispatcher, make_spec};

    /// A fake Claude CLI that fails at once, saying `words` on stderr.
    fn failing_provider(words: &str) -> String {
        format!("#!/bin/sh\ncat >/dev/null\necho '{words}' >&2\nexit 1\n")
    }

    /// Each class leads the attempt's reason with its own word, the message
    /// kept as it came, whatever else the message says.
    #[test]
    fn each_class_leads_its_reason_with_its_word() {
        let hit = roko_agent::provider::error_classify::TurnCapHit {
            num_turns: Some(61),
            cap: Some(60),
        };
        let reason = |message: &str| FailedCall::of_message(message).reason();
        assert!(reason(&hit.to_string()).starts_with("turn_cap: agent turn cap"));
        assert_eq!(
            reason("model hit output token limit (finish_reason=length)"),
            "output_limit: model hit output token limit (finish_reason=length)"
        );
        assert!(
            reason("provider usage exhausted: You've hit your session limit")
                .starts_with("provider_exhausted: ")
        );
        assert_eq!(
            reason("timed out after 600000 ms"),
            "timeout: timed out after 600000 ms"
        );
        assert_eq!(
            reason("exit 1: claude failed\nmore"),
            "provider: exit 1: claude failed\nmore"
        );
        assert_eq!(
            FailedCall::stalled("agent stalled: no progress for 300s").reason(),
            "timeout: agent stalled: no progress for 300s"
        );
    }

    /// One class decides the outcome, the reason and the next try's note
    /// alike for a message that matches two detectors (find-b8bbec).
    #[test]
    fn a_message_matching_two_detectors_is_one_class() {
        let cut = FailedCall::of_message(
            "model hit output token limit (finish_reason=length); timed out after 5 ms",
        );
        assert_eq!(cut.failure, CallFailure::OutputLimit);
        assert_eq!(cut.failure.outcome(), AttemptOutcome::TurnCap);
        assert!(
            cut.reason().starts_with("output_limit: "),
            "{}",
            cut.reason()
        );
        assert_eq!(
            cut.failure.resume_notes(60, 600_000),
            ResumeNotes {
                stop: Some(OUTPUT_LIMIT_STOP.to_string()),
                ..ResumeNotes::default()
            }
        );

        let capped = FailedCall::of_message(
            "agent turn cap reached (turns=60, cap=60); timed out after 5 ms",
        );
        assert_eq!(
            capped.failure,
            CallFailure::TurnCap {
                num_turns: Some(60)
            }
        );
        assert!(
            capped.reason().starts_with("turn_cap: "),
            "{}",
            capped.reason()
        );
        assert_eq!(
            capped.failure.resume_notes(60, 600_000),
            ResumeNotes {
                turn_cap: Some(TurnCapRetry {
                    cap: 60,
                    num_turns: Some(60)
                }),
                ..ResumeNotes::default()
            }
        );
        assert!(matches!(
            capped.error("claude".to_string(), 60),
            RokoError::TurnLimitReached { limit: 60, .. }
        ));

        // A turn cap comes first, the output limit second: a message that
        // names both is a turn cap.
        let both_limits = FailedCall::of_message(
            "agent turn cap reached (turns=60, cap=60); model hit output token limit",
        );
        assert!(
            both_limits.reason().starts_with("turn_cap: "),
            "{}",
            both_limits.reason()
        );

        let exhausted = FailedCall::of_message(
            "provider usage exhausted: You've hit your session limit; timed out after 5 ms",
        );
        assert_eq!(exhausted.failure, CallFailure::ProviderExhausted);
        assert_eq!(
            exhausted.failure.resume_notes(60, 600_000),
            ResumeNotes::default()
        );
    }

    /// An immune denial by its reason code, from the boundary's words; the
    /// shared classifier's kinds for the rest.
    #[test]
    fn immune_denials_and_other_failures_keep_their_kind() {
        let denied = FailedCall::of_message(
            "provider: provider result denied by immune boundary (reason: \
             provider_stream_limit_exceeded)",
        );
        assert_eq!(
            denied.failure,
            CallFailure::ImmuneDenied {
                code: "provider_stream_limit_exceeded".to_string()
            }
        );
        for (message, failure) in [
            (
                "network error: read chunk failed: error decoding response body",
                CallFailure::Other {
                    kind: "server_error",
                },
            ),
            (
                "429 too many requests",
                CallFailure::Other { kind: "rate_limit" },
            ),
            ("insufficient credits", CallFailure::Billing),
            (
                "exit 1: Not logged in. Please run /login",
                CallFailure::Other {
                    kind: "auth_failure",
                },
            ),
        ] {
            assert_eq!(
                FailedCall::of_message(message).failure,
                failure,
                "{message}"
            );
        }
    }

    /// find-b8bbec: a failed call whose message matches two detectors is one
    /// class, and its next try is told what that class says, as its verdict
    /// says it: a reply cut at the output limit is told to write less, not
    /// given more time as well; a turn cap gets a higher cap, not more time.
    #[tokio::test]
    async fn a_call_matching_two_detectors_leaves_its_one_class_s_note() {
        const CUT_AND_TIMED_OUT: &str = "model hit output token limit (finish_reason=length); \
                                         the run timed out after 5 ms";
        const CAPPED_AND_TIMED_OUT: &str = "agent turn cap reached (turns=7, cap=7); the run \
                                            timed out after 5 ms";

        let temp = tempdir().expect("tempdir");
        let (dispatcher, task) =
            make_scripted_batch_dispatcher(&temp, &failing_provider(CUT_AND_TIMED_OUT), |_| {})
                .await;
        let spec = make_spec(&task);
        let error = dispatcher
            .dispatch(&spec, Vec::new(), &batch_ctx())
            .await
            .expect_err("the call failed");
        assert!(matches!(error, RokoError::Agent { .. }), "{error:?}");
        assert_eq!(
            dispatcher
                .take_resume_stop(&spec.plan_id, &task.id)
                .as_deref(),
            Some(OUTPUT_LIMIT_STOP)
        );
        assert_eq!(dispatcher.take_timeout_retry(&spec.plan_id, &task.id), None);
        assert_eq!(
            dispatcher.take_turn_cap_retry(&spec.plan_id, &task.id),
            None
        );

        let temp = tempdir().expect("tempdir");
        let (dispatcher, task) =
            make_scripted_batch_dispatcher(&temp, &failing_provider(CAPPED_AND_TIMED_OUT), |_| {})
                .await;
        let spec = make_spec(&task);
        let error = dispatcher
            .dispatch(&spec, Vec::new(), &batch_ctx())
            .await
            .expect_err("the call failed");
        assert!(
            matches!(error, RokoError::TurnLimitReached { .. }),
            "{error:?}"
        );
        assert!(
            dispatcher
                .take_turn_cap_retry(&spec.plan_id, &task.id)
                .is_some()
        );
        assert_eq!(dispatcher.take_timeout_retry(&spec.plan_id, &task.id), None);
        assert_eq!(dispatcher.take_resume_stop(&spec.plan_id, &task.id), None);
    }
}

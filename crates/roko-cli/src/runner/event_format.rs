//! One terminal line for each `DashboardEvent` a run publishes.
//!
//! `roko show`'s follow mode streams a `roko serve` instance's events
//! ([`super::sse_stream::SseStreamClient`]) and prints each through
//! [`format_dashboard_event`]: a `[plan/task]` prefix, an icon (`>` started,
//! `+` passed, `x` failed, `|` output) and a short message, coloured by the
//! icon when the terminal takes colour. Events that only refresh bulk state
//! (router snapshots, job lists) print nothing.

/// Format a `DashboardEvent` (from SSE or local state hub) into a single
/// human-readable line suitable for terminal output.
///
/// Returns `None` for events that are not interesting for CLI streaming
/// (e.g. bulk data refreshes like `MarketplaceJobsUpdated`).
pub(crate) fn format_dashboard_event(
    event: &roko_core::dashboard_snapshot::DashboardEvent,
    color: bool,
) -> Option<String> {
    use roko_core::dashboard_snapshot::DashboardEvent;

    let (pfx, icon, msg) = match event {
        DashboardEvent::PlanStarted { plan_id, .. } => {
            (format!("[{plan_id}]"), ">", format!("Plan started"))
        }
        DashboardEvent::PlanCompleted {
            plan_id,
            success,
            outcome,
        } => {
            // A plan a stop cut off says so; a stop is no failure (bug-8f1297).
            let (ended, icon) = match outcome.as_deref() {
                Some(stop @ ("cancelled" | "interrupted")) => (stop, "-"),
                _ if *success => ("completed", "+"),
                _ => ("failed", "x"),
            };
            (format!("[{plan_id}]"), icon, format!("Plan {ended}"))
        }
        DashboardEvent::PlanSetLoaded { plans } => {
            let tasks: usize = plans.iter().map(|plan| plan.tasks_total).sum();
            (
                String::from("[plans]"),
                ">",
                format!("Loaded {} plan(s), {tasks} task(s)", plans.len()),
            )
        }
        DashboardEvent::RunCompleted {
            outcome,
            duration_ms,
            cleanup_degraded,
            ..
        } => {
            let icon = if outcome == "succeeded" || outcome == "completed" {
                "+"
            } else {
                "x"
            };
            let cleanup = if *cleanup_degraded {
                "; cleanup degraded"
            } else {
                ""
            };
            (
                "[run]".to_string(),
                icon,
                format!("Run {outcome} in {duration_ms}ms{cleanup}"),
            )
        }
        DashboardEvent::TaskStarted {
            plan_id,
            task_id,
            title,
            phase,
        } => {
            let t = if title.is_empty() {
                String::new()
            } else {
                format!(": \"{title}\"")
            };
            (
                format!("[{plan_id}/{task_id}]"),
                ">",
                format!("Task started{t} [{phase}]"),
            )
        }
        DashboardEvent::TaskCompleted {
            plan_id,
            task_id,
            outcome,
        } => {
            let icon = if outcome == "pass" || outcome == "success" {
                "+"
            } else {
                "x"
            };
            (
                format!("[{plan_id}/{task_id}]"),
                icon,
                format!("Task {outcome}"),
            )
        }
        DashboardEvent::TaskBlocked {
            plan_id,
            task_id,
            reason,
            ..
        } => (
            format!("[{plan_id}/{task_id}]"),
            "-",
            format!("Task blocked: {reason}"),
        ),
        DashboardEvent::TaskPhaseChanged {
            plan_id,
            task_id,
            old_phase,
            new_phase,
        } => (
            format!("[{plan_id}/{task_id}]"),
            ">",
            format!("Phase: {old_phase} -> {new_phase}"),
        ),
        DashboardEvent::AgentSpawned {
            agent_id,
            role,
            model,
            ..
        } => (
            format!("[{agent_id}]"),
            ">",
            format!("Agent spawned: {role} ({model})"),
        ),
        DashboardEvent::AgentOutput {
            agent_id, content, ..
        } => {
            let preview = content.lines().next().unwrap_or("").trim();
            if preview.is_empty() {
                return None;
            }
            let trunc = truncate_chars(preview, 100);
            (format!("[{agent_id}]"), "|", trunc)
        }
        DashboardEvent::AgentCompleted { agent_id, .. } => {
            (format!("[{agent_id}]"), "+", format!("Agent completed"))
        }
        DashboardEvent::GateResult {
            plan_id,
            task_id,
            gate,
            passed,
            ..
        } => {
            let (icon, word) = if *passed {
                ("+", "passed")
            } else {
                ("x", "failed")
            };
            (
                format!("[{plan_id}/{task_id}]"),
                icon,
                format!("Gate {word}: {gate}"),
            )
        }
        DashboardEvent::PhaseTransition { plan_id, from, to } => (
            format!("[{plan_id}]"),
            ">",
            format!("Phase: {from} -> {to}"),
        ),
        DashboardEvent::PlanCheckStarted {
            plan_id,
            step,
            steps,
            command,
            ..
        } => (
            format!("[{plan_id}]"),
            ">",
            format!("Plan check {step}/{steps}: {command}"),
        ),
        DashboardEvent::PlanCheckFinished {
            plan_id,
            step,
            steps,
            name,
            passed,
            stopped_by,
            elapsed_ms,
            ..
        } => {
            let (icon, word) = match (passed, stopped_by) {
                (true, _) => ("+", "passed"),
                (false, Some(_)) => ("-", "stopped"),
                (false, None) => ("x", "failed"),
            };
            (
                format!("[{plan_id}]"),
                icon,
                format!(
                    "Plan check {step}/{steps} {word}: {name} ({} s)",
                    elapsed_ms / 1_000
                ),
            )
        }
        DashboardEvent::DeliveryStarted {
            plan_id, target, ..
        } => (
            format!("[{plan_id}]"),
            ">",
            format!("Delivering into {target}"),
        ),
        DashboardEvent::DeliveryFinished {
            plan_id,
            target,
            state,
            ..
        } => {
            // A delivery a stop cut short stopped; it did not fail.
            let icon = match state.as_str() {
                "delivered" => "+",
                "cancelled" => "-",
                _ => "x",
            };
            (
                format!("[{plan_id}]"),
                icon,
                format!("Delivery into {target}: {state}"),
            )
        }
        DashboardEvent::AttemptSettled {
            plan_id,
            task_id,
            attempt,
            settled,
        } => {
            let icon = if settled.verdict == "passed" {
                "+"
            } else {
                "x"
            };
            let on = settled
                .rung
                .as_deref()
                .map_or_else(String::new, |rung| format!(" on {rung}"));
            let cost = settled
                .cost_usd
                .map_or_else(String::new, |usd| format!(", ${usd:.4}"));
            let climb = if settled.climbed {
                "; climbs a rung"
            } else {
                ""
            };
            (
                format!("[{plan_id}/{task_id}]"),
                icon,
                format!(
                    "Try {attempt}{on} ({}): {}{cost}{climb}",
                    settled.model, settled.verdict
                ),
            )
        }
        DashboardEvent::LadderExhausted {
            plan_id,
            task_id,
            rung,
            model,
            suggestion,
            ..
        } => {
            let rung = rung.as_deref().unwrap_or("-");
            (
                format!("[{plan_id}/{task_id}]"),
                "x",
                format!("Ladder exhausted on {rung} ({model}): {suggestion}"),
            )
        }
        // The spec gate's checks on the base can take minutes before any
        // agent starts (gap-6a319c): say so, and say when they end.
        DashboardEvent::SpecGateStarted {
            tasks_total,
            steps_total,
            ..
        } => {
            if *tasks_total == 0 {
                return None;
            }
            (
                String::new(),
                ">",
                format!(
                    "Checking {tasks_total} tasks' checks on the unchanged base (at most \
                     {steps_total} runs)"
                ),
            )
        }
        // A rung that runs slow says so once (gap-3217a0).
        DashboardEvent::RungSlow {
            plan_id,
            task_id,
            detail,
            ..
        } => (format!("[{plan_id}/{task_id}]"), "!", detail.clone()),
        // A rung the probes skipped at plan start says so, and until when
        // (gap-20301d).
        DashboardEvent::RungSkipped {
            plan_id, detail, ..
        } => (format!("[{plan_id}]"), "!", detail.clone()),
        // A resumed plan says what earlier processes of its run spent, which
        // its budget counts (bug-b7f6a8).
        DashboardEvent::BudgetCarried {
            plan_id, detail, ..
        } => (format!("[{plan_id}]"), ">", detail.clone()),
        // A provider out of usage or unable to bill says why (bug-390e4b).
        DashboardEvent::ProviderExhausted {
            plan_id,
            task_id,
            detail,
            ..
        } => (format!("[{plan_id}/{task_id}]"), "!", detail.clone()),
        // A reply roko stopped while it only reasoned says so (gap-f3f950).
        DashboardEvent::ReasoningCut {
            plan_id,
            task_id,
            detail,
            ..
        } => (format!("[{plan_id}/{task_id}]"), "!", detail.clone()),
        // A step that took a while on the base says so as it ends
        // (gap-e02ec4); a quick or cached one does not.
        DashboardEvent::SpecGateStep {
            plan_id,
            task_id,
            run,
            step,
            passed,
            ms,
            cached,
        } => {
            if *cached || *ms < 10_000 {
                return None;
            }
            #[allow(clippy::cast_precision_loss)]
            let secs = *ms as f64 / 1000.0;
            let ended = if *passed { "passed" } else { "failed" };
            (
                format!("[{plan_id}/{task_id}]"),
                ">",
                format!("Base run {run}, step {step} {ended} in {secs:.1} s"),
            )
        }
        DashboardEvent::SpecGateFinished {
            elapsed_ms,
            blocked,
            cached,
            ..
        } => {
            if *elapsed_ms < 1_000 {
                return None;
            }
            #[allow(clippy::cast_precision_loss)]
            let secs = *elapsed_ms as f64 / 1000.0;
            let icon = if *blocked == 0 { "+" } else { "x" };
            let from_cache = match cached {
                Some(cached) if *cached > 0 => format!(" ({cached} from the cache)"),
                _ => String::new(),
            };
            (
                String::new(),
                icon,
                format!("Spec gate done in {secs:.1} s, {blocked} tasks blocked{from_cache}"),
            )
        }
        DashboardEvent::Error { message } => {
            let trunc = truncate_chars(message, 120);
            (String::new(), "x", format!("Error: {trunc}"))
        }
        DashboardEvent::EventLogEntry {
            event_type,
            plan_id,
            task_id,
            message,
            ..
        } => {
            let scope = if plan_id.is_empty() && task_id.is_empty() {
                String::new()
            } else if task_id.is_empty() {
                format!("[{plan_id}]")
            } else {
                format!("[{plan_id}/{task_id}]")
            };
            (scope, ">", format!("{event_type}: {message}"))
        }
        DashboardEvent::JobExecutionStarted {
            job_id,
            job_type,
            agent_id,
        } => (
            format!("[{job_id}]"),
            ">",
            format!("Job started: {job_type} (agent {agent_id})"),
        ),
        DashboardEvent::JobProgress {
            job_id,
            percent,
            message,
        } => (
            format!("[{job_id}]"),
            ">",
            format!("Job {percent}%: {message}"),
        ),
        DashboardEvent::PaymentReceived {
            feed_id,
            protocol,
            amount_korai,
            payer,
            payee,
        } => (
            format!("[feed:{feed_id}]"),
            "+",
            format!("Payment {amount_korai:.4} KORAI via {protocol}: {payer} -> {payee}"),
        ),
        DashboardEvent::SettlementCompleted {
            protocol,
            batch_size,
            total_korai,
        } => (
            format!("[settlement:{protocol}]"),
            "+",
            format!("Settled {batch_size} payment(s), {total_korai:.4} KORAI total"),
        ),
        DashboardEvent::ProjectionUpdated {
            projection_id,
            version,
            source_lens,
        } => (
            format!("[projection:{projection_id}]"),
            ">",
            format!("Updated to v{version} by {source_lens}"),
        ),
        // Bulk data refresh events are not useful for CLI streaming.
        DashboardEvent::EfficiencyEvent { .. }
        | DashboardEvent::Diagnosis { .. }
        | DashboardEvent::ExperimentWinnersUpdated { .. }
        | DashboardEvent::CFactorTrendUpdated { .. }
        | DashboardEvent::EpisodeRecorded { .. }
        | DashboardEvent::TaskOutputAppended { .. }
        | DashboardEvent::CascadeRouterUpdated { .. }
        | DashboardEvent::GateThresholdsUpdated { .. }
        | DashboardEvent::MarketplaceJobsUpdated { .. }
        | DashboardEvent::KnowledgeEntriesUpdated { .. }
        | DashboardEvent::EfficiencyTrendUpdated { .. }
        | DashboardEvent::FeedTick { .. }
        | DashboardEvent::FeedAgentOnline { .. }
        | DashboardEvent::FeedAgentOffline { .. }
        | DashboardEvent::InboxItemReceived { .. }
        | DashboardEvent::InboxApprove { .. }
        | DashboardEvent::InboxReject { .. }
        | DashboardEvent::InboxDefer { .. }
        | DashboardEvent::InboxDismiss { .. }
        | DashboardEvent::ChainBlock { .. }
        | DashboardEvent::ChainTx { .. }
        | DashboardEvent::ChainContractEvent { .. }
        | DashboardEvent::AgentHeartbeat { .. }
        | DashboardEvent::PlanCheckHeartbeat { .. }
        | DashboardEvent::GateRungStarted { .. }
        | DashboardEvent::GateOutputLine { .. }
        | DashboardEvent::AffectUpdated { .. }
        | DashboardEvent::AgentTopologyUpdated { .. }
        | DashboardEvent::CriticalPathEtaUpdated { .. }
        | DashboardEvent::CostAnomaly { .. }
        | DashboardEvent::CrossCutCascade { .. }
        | DashboardEvent::LoopHealth { .. }
        | DashboardEvent::LoopTransition { .. }
        | DashboardEvent::EvUpdate { .. }
        | DashboardEvent::M1Episode { .. }
        | DashboardEvent::SelfModelCalibration { .. }
        | DashboardEvent::RouteDecided { .. }
        | DashboardEvent::PromptAssembled { .. }
        | DashboardEvent::RetryFeedback { .. }
        | DashboardEvent::KnowledgeWritten { .. }
        | DashboardEvent::PlaybookWritten { .. }
        | DashboardEvent::EffectStaged { .. }
        | DashboardEvent::EffectDecided { .. }
        | DashboardEvent::ConfirmWaiting { .. }
        | DashboardEvent::ConfirmResolved { .. }
        | DashboardEvent::AttemptMerged { .. }
        | DashboardEvent::CallCost { .. }
        | DashboardEvent::SnapshotRebased { .. } => return None,
    };

    let line = if pfx.is_empty() {
        format!("{icon} {msg}")
    } else {
        format!("{pfx} {icon} {msg}")
    };

    if color {
        // Colorize by icon type.
        let colored = match icon {
            "+" => format!("\x1b[32m{line}\x1b[0m"),
            "x" => format!("\x1b[31m{line}\x1b[0m"),
            ">" => format!("\x1b[33m{line}\x1b[0m"),
            "|" => format!("\x1b[2m{line}\x1b[0m"),
            _ => line,
        };
        Some(colored)
    } else {
        Some(line)
    }
}

/// The first `max_chars` characters of `value`, with `...` when it is longer.
fn truncate_chars(value: &str, max_chars: usize) -> String {
    let mut out: String = value.chars().take(max_chars).collect();
    if value.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_event_plan_started() {
        use roko_core::dashboard_snapshot::DashboardEvent;
        let event = DashboardEvent::PlanStarted {
            plan_id: "my-plan".to_string(),
            tasks_total: 0,
        };
        let line = format_dashboard_event(&event, false).unwrap();
        assert!(line.contains("[my-plan]"));
        assert!(line.contains("Plan started"));
    }

    #[test]
    fn format_event_gate_result_pass() {
        use roko_core::dashboard_snapshot::DashboardEvent;
        let event = DashboardEvent::GateResult {
            plan_id: "p".to_string(),
            task_id: "t".to_string(),
            gate: "compile".to_string(),
            passed: true,
            output_text: None,
        };
        let line = format_dashboard_event(&event, false).unwrap();
        assert!(line.contains("[p/t]"));
        assert!(line.contains("Gate passed: compile"));
    }

    #[test]
    fn format_event_gate_result_fail() {
        use roko_core::dashboard_snapshot::DashboardEvent;
        let event = DashboardEvent::GateResult {
            plan_id: "p".to_string(),
            task_id: "t".to_string(),
            gate: "test".to_string(),
            passed: false,
            output_text: None,
        };
        let line = format_dashboard_event(&event, false).unwrap();
        assert!(line.contains("Gate failed: test"));
    }

    #[test]
    fn format_event_color_has_ansi() {
        use roko_core::dashboard_snapshot::DashboardEvent;
        let event = DashboardEvent::PlanCompleted {
            plan_id: "p".to_string(),
            success: true,
            outcome: None,
        };
        let colored = format_dashboard_event(&event, true).unwrap();
        assert!(colored.contains("\x1b[32m"), "expected green ANSI");
        let plain = format_dashboard_event(&event, false).unwrap();
        assert!(!plain.contains("\x1b["), "expected no ANSI escapes");
    }

    #[test]
    fn format_event_skips_bulk_events() {
        use roko_core::dashboard_snapshot::DashboardEvent;
        let event = DashboardEvent::CascadeRouterUpdated {
            snapshot_json: "{}".to_string(),
        };
        assert!(format_dashboard_event(&event, false).is_none());
    }

    #[test]
    fn format_event_error() {
        use roko_core::dashboard_snapshot::DashboardEvent;
        let event = DashboardEvent::Error {
            message: "something broke".to_string(),
        };
        let line = format_dashboard_event(&event, false).unwrap();
        assert!(line.contains("Error: something broke"));
    }

    #[test]
    fn format_event_projection_updated() {
        use roko_core::dashboard_snapshot::DashboardEvent;
        let event = DashboardEvent::ProjectionUpdated {
            projection_id: "cost_meter".to_string(),
            version: 3,
            source_lens: "cost-monitor".to_string(),
        };
        let line = format_dashboard_event(&event, false).unwrap();
        assert!(line.contains("[projection:cost_meter]"));
        assert!(line.contains("Updated to v3 by cost-monitor"));
    }

    #[test]
    fn format_event_payment_and_settlement_are_visible() {
        use roko_core::dashboard_snapshot::DashboardEvent;
        let payment = DashboardEvent::PaymentReceived {
            feed_id: "prices".into(),
            protocol: "x402".into(),
            amount_korai: 1.25,
            payer: "agent-a".into(),
            payee: "agent-b".into(),
        };
        let payment_line = format_dashboard_event(&payment, false).unwrap();
        assert!(payment_line.contains("[feed:prices]"));
        assert!(payment_line.contains("1.2500 KORAI"));

        let settlement = DashboardEvent::SettlementCompleted {
            protocol: "mpp".into(),
            batch_size: 3,
            total_korai: 4.5,
        };
        let settlement_line = format_dashboard_event(&settlement, false).unwrap();
        assert!(settlement_line.contains("[settlement:mpp]"));
        assert!(settlement_line.contains("3 payment(s)"));
    }
}

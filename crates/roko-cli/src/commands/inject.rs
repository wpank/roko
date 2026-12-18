//! `roko inject <session> <payload>`: send a directive, abort or context signal
//! to a running session or plan run.

use crate::*;

/// What `roko inject` tells the operator when no plan run answers.
const INJECT_UNAVAILABLE_HINT: &str =
    "No plan run in this workspace is listening; start one with `roko plan run`.";

/// What `roko inject` tells the operator when a plan run refuses.
const INJECT_REFUSED_HINT: &str =
    "Name a running plan, or its checkpoint run, from `roko plan status`.";

pub(crate) async fn cmd_inject(
    cli: &Cli,
    session: String,
    kind_str: &str,
    payload: String,
) -> Result<i32> {
    let inject_kind = InjectKind::parse(kind_str).map_err(|e| anyhow!("{e}"))?;
    let wd = resolve_workdir(cli);
    let request = InjectRequest::new(session.clone(), inject_kind.clone(), payload, wd);

    // Validation errors (empty session, empty payload for directive/context) remain
    // more specific than the delivery errors below.
    request.validate().map_err(|e| anyhow!("{e}"))?;

    // The plan run that runs the plan, or the checkpoint run, `session`
    // names must acknowledge the request: nothing else counts as delivered,
    // and nothing is written here (#325, gap-f118b3).
    let wire = request.to_wire();
    let reply = roko_cli::inject::deliver(&request.workdir, &wire).await;
    let (code, message) = match reply {
        Some(reply) if reply.outcome == roko_cli::inject::InjectOutcome::Accepted => {
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({
                        "code": "inject_accepted",
                        "message": reply.message,
                        "kind": inject_kind.as_str(),
                        "session": session,
                        "request_id": wire.request_id,
                    })
                );
            } else {
                println!("Injected {inject_kind} -> {session}: {}", reply.message);
            }
            return Ok(EXIT_SUCCESS);
        }
        Some(reply) if reply.outcome == roko_cli::inject::InjectOutcome::UnknownSession => {
            ("inject_unknown_session", reply.message)
        }
        Some(reply) => ("inject_rejected", reply.message),
        None => (
            "inject_transport_unavailable",
            "no plan run is listening".to_string(),
        ),
    };
    let hint = if code == "inject_transport_unavailable" {
        INJECT_UNAVAILABLE_HINT
    } else {
        INJECT_REFUSED_HINT
    };
    if cli.json {
        println!(
            "{}",
            serde_json::json!({
                "code": code,
                "message": message,
                "hint": hint,
                "kind": inject_kind.as_str(),
                "session": session,
            })
        );
    } else {
        eprintln!("Error: inject {inject_kind} -> session {session} was not delivered: {message}");
        eprintln!("Hint: {hint}");
    }
    Ok(EXIT_FAILURE)
}

//! Visual demo of the inline rendering primitives a one-task run uses, the
//! markdown renderer and the live spinner.
//!
//! Run with: cargo run -p roko-cli --example inline_demo

use std::time::Duration;

use crossterm::event::{self, Event, KeyCode};
use ratatui::layout::{Constraint, Layout};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use roko_cli::inline::markdown;
use roko_cli::inline::primitives::*;
use roko_cli::inline::styled;
use roko_cli::inline::symbols;
use roko_cli::inline::terminal::InlineTerminal;
use roko_cli::tui::Theme;

const REVEAL: Duration = Duration::from_millis(25);
const FAST: Duration = Duration::from_millis(12);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut term = InlineTerminal::new()?;
    let theme = *term.theme();

    pause(200);
    term.push_lines_revealed(
        &[
            styled::section_start(
                &theme,
                "roko",
                "inline rendering engine",
                Some("run primitives"),
            ),
            styled::continuation(&theme, "", "press any key to advance", None),
        ],
        REVEAL,
    )?;
    term.push_blank()?;
    wait_key(&mut term, &theme)?;

    // ── 1. RunBlock ─────────────────────────────────────
    term.push_separator()?;
    pause(100);

    let block = RunBlockData {
        agent_name: "auditor@v1".into(),
        identity: Some("eid://roko/auditor.v1".into()),
        attested: true,
        predicted_cost: Some(0.043),
        predicted_time: Some(12.4),
        predicted_route: Some("haiku".into()),
        gate_verdicts: vec![
            ("compile".into(), true),
            ("test".into(), true),
            ("clippy".into(), true),
            ("secret_scan".into(), false),
        ],
        knowledge_loaded: Some(KnowledgeInfo {
            count: 7,
            topic: "/infra/payments-svc".into(),
            agent_count: 3,
            avg_confidence: 0.91,
        }),
        actual_cost: Some(0.031),
        actual_route: Some("haiku".into()),
        actual_time: Some(9.8),
        tool_calls: vec![
            ToolCallInfo {
                name: "ReadFile".into(),
                summary: "src/auth.rs (247 lines)".into(),
                duration_s: 0.3,
            },
            ToolCallInfo {
                name: "Edit".into(),
                summary: "src/auth.rs:42 (+3 -1)".into(),
                duration_s: 0.1,
            },
            ToolCallInfo {
                name: "Bash".into(),
                summary: "cargo test --lib".into(),
                duration_s: 2.1,
            },
        ],
        deposited_count: 2,
        deposited_path: Some("/infra/payments-svc".into()),
        chain_block: Some(4821),
    };
    term.push_lines_revealed(&block.to_lines(&theme), REVEAL)?;
    term.push_blank()?;
    wait_key(&mut term, &theme)?;

    // ── 2. GateBlock ────────────────────────────────────
    term.push_separator()?;
    pause(100);

    let gates = GateBlockData {
        policy: Some("prod-sec".into()),
        rungs: vec![
            GateRung {
                name: "compile".into(),
                status: GateStatus::Passed {
                    summary: "0 errors (142 crates)".into(),
                    duration_s: 2.1,
                },
            },
            GateRung {
                name: "clippy".into(),
                status: GateStatus::Passed {
                    summary: "0 warnings".into(),
                    duration_s: 0.8,
                },
            },
            GateRung {
                name: "test".into(),
                status: GateStatus::Passed {
                    summary: "11/11 pass".into(),
                    duration_s: 3.4,
                },
            },
            GateRung {
                name: "secret_scan".into(),
                status: GateStatus::Failed {
                    reason: "AWS_SECRET in env.yaml:14".into(),
                    duration_s: 0.3,
                },
            },
            GateRung {
                name: "diff".into(),
                status: GateStatus::Skipped,
            },
            GateRung {
                name: "llm_judge".into(),
                status: GateStatus::Pending,
            },
            GateRung {
                name: "verify".into(),
                status: GateStatus::Pending,
            },
        ],
    };
    term.push_lines_revealed(&gates.to_lines(&theme), Duration::from_millis(50))?;
    term.push_blank()?;
    wait_key(&mut term, &theme)?;

    // ── 3. Markdown ─────────────────────────────────────
    term.push_separator()?;
    pause(100);

    let md = r#"## Analysis Summary

The Q3 earnings data shows **significant margin compression** across mid-cap fintech:

| Company | Revenue | Margin | QoQ    |
|---------|---------|--------|--------|
| Stripe  | $4.2B   | 23%    | -2.1pp |
| Block   | $5.1B   | 18%    | -3.4pp |
| Adyen   | $2.1B   | 31%    | +0.8pp |

Key findings:

- Interchange revenue declined *12% QoQ*
- Payment processing margins compressed by ~200bps
- Cross-border volumes remained strong (+14% YoY)

```rust
fn calculate_margin(revenue: f64, costs: f64) -> f64 {
    (revenue - costs) / revenue * 100.0
}
```

> This analysis was generated from 7 signals across 3 agents
> with an average confidence of 0.91.
"#;

    term.push_lines_revealed(
        &[styled::section_start(
            &theme,
            "markdown",
            "LLM output rendering",
            None,
        )],
        REVEAL,
    )?;
    let md_lines = markdown::render_markdown_with_bar(md, &theme);
    term.push_lines_revealed(&md_lines, FAST)?;
    term.push_lines(&[styled::section_end(&theme, "", "")])?;
    term.push_blank()?;
    wait_key(&mut term, &theme)?;

    // ── 4. Live spinner ─────────────────────────────────
    term.push_separator()?;
    term.push_lines(&[Line::from(vec![
        Span::styled("  Spinner demo ", theme.text()),
        Span::styled("— press any key to exit", theme.muted()),
    ])])?;

    let start = std::time::Instant::now();
    loop {
        let elapsed = start.elapsed().as_secs_f64();
        let tick = (elapsed * 10.0) as u64;

        term.draw(|frame| {
            let area = frame.area();
            let chunks = Layout::vertical([
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .split(area);

            let spinner = styled::spinner_line(&theme, tick, "Processing agent task...", elapsed);
            frame.render_widget(Paragraph::new(spinner), chunks[1]);

            let status = styled::status_bar(
                &theme,
                0.082,
                12121,
                3193,
                "haiku",
                Some((elapsed / 8.0).min(1.0)),
            );
            frame.render_widget(Paragraph::new(status), chunks[3]);
        })?;

        if event::poll(Duration::from_millis(33))? {
            if let Event::Key(_) = event::read()? {
                break;
            }
        }
    }

    // ── Finish ──────────────────────────────────────────
    term.push_separator()?;
    pause(200);
    term.push_lines_revealed(
        &[Line::from(vec![
            Span::styled(format!("{} ", symbols::PASS), theme.success()),
            Span::styled("all run primitives rendered".to_string(), theme.success()),
        ])],
        REVEAL,
    )?;
    term.push_blank()?;

    drop(term);
    Ok(())
}

fn pause(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn wait_key(term: &mut InlineTerminal, theme: &Theme) -> Result<(), Box<dyn std::error::Error>> {
    term.draw(|frame| {
        let area = frame.area();
        let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(area);

        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(format!("{} ", symbols::PROMPT), theme.accent()),
                Span::styled("press any key".to_string(), theme.muted()),
            ])),
            chunks[1],
        );
    })?;

    loop {
        if event::poll(Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                if !matches!(key.code, KeyCode::Modifier(_)) {
                    return Ok(());
                }
            }
        }
    }
}

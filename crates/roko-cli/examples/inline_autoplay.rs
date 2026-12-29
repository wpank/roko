//! Non-interactive autoplay of the inline primitives a one-task run uses and
//! the markdown renderer. Outputs to stdout without raw mode — works in pipes and CI.
//!
//! Run with: cargo run -p roko-cli --example inline_autoplay

use roko_cli::inline::markdown;
use roko_cli::inline::plaintext::print_plain;
use roko_cli::inline::primitives::*;
use roko_cli::inline::symbols;
use roko_cli::tui::Theme;

fn main() {
    let theme = Theme::dark();

    section("1. RunBlock — completed run summary");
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
    print_plain(&block.to_lines(&theme));

    section("2. GateBlock — gate pipeline with per-rung status");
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
    print_plain(&gates.to_lines(&theme));

    section("3. Markdown — rendered LLM output");
    let md = r#"## Analysis Summary

The Q3 earnings data shows **significant margin compression**:

| Company | Revenue | Margin |
|---------|---------|--------|
| Stripe  | $4.2B   | 23%    |
| Block   | $5.1B   | 18%    |

Key findings:
- Interchange revenue declined *12% QoQ*
- Cross-border volumes remained strong

```rust
fn calculate_margin(revenue: f64, costs: f64) -> f64 {
    (revenue - costs) / revenue * 100.0
}
```

> Generated from 7 signals across 3 agents.
"#;
    let md_lines = markdown::render_markdown_with_bar(md, &theme);
    print_plain(&md_lines);

    println!();
    println!("{} all run primitives rendered", symbols::PASS);
}

fn section(title: &str) {
    println!();
    println!("─── {title} ───");
    println!();
}

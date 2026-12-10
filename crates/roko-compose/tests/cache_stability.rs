//! Provider prompt caching needs a byte-stable prefix: tasks of one role share
//! the role tier of the system prompt (identity, conventions, model format,
//! tool policy) byte for byte, whatever their task, files or domain.

use roko_compose::role_identity::IMPLEMENTER;
use roko_compose::{RoleSystemPromptSpec, TaskContext};
use roko_core::AgentRole;

/// The marker `SystemPromptBuilder` puts after the last section of the role tier.
const ROLE_TIER_END: &str = "<!-- cache:system -->";

fn task_prompt(task: &str, files: &str) -> String {
    RoleSystemPromptSpec::new(
        AgentRole::Implementer,
        TaskContext::new(task)
            .with_plan_id("013-model-routing")
            .with_workspace("roko")
            .with_file_context(files),
        "read_file,write_file,edit_file,bash",
    )
    .with_extra_conventions("- Keep role and workspace layers byte-stable across tasks.")
    .with_cache_markers()
    .build()
}

fn role_tier(prompt: &str) -> &str {
    let end = prompt
        .find(ROLE_TIER_END)
        .unwrap_or_else(|| panic!("no {ROLE_TIER_END} marker in:\n{prompt}"));
    &prompt[..end]
}

#[test]
fn cache_prefix_stable_across_tasks() {
    let prompts = [
        task_prompt(
            "Insert Anthropic cache markers",
            "crates/roko-agent/src/translate/claude.rs",
        ),
        task_prompt(
            "Normalize prompt content",
            "crates/roko-compose/src/system_prompt_builder.rs",
        ),
        task_prompt(
            "Verify cache prefix stability",
            "crates/roko-compose/tests/cache_stability.rs",
        ),
    ];

    let first_line = IMPLEMENTER.lines().next().expect("identity text");
    assert!(
        role_tier(&prompts[0]).contains(first_line),
        "{}",
        prompts[0]
    );
    assert_eq!(role_tier(&prompts[0]), role_tier(&prompts[1]));
    assert_eq!(role_tier(&prompts[0]), role_tier(&prompts[2]));
    assert_ne!(prompts[0], prompts[1], "the task tiers differ");
}

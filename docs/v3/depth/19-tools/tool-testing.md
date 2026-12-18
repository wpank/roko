# Tool Testing

> Depth file for [19-TOOLS-PLUGINS](../../19-TOOLS-PLUGINS.md) -- the tests that cover roko's
> tools, the tool policy and plugins, where they live and how to run them.

---

## 1. Overview

Tool tests are ordinary Rust unit and integration tests, in the crate that owns the code they
check. None calls a model: the fixtures that name the tool a model should pick are checked
against the catalog, not put to an LLM (section 2.3). CI's `Test + Clippy` job runs them all with
`cargo test --workspace --no-fail-fast`; no workflow runs a model-backed evaluation or red-team
suite.

| Subject | Where |
|---|---|
| Built-in catalog and catalog validation | `crates/roko-std/src/tool/registry.rs` |
| Built-in definitions | `crates/roko-std/tests/golden_tools.rs` |
| Built-in handlers | `crates/roko-std/tests/builtin_handlers.rs`, `crates/roko-std/tests/property_tests.rs` |
| Per-tier sandbox defaults and command validation | `crates/roko-std/src/tool/sandbox_config.rs` |
| Shell-command policy on every agent path | `crates/roko-agent/src/safety/shell_policy_tests.rs` |
| Tool policy per role, dispatch through the safety layer | `crates/roko-agent/src/safety/tool_policy.rs`, `crates/roko-agent/tests/` |
| Plugin manifests, tiers, capabilities, resolution | `crates/roko-plugin/src/manifest.rs`, `crates/roko-core/src/plugin.rs` |
| Signed packages | `crates/roko-plugin/src/registry.rs`, `crates/roko-cli/tests/extension_registry_relay.rs` |
| Plugin loading and declarative tool execution | `crates/roko-cli/src/runner/extension_loader.rs` |
| Event sources | `crates/roko-plugin/src/lib.rs`, `crates/roko-plugin/tests/sdk.rs` |

---

## 2. Built-in Tools (roko-std)

### 2.1 Catalog

The unit tests in `crates/roko-std/src/tool/registry.rs`:

- `builtin_count_matches`, `all_len_matches_tool_count` -- `ROKO_BUILTIN_TOOLS` and
  `BUILTIN_TOOL_NAMES` have `TOOL_COUNT` entries;
- `no_duplicate_names`, `builtin_tool_names_match_definitions`,
  `std_tool_names_are_the_tools_roko_std_runs_itself`;
- `github_tool_catalog_entries` -- the GitHub MCP tools, with their source, category and
  write flags;
- `validate_unknown_tool_is_err`, `validate_known_tool_with_non_object_args_is_err` --
  `validate_args` against a tool's schema;
- `validate_default_registry_has_no_issues`, `validate_detects_unhandled_tool`,
  `validate_runtime_plugin_handler_parity`, `validate_mcp_tools_not_flagged_as_unhandled`,
  `validate_detects_duplicate_names`, `validate_detects_missing_handler`,
  `validate_detects_deprecated_tool` -- `validate_tool_catalog` and
  `validate_tool_catalog_with_handler`;
- `sandbox_register_plugin_stores_config`, `sandbox_for_tool_resolves_via_source`,
  `sandbox_multiple_plugins_independent_configs` -- `DynamicToolRegistry::register_plugin`.

`crates/roko-std/tests/golden_tools.rs` has one `golden_<tool>` test per local tool (a name, a
description, an object schema) and `golden_all_shipped_tools_present`.

### 2.2 Handlers

`crates/roko-std/tests/builtin_handlers.rs` runs each handler through `ToolHandler::execute` with
a temporary directory as the worktree, so the path checks meet a real filesystem (for example
`read_file_returns_contents`).

### 2.3 Properties, Shell Inputs and Selection Fixtures

`crates/roko-std/tests/property_tests.rs` has three parts:

- **proptest properties**: `read_file_never_panics`, `read_file_existing_returns_ok`,
  `write_read_roundtrip`, `edit_file_idempotent`, `grep_never_panics`, `glob_never_panics`;
- **`red_team`**: `bash` given injection-shaped, empty, NUL-carrying and very long commands. The
  tests check that the handler returns without panicking, not what it allows: the shell policy
  is tested in roko-agent (section 3.1);
- **`eval_fixtures`**: task descriptions, each with the tool a model should pick
  (`EVAL_CASES`). `all_eval_tools_have_handlers`, `all_eval_tools_in_registry` and
  `eval_cases_have_relevant_descriptions` check that the tool exists, has a handler, and that
  the description uses words of that tool. No model is asked.

### 2.4 Sandbox Defaults

`crates/roko-std/src/tool/sandbox_config.rs`: `sandbox_tier1_is_most_restricted` through
`sandbox_tier5_is_unrestricted`, `sandbox_tiers_form_ascending_permissiveness`, the
`sandbox_validate_command_rejects_*` tests (pipe, semicolon, `&&`, `||`, backtick, `$(`,
redirections, heredoc, background `&`), the path-traversal checks of `validate()`, and
`sanitize_command`.

---

## 3. Safety and Tool Policy (roko-agent)

### 3.1 Shell-Command Policy

`crates/roko-agent/src/safety/shell_policy_cases.txt` is a table of `deny <command>` and
`allow <command>` lines. `shell_policy_tests.rs` runs every line on each path an agent's shell
command takes (the in-process tool loop's `SafetyLayer` in front of roko-std's `bash`, the
Claude CLI's PreToolUse hook, the Codex broker, a CLI agent's launch) and expects the same
verdict on each. roko-acp's tests run its `bash` tool on the same table.

### 3.2 Tool Policy

- `agent_role_tool_permissions_follow_the_profiles` (`crates/roko-agent/src/safety/tool_policy.rs`)
  -- what each role may do, from its roko-std profile through the tool policy; a role with
  neither a contract nor a profile gets nothing.
- `crates/roko-agent/tests/role_tools.rs` -- role-scoped tool allow-lists enforced through
  `ToolDispatcher` and `SafetyLayer`.
- `crates/roko-agent/tests/safety_integration.rs` -- a dispatcher with a `SafetyLayer` never
  reaches the handler of a call it blocks.
- `crates/roko-agent/tests/tool_conformance.rs` -- every `ToolCategory` produces a matching
  `ToolStarted` and `ToolFinished` transcript pair.

---

## 4. Plugins

### 4.1 Manifests and Resolution (roko-plugin, roko-core)

The unit tests in `crates/roko-plugin/src/manifest.rs`:

- parsing: `parse_minimal_manifest`, `parse_full_manifest`, `roundtrip_serialization`,
  `rejects_empty_name`, `rejects_duplicate_tool_names`, `rejects_tool_with_empty_command`,
  `default_timeout_is_30s`, the trigger tests;
- tiers and capabilities: `infers_tiers_and_tool_capability_for_legacy_manifests`,
  `explicit_tier_and_capabilities_roundtrip`, `rejects_capabilities_outside_effective_tier`;
- sandboxes: `sandbox_defaults_and_tool_override_deserialize`, `sandbox_validation_fails_closed`
  (absolute or unallowed `working_dir`, metacharacters, traversal, a bad environment name),
  `security_sensitive_manifest_sections_reject_unknown_fields`;
- resolution: `resolve_plugins_selects_highest_version_and_dependency_order`,
  `resolve_plugins_preserves_first_root_for_equal_versions`,
  `resolve_plugins_allows_version_mismatch_but_preserves_dependency_order`,
  `resolve_plugins_rejects_missing_dependencies_and_cycles`,
  `resolve_plugins_rejects_invalid_semantic_versions`.

`crates/roko-core/src/plugin.rs` has `declared_capabilities_are_bounded_by_tier` and
`tier_and_capability_serde_are_stable`.

### 4.2 Signed Packages

`crates/roko-plugin/src/registry.rs` builds packages with WASM modules written in `wat`:
`signed_package_rejects_tampered_checksum`,
`signed_package_authenticates_canonical_dependency_requirements`,
`invalid_or_undeclared_dependency_requirements_are_rejected`,
`schema_one_name_only_packages_remain_verifiable`.

`crates/roko-cli/tests/extension_registry_relay.rs` publishes to an in-process agent-relay and
installs from it: `relay_publish_and_recursive_verified_install_round_trip`,
`relay_publish_rejects_wrong_bearer_and_signing_key`,
`relay_enforces_ranges_selects_recursively_and_rejects_conflicts_and_cycles`.

### 4.3 Loading and Execution (roko-cli)

The unit tests in `crates/roko-cli/src/runner/extension_loader.rs`:

- the catalog: `declarative_conversion_uses_canonical_plugin_name_and_exec_contract`,
  `discovered_declarative_tool_is_advertised_and_executable`,
  `runtime_loader_resolves_versions_across_all_roots_and_orders_dependencies`,
  `runtime_loader_skips_unresolved_plugin_set_when_dependency_is_missing`,
  `runtime_loader_skips_manifest_disabled_plugins`;
- each call's checks: `declarative_handler_rechecks_tier_before_spawn`,
  `declarative_handler_rechecks_runtime_capabilities_before_spawn`,
  `declarative_handler_requires_runtime_network_grant`,
  `declarative_handler_only_inherits_allowlisted_environment`,
  `declarative_handler_rejects_environment_without_secret_capability`,
  `declarative_handler_rejects_symlink_working_directory_escape`;
- limits and confinement: `declarative_handler_enforces_its_own_timeout`,
  `declarative_handler_stops_at_combined_output_limit`,
  `declarative_handler_timeout_removes_descendant_processes`,
  `unsupported_confinement_denies_before_spawning_plugin_binary`, and on macOS
  `seatbelt_denies_signalling_processes_outside_plugin_sandbox` and
  `seatbelt_denies_loopback_network_without_network_capability`;
- extension manifests: the `parse_extension_manifest_*` and `scan_extension_manifests_*` tests,
  `wasm_extension_rejects_wasi_imports_and_excess_memory`,
  `configured_required_manifest_validation_failure_is_reported`,
  `out_of_tree_native_manifest_is_not_registered_as_noop`.

A test that spawns a plugin command returns early on a host without Seatbelt or firejail. Two
WASM tests that would run a hook are `#[ignore]`d, since roko has no WASM runtime.

---

## 5. Running Them

```bash
cargo test -p roko-std                                   # catalog, definitions, handlers, sandbox
cargo test -p roko-agent --lib safety::                  # shell policy, tool policy
cargo test -p roko-agent --test role_tools --test safety_integration --test tool_conformance
cargo test -p roko-plugin                                # manifests, resolution, packages, event sources
cargo test -p roko-cli --lib runner::extension_loader    # plugin loading and execution
cargo test -p roko-cli --test extension_registry_relay   # publish and install through a relay
```

A new built-in tool needs its `golden_<tool>` test and handler tests, and changes `TOOL_COUNT`,
which `builtin_count_matches` checks. A change to the manifest schema needs a parse test in
roko-plugin; a change to what a declarative tool may do, a handler test in `extension_loader.rs`.

---

*Derived from: v1/18-tools/07-tool-testing.md, and rewritten as the tests in the tree.
Chain-domain test infrastructure (SessionShim with mirage-rs, chain-specific red-team vectors)
is in the chain domain plugin documentation.*

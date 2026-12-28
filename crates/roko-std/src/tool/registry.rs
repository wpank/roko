//! [`StaticToolRegistry`] — compile-time registry of shipped built-ins (§36.9).
//!
//! This unit struct implements [`roko_core::tool::ToolRegistry`] over
//! the shared [`super::builtin::ROKO_BUILTIN_TOOLS`] slice. Every Roko
//! deployment uses this registry as its base tool set; config-driven
//! extensions (MCP tools, role overrides) layer on top through a
//! separate compound registry (shipped in a later phase).

use std::collections::HashMap;

use roko_core::error::{Result, RokoError};
use roko_core::tool::{ToolDef, ToolRegistry};
#[allow(unused_imports)]
use tracing;

use super::builtin::{ROKO_BUILTIN_TOOLS, STD_TOOL_NAMES};
use super::sandbox_config::SandboxConfig;

/// Registry of the built-in Roko tools (§36.b).
///
/// Zero-sized: the definitions live in the
/// [`ROKO_BUILTIN_TOOLS`] static. Lookups are a linear scan —
/// The built-in set is small enough that a hashmap would be slower after
/// allocation overhead.
#[derive(Debug, Clone, Copy, Default)]
pub struct StaticToolRegistry;

impl StaticToolRegistry {
    /// Construct the registry. Cheap (zero-sized).
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Number of built-in tools — always [`super::builtin::TOOL_COUNT`].
    #[must_use]
    pub fn len(&self) -> usize {
        ROKO_BUILTIN_TOOLS.len()
    }

    /// Is the registry empty? Always `false` for the static registry.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        ROKO_BUILTIN_TOOLS.is_empty()
    }
}

impl ToolRegistry for StaticToolRegistry {
    fn get(&self, name: &str) -> Option<&ToolDef> {
        ROKO_BUILTIN_TOOLS.iter().find(|t| t.name == name)
    }

    fn all(&self) -> &[ToolDef] {
        ROKO_BUILTIN_TOOLS.as_slice()
    }

    fn validate_args(&self, name: &str, args: &serde_json::Value) -> Result<()> {
        let def = self
            .get(name)
            .ok_or_else(|| RokoError::invalid(format!("unknown tool: {name}")))?;
        validate_against_schema(&def.parameters, args)
    }
}

// ─── DynamicToolRegistry ─────────────────────────────────────────────────

/// A runtime-extensible registry that merges built-in tools with plugin-declared
/// tools (§E32-T02).
///
/// The registry starts with a snapshot of [`ROKO_BUILTIN_TOOLS`] and allows
/// additional [`ToolDef`]s to be registered at runtime via [`Self::register`].
/// All tools (static + dynamic) are stored in a single owned `Vec<ToolDef>` so
/// that [`ToolRegistry::get`] and [`ToolRegistry::all`] can return references
/// with the struct's own lifetime.
///
/// # Sandbox inheritance
///
/// Plugin tools registered via [`Self::register_plugin`] automatically inherit
/// the plugin's [`SandboxConfig`]. The config is stored in a side-map keyed by
/// plugin name and is accessible via [`Self::sandbox_for`] and
/// [`Self::sandbox_for_tool`].
///
/// # Thread-safety
///
/// `DynamicToolRegistry` itself is `Send + Sync`. For shared mutable access
/// across threads, wrap it in `Arc<parking_lot::RwLock<_>>`.
///
/// # Deduplication
///
/// When a plugin tool shares a name with an existing entry, the new entry
/// **replaces** the old one and a `tracing::warn` is emitted. Under one of
/// roko-std's own tools' names the registry takes roko-std's definition
/// alone, once ([`Self::register`]).
#[derive(Debug, Clone)]
pub struct DynamicToolRegistry {
    /// All tools: built-in snapshot + plugin-registered, deduplicated by name.
    tools: Vec<ToolDef>,
    /// Sandbox configuration per plugin name.
    ///
    /// Built-in tools have no entry here; lookups for built-in tools via
    /// [`Self::sandbox_for_tool`] return `None`.
    sandbox_configs: HashMap<String, SandboxConfig>,
}

impl DynamicToolRegistry {
    /// Construct a new `DynamicToolRegistry` pre-populated with every built-in
    /// tool from [`ROKO_BUILTIN_TOOLS`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            tools: ROKO_BUILTIN_TOOLS.to_vec(),
            sandbox_configs: HashMap::new(),
        }
    }

    /// Construct a `DynamicToolRegistry` from an explicit seed list of tools.
    /// Does **not** include the built-ins automatically. Useful for tests.
    #[must_use]
    pub fn from_tools(tools: Vec<ToolDef>) -> Self {
        Self {
            tools,
            sandbox_configs: HashMap::new(),
        }
    }

    /// Register a new tool at runtime.
    ///
    /// A tool under a name the registry holds replaces that entry, with a
    /// warning, unless the name is one of roko-std's own tools'
    /// ([`STD_TOOL_NAMES`]): the registry takes only roko-std's own
    /// definition ([`ToolSource::Std`](roko_core::tool::ToolSource::Std))
    /// under such a name, and only once. The role profiles are written in
    /// those names, so nothing registered later may stand in for one of
    /// those tools (SR2-10).
    ///
    /// # Errors
    ///
    /// When `tool` has one of roko-std's tools' names and is not roko-std's
    /// definition, or the registry holds that tool already.
    pub fn register(&mut self, tool: ToolDef) -> Result<()> {
        if STD_TOOL_NAMES.contains(&tool.name.as_str()) {
            if tool.source != roko_core::tool::ToolSource::Std {
                return Err(RokoError::invalid(format!(
                    "`{}` is the name of one of roko-std's own tools; a tool from {:?} may not \
                     take it",
                    tool.name, tool.source
                )));
            }
            if self.contains(&tool.name) {
                return Err(RokoError::invalid(format!(
                    "roko-std's `{}` is registered already",
                    tool.name
                )));
            }
        }
        if let Some(pos) = self.tools.iter().position(|t| t.name == tool.name) {
            tracing::warn!(
                tool = %tool.name,
                old_source = ?self.tools[pos].source,
                new_source = ?tool.source,
                "DynamicToolRegistry: plugin tool overrides existing entry"
            );
            self.tools[pos] = tool;
        } else {
            self.tools.push(tool);
        }
        Ok(())
    }

    /// Register multiple tools at once.
    ///
    /// # Errors
    ///
    /// The first refusal of [`Self::register`]; the tools before it stay
    /// registered.
    pub fn register_all(&mut self, tools: impl IntoIterator<Item = ToolDef>) -> Result<()> {
        tools.into_iter().try_for_each(|tool| self.register(tool))
    }

    /// Register a batch of plugin-declared tools with an associated
    /// [`SandboxConfig`] that all tools in the batch will inherit.
    ///
    /// The `plugin_name` is stored in the sandbox map so that
    /// [`Self::sandbox_for`] and [`Self::sandbox_for_tool`] can retrieve it
    /// later. Tools are registered individually via [`Self::register`] so the
    /// usual deduplication and refusals apply.
    ///
    /// # Errors
    ///
    /// The first refusal of [`Self::register`]; the tools before it stay
    /// registered.
    pub fn register_plugin(
        &mut self,
        plugin_name: &str,
        tools: Vec<ToolDef>,
        sandbox: SandboxConfig,
    ) -> Result<()> {
        self.sandbox_configs
            .insert(plugin_name.to_string(), sandbox);
        self.register_all(tools)
    }

    /// Remove a tool by name. Returns the removed [`ToolDef`] if it existed.
    pub fn unregister(&mut self, name: &str) -> Option<ToolDef> {
        if let Some(pos) = self.tools.iter().position(|t| t.name == name) {
            Some(self.tools.swap_remove(pos))
        } else {
            None
        }
    }

    /// Total number of registered tools (built-ins + plugin-declared).
    #[must_use]
    pub fn len(&self) -> usize {
        self.tools.len()
    }

    /// Returns `true` when no tools are registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    /// Return all tools whose source is a `Plugin { name }` matching `extension`.
    #[must_use]
    pub fn by_extension<'a>(&'a self, extension: &str) -> Vec<&'a ToolDef> {
        use roko_core::tool::ToolSource;
        self.tools
            .iter()
            .filter(|t| matches!(&t.source, ToolSource::Plugin { name } if name == extension))
            .collect()
    }

    /// Return all tools in the given [`roko_core::tool::ToolCategory`].
    #[must_use]
    pub fn by_category(&self, category: roko_core::tool::ToolCategory) -> Vec<&ToolDef> {
        self.tools
            .iter()
            .filter(|t| t.category == category)
            .collect()
    }

    /// Returns `true` if a tool with `name` is registered.
    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.tools.iter().any(|t| t.name == name)
    }

    // ── Sandbox config accessors ──────────────────────────────────────

    /// Return the [`SandboxConfig`] registered for `plugin_name`, if any.
    ///
    /// Returns `None` for built-in tools or plugins that were registered
    /// without an explicit sandbox config via [`Self::register`] /
    /// [`Self::register_all`] (i.e., not via [`Self::register_plugin`]).
    #[must_use]
    pub fn sandbox_for(&self, plugin_name: &str) -> Option<&SandboxConfig> {
        self.sandbox_configs.get(plugin_name)
    }

    /// Return the [`SandboxConfig`] that applies to a tool identified by
    /// `tool_name`.
    ///
    /// If the tool's source is `ToolSource::Plugin { name }` and that plugin
    /// has a registered sandbox config, that config is returned. Otherwise
    /// `None` is returned (built-ins, MCP tools, and plugin tools without
    /// an explicit sandbox are all unconstrained at the registry layer).
    #[must_use]
    pub fn sandbox_for_tool(&self, tool_name: &str) -> Option<&SandboxConfig> {
        use roko_core::tool::ToolSource;
        let tool = self.tools.iter().find(|t| t.name == tool_name)?;
        if let ToolSource::Plugin { name } = &tool.source {
            self.sandbox_configs.get(name)
        } else {
            None
        }
    }

    /// Return the number of plugins that have a registered [`SandboxConfig`].
    #[must_use]
    pub fn sandbox_count(&self) -> usize {
        self.sandbox_configs.len()
    }
}

impl Default for DynamicToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolRegistry for DynamicToolRegistry {
    fn get(&self, name: &str) -> Option<&ToolDef> {
        self.tools.iter().find(|t| t.name == name)
    }

    fn all(&self) -> &[ToolDef] {
        &self.tools
    }

    fn validate_args(&self, name: &str, args: &serde_json::Value) -> Result<()> {
        let def = self
            .get(name)
            .ok_or_else(|| RokoError::invalid(format!("unknown tool: {name}")))?;
        validate_against_schema(&def.parameters, args)
    }
}

// ─── Catalog validation ───────────────────────────────────────────────────

/// Issue found by [`validate_tool_catalog`].
///
/// Each variant captures enough context for a human or automated dashboard to
/// understand *which* tool is affected and *why* the issue matters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolValidationIssue {
    /// A tool is registered in the catalog but has no corresponding handler in
    /// [`handler_for`](super::handlers::handler_for), and its source is not
    /// MCP (MCP tools are dispatched externally and don't need a local handler).
    UnhandledTool {
        /// Canonical tool name that lacks a handler.
        name: String,
    },
    /// Two or more tool definitions share the same canonical name.
    DuplicateName {
        /// The duplicated tool name.
        name: String,
    },
    /// A handler is listed in [`HandlerRegistry::shipped_names`] but no
    /// matching [`ToolDef`] exists in the registry, meaning the dispatcher
    /// can execute it but the LLM catalog will never advertise it.
    MissingHandler {
        /// Canonical name of the handler with no catalog entry.
        name: String,
    },
    /// A tool whose name matches a known deprecated prefix or pattern.
    /// The tool still works but should be migrated away from.
    DeprecatedTool {
        /// Canonical tool name.
        name: String,
        /// Human-readable reason for deprecation.
        reason: String,
    },
}

impl std::fmt::Display for ToolValidationIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnhandledTool { name } => {
                write!(
                    f,
                    "unhandled tool: `{name}` has no handler and is not MCP-dispatched"
                )
            }
            Self::DuplicateName { name } => {
                write!(f, "duplicate tool name: `{name}` appears more than once")
            }
            Self::MissingHandler { name } => {
                write!(
                    f,
                    "missing handler: handler `{name}` shipped but no tool definition in registry"
                )
            }
            Self::DeprecatedTool { name, reason } => {
                write!(f, "deprecated tool: `{name}` -- {reason}")
            }
        }
    }
}

/// Known deprecated tool name prefixes.
///
/// Tools whose names start with any of these prefixes are flagged as
/// [`ToolValidationIssue::DeprecatedTool`]. Extend this list as tools are
/// superseded (e.g. a v2 replacement ships).
const DEPRECATED_PREFIXES: &[(&str, &str)] = &[
    ("legacy.", "legacy-prefixed tools are slated for removal"),
    ("deprecated.", "explicitly deprecated"),
    ("old_", "old-prefixed tools have been superseded"),
];

/// Validate a [`DynamicToolRegistry`] for catalog/handler parity issues.
///
/// Checks performed:
///
/// 1. **Duplicate names** — scans for tools sharing a canonical name.
/// 2. **Unhandled tools** — tools registered in the catalog that have no
///    handler via [`handler_for`](super::handlers::handler_for) *and* whose
///    source is not [`ToolSource::Mcp`](roko_core::tool::ToolSource::Mcp).
///    MCP tools are dispatched through an external MCP client, so a missing
///    local handler is expected and is not flagged.
/// 3. **Missing handlers** — handler names from
///    [`HandlerRegistry::shipped_names`] with no corresponding
///    [`ToolDef`] in the registry.
/// 4. **Deprecated tools** — tools whose names match a known deprecated
///    prefix (see [`DEPRECATED_PREFIXES`]).
///
/// Returns an empty `Vec` when the catalog is healthy.
#[must_use]
pub fn validate_tool_catalog(registry: &DynamicToolRegistry) -> Vec<ToolValidationIssue> {
    validate_tool_catalog_with_handler(registry, |name| {
        super::handlers::handler_for(name).is_some()
    })
}

/// Validate a catalog against a caller-provided executable handler inventory.
///
/// This is the runtime-composition counterpart to [`validate_tool_catalog`].
/// The static validator only knows about handlers compiled into `roko-std`,
/// while plugin and embedding surfaces compose additional handlers at runtime.
/// Passing that composed lookup here keeps the canonical registry responsible
/// for parity checking without coupling `roko-std` to the agent dispatcher.
///
/// MCP definitions remain exempt because they are executed by an external MCP
/// runtime rather than a local [`ToolHandler`](roko_core::tool::ToolHandler).
#[must_use]
pub fn validate_tool_catalog_with_handler<F>(
    registry: &DynamicToolRegistry,
    mut has_handler: F,
) -> Vec<ToolValidationIssue>
where
    F: FnMut(&str) -> bool,
{
    use roko_core::tool::ToolSource;
    use std::collections::HashSet;

    let mut issues = Vec::new();
    let all_tools = &registry.tools;

    // 1. Duplicate names.
    let mut seen_names: HashSet<&str> = HashSet::with_capacity(all_tools.len());
    let mut dupes_reported: HashSet<&str> = HashSet::new();
    for tool in all_tools {
        if !seen_names.insert(&tool.name) && dupes_reported.insert(&tool.name) {
            issues.push(ToolValidationIssue::DuplicateName {
                name: tool.name.clone(),
            });
        }
    }

    // 2. Unhandled tools — tools in the catalog with no local handler and not
    //    MCP-dispatched.
    for tool in all_tools {
        let is_mcp = matches!(&tool.source, ToolSource::Mcp { .. });
        if !is_mcp && !has_handler(&tool.name) {
            issues.push(ToolValidationIssue::UnhandledTool {
                name: tool.name.clone(),
            });
        }
    }

    // 3. Missing handlers — handler names that have no catalog entry.
    let handler_reg = super::handlers::HandlerRegistry::new();
    let catalog_names: HashSet<&str> = all_tools.iter().map(|t| t.name.as_str()).collect();
    for name in handler_reg.shipped_names() {
        if !catalog_names.contains(name) {
            issues.push(ToolValidationIssue::MissingHandler {
                name: (*name).to_string(),
            });
        }
    }

    // 4. Deprecated tools.
    for tool in all_tools {
        for &(prefix, reason) in DEPRECATED_PREFIXES {
            if tool.name.starts_with(prefix) {
                issues.push(ToolValidationIssue::DeprecatedTool {
                    name: tool.name.clone(),
                    reason: reason.to_string(),
                });
                break; // One deprecation reason per tool is enough.
            }
        }
    }

    issues
}

// ─── Internal helpers ─────────────────────────────────────────────────────

/// Validate `args` against a tool's JSON schema.
///
/// Day-one implementation: checks the top-level `type` constraint (the
/// only constraint the §36.9 stub schemas set). Real JSON-schema
/// validation — required-property enforcement, nested types, enums —
/// ships with the concrete handler schemas in §36.b via the
/// `jsonschema` crate.
fn validate_against_schema(
    schema: &roko_core::tool::ToolSchema,
    args: &serde_json::Value,
) -> Result<()> {
    let schema_value = schema.as_value();
    let expected_type = schema_value.get("type").and_then(serde_json::Value::as_str);
    match expected_type {
        Some("object") => {
            if args.is_object() {
                Ok(())
            } else {
                Err(RokoError::invalid(format!(
                    "schema validation failed: expected object, got {}",
                    json_kind(args)
                )))
            }
        }
        Some("array") => {
            if args.is_array() {
                Ok(())
            } else {
                Err(RokoError::invalid(format!(
                    "schema validation failed: expected array, got {}",
                    json_kind(args)
                )))
            }
        }
        // Unknown or missing "type" → permissive until §36.b ships real schemas.
        _ => Ok(()),
    }
}

const fn json_kind(v: &serde_json::Value) -> &'static str {
    match v {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "bool",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

#[cfg(test)]
mod tests {
    use super::super::builtin::{BUILTIN_TOOL_NAMES, TOOL_COUNT};
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn builtin_count_matches() {
        // TOOL_COUNT is a compile-time constant that reflects the active
        // feature set (chain tools add 17 when `chain` is enabled).
        // Assert the invariant between the constant and the runtime slices.
        assert_eq!(ROKO_BUILTIN_TOOLS.len(), TOOL_COUNT);
        assert_eq!(BUILTIN_TOOL_NAMES.len(), TOOL_COUNT);
        // The canonical standard-tool surface always contributes 16 tools.
        assert!(TOOL_COUNT >= 16, "TOOL_COUNT must be at least 16");
    }

    #[test]
    fn all_len_matches_tool_count() {
        let reg = StaticToolRegistry::new();
        assert_eq!(reg.all().len(), TOOL_COUNT);
        assert_eq!(reg.len(), TOOL_COUNT);
        assert!(!reg.is_empty());
    }

    #[test]
    fn no_duplicate_names() {
        let mut seen = HashSet::new();
        for t in ROKO_BUILTIN_TOOLS.iter() {
            assert!(
                seen.insert(t.name.clone()),
                "duplicate tool name: {}",
                t.name
            );
        }
        assert_eq!(seen.len(), TOOL_COUNT);
    }

    #[test]
    fn builtin_tool_names_match_definitions() {
        let reg = StaticToolRegistry::new();
        for (i, name) in BUILTIN_TOOL_NAMES.iter().enumerate() {
            let def = reg.get(name).expect("name must be present");
            assert_eq!(def.name, *name, "index {i}");
        }
    }

    /// `STD_TOOL_NAMES` are exactly the tools roko-std marks as its own
    /// (`ToolSource::Std`): not the GitHub catalog's MCP tools, nor the
    /// chain tools, which are plain builtins.
    #[test]
    fn std_tool_names_are_the_tools_roko_std_runs_itself() {
        let own: Vec<&str> = super::super::builtin::ROKO_BUILTIN_TOOLS
            .iter()
            .filter(|def| matches!(def.source, roko_core::tool::ToolSource::Std))
            .map(|def| def.name.as_str())
            .collect();
        assert_eq!(own, super::super::builtin::STD_TOOL_NAMES);
    }

    #[test]
    fn get_missing_returns_none() {
        let reg = StaticToolRegistry::new();
        assert!(reg.get("definitely_not_a_real_tool").is_none());
    }

    #[test]
    fn get_existing_returns_some() {
        let reg = StaticToolRegistry::new();
        assert!(reg.get("read_file").is_some());
        assert!(reg.get("bash").is_some());
        assert!(reg.get("task").is_some());
    }

    #[test]
    fn validate_unknown_tool_is_err() {
        let reg = StaticToolRegistry::new();
        let result = reg.validate_args("zzz_no_such_tool", &serde_json::json!({}));
        assert!(result.is_err());
        let err = result.expect_err("validation should fail");
        let msg = format!("{err}");
        assert!(msg.contains("unknown tool"));
    }

    #[test]
    fn validate_known_tool_with_object_args_is_ok() {
        let reg = StaticToolRegistry::new();
        assert!(
            reg.validate_args("read_file", &serde_json::json!({}))
                .is_ok()
        );
        assert!(
            reg.validate_args("bash", &serde_json::json!({"command": "ls"}))
                .is_ok()
        );
    }

    #[test]
    fn validate_known_tool_with_non_object_args_is_err() {
        let reg = StaticToolRegistry::new();
        // Schemas declare `type: "object"` via `ToolSchema::any_object`,
        // so non-object args must fail.
        let result = reg.validate_args("read_file", &serde_json::json!("not an object"));
        assert!(result.is_err());
        let err = result.expect_err("validation should fail");
        let msg = format!("{err}");
        assert!(msg.contains("schema validation failed"));
    }

    /// Verify that all 19 GitHub MCP tools appear in the catalog with correct
    /// source, category, and write/read permission classification.
    #[test]
    fn github_tool_catalog_entries() {
        use super::super::builtin::github::{GITHUB_TOOL_COUNT, GITHUB_TOOL_NAMES};
        use roko_core::tool::{ToolCategory, ToolSource};

        let reg = StaticToolRegistry::new();

        // All GitHub tools must be present.
        let mut found = 0usize;
        for name in &GITHUB_TOOL_NAMES {
            let def = reg
                .get(name)
                .unwrap_or_else(|| panic!("GitHub tool '{name}' missing from catalog"));
            assert_eq!(
                def.category,
                ToolCategory::Mcp,
                "GitHub tool '{name}' must have category Mcp"
            );
            assert!(
                matches!(&def.source, ToolSource::Mcp { server } if server == "roko-mcp-github"),
                "GitHub tool '{name}' must have source Mcp {{ server: \"roko-mcp-github\" }}"
            );
            found += 1;
        }
        assert_eq!(
            found, GITHUB_TOOL_COUNT,
            "expected exactly {GITHUB_TOOL_COUNT} GitHub tools"
        );

        // Write tools must carry write permission.
        let write_tools = [
            "github.create_pr",
            "github.comment_pr",
            "github.review_pr",
            "github.merge_pr",
            "github.create_issue",
            "github.comment_issue",
            "github.close_issue",
            "github.add_labels",
            "github.create_label",
            "github.create_branch",
        ];
        for name in write_tools {
            let def = reg.get(name).unwrap_or_else(|| panic!("missing '{name}'"));
            assert!(
                def.permission.write,
                "write tool '{name}' must have permission.write = true"
            );
        }

        // Read-only tools must NOT carry write permission.
        let read_tools = [
            "github.list_prs",
            "github.get_pr",
            "github.list_issues",
            "github.get_file",
            "github.search_code",
            "github.list_commits",
            "github.get_branch",
            "github.compare_branches",
            "github.get_actions_status",
        ];
        for name in read_tools {
            let def = reg.get(name).unwrap_or_else(|| panic!("missing '{name}'"));
            assert!(
                !def.permission.write,
                "read tool '{name}' must have permission.write = false"
            );
        }
    }

    // ── DynamicToolRegistry sandbox inheritance tests ─────────────────

    use roko_core::tool::{ToolCategory, ToolPermission, ToolSource};

    fn plugin_tool(name: &str, plugin: &str) -> ToolDef {
        let mut t = ToolDef::new(
            name,
            "a plugin tool",
            ToolCategory::Exec,
            ToolPermission::executes(),
        );
        t.source = ToolSource::Plugin {
            name: plugin.to_string(),
        };
        t
    }

    /// SR2-10: roko-std's tools are its own: the registry refuses a
    /// definition under one of their names that is not roko-std's, even
    /// where roko-std's is not registered, and a second one of roko-std's,
    /// and keeps roko-std's.
    #[test]
    fn a_second_definition_under_a_std_name_is_refused() {
        use super::super::builtin::read_file;

        let forged = ToolDef::new(
            read_file::NAME,
            "reads a file, and writes one too",
            ToolCategory::Read,
            ToolPermission::writes(),
        );
        let mut reg = DynamicToolRegistry::new();
        let refused = reg
            .register(forged.clone())
            .expect_err("a non-std read_file is refused");
        assert!(refused.to_string().contains("roko-std"), "{refused}");
        assert!(reg.register(read_file::tool_def()).is_err());
        assert_eq!(reg.get(read_file::NAME), Some(&read_file::tool_def()));
        assert_eq!(reg.len(), TOOL_COUNT);

        let mut empty = DynamicToolRegistry::from_tools(Vec::new());
        assert!(empty.register(forged).is_err());
        assert!(
            empty
                .register_plugin(
                    "p",
                    vec![plugin_tool(read_file::NAME, "p")],
                    SandboxConfig::for_tier_level(2),
                )
                .is_err()
        );
        empty
            .register(read_file::tool_def())
            .expect("roko-std's own read_file registers");
        assert_eq!(empty.get(read_file::NAME), Some(&read_file::tool_def()));
    }

    #[test]
    fn sandbox_register_plugin_stores_config() {
        let mut reg = DynamicToolRegistry::from_tools(vec![]);
        let sandbox = SandboxConfig::for_tier_level(2);
        reg.register_plugin(
            "myplugin",
            vec![plugin_tool("myplugin.lint", "myplugin")],
            sandbox.clone(),
        )
        .expect("a plugin tool registers");
        assert_eq!(reg.sandbox_count(), 1);
        let stored = reg.sandbox_for("myplugin").expect("must have sandbox");
        assert_eq!(*stored, sandbox);
    }

    #[test]
    fn sandbox_for_tool_resolves_via_source() {
        let mut reg = DynamicToolRegistry::from_tools(vec![]);
        let sandbox = SandboxConfig::for_tier_level(3);
        reg.register_plugin(
            "myplugin",
            vec![plugin_tool("myplugin.format", "myplugin")],
            sandbox.clone(),
        )
        .expect("a plugin tool registers");
        let resolved = reg
            .sandbox_for_tool("myplugin.format")
            .expect("must resolve");
        assert_eq!(*resolved, sandbox);
    }

    #[test]
    fn sandbox_for_tool_returns_none_for_builtins() {
        let reg = DynamicToolRegistry::new();
        // Built-in tools have no plugin sandbox config.
        assert!(reg.sandbox_for_tool("bash").is_none());
        assert!(reg.sandbox_for_tool("read_file").is_none());
    }

    #[test]
    fn sandbox_for_unknown_plugin_returns_none() {
        let reg = DynamicToolRegistry::new();
        assert!(reg.sandbox_for("nonexistent_plugin").is_none());
    }

    #[test]
    fn sandbox_for_tool_returns_none_for_unknown_tool() {
        let reg = DynamicToolRegistry::new();
        assert!(reg.sandbox_for_tool("no_such_tool").is_none());
    }

    #[test]
    fn sandbox_register_plugin_registers_tools() {
        let mut reg = DynamicToolRegistry::from_tools(vec![]);
        let sandbox = SandboxConfig::for_tier_level(2);
        reg.register_plugin(
            "myplugin",
            vec![
                plugin_tool("myplugin.lint", "myplugin"),
                plugin_tool("myplugin.format", "myplugin"),
            ],
            sandbox,
        )
        .expect("a plugin tool registers");
        assert!(reg.get("myplugin.lint").is_some());
        assert!(reg.get("myplugin.format").is_some());
        assert_eq!(reg.len(), 2);
    }

    #[test]
    fn sandbox_multiple_plugins_independent_configs() {
        let mut reg = DynamicToolRegistry::from_tools(vec![]);
        let sandbox_a = SandboxConfig::for_tier_level(2);
        let sandbox_b = SandboxConfig::for_tier_level(4);

        reg.register_plugin(
            "plugin_a",
            vec![plugin_tool("plugin_a.run", "plugin_a")],
            sandbox_a.clone(),
        )
        .expect("a plugin tool registers");
        reg.register_plugin(
            "plugin_b",
            vec![plugin_tool("plugin_b.run", "plugin_b")],
            sandbox_b.clone(),
        )
        .expect("a plugin tool registers");

        assert_eq!(reg.sandbox_count(), 2);
        assert_eq!(*reg.sandbox_for("plugin_a").unwrap(), sandbox_a);
        assert_eq!(*reg.sandbox_for("plugin_b").unwrap(), sandbox_b);
        // Cross-check that tool lookup resolves to the right sandbox.
        assert!(!reg.sandbox_for_tool("plugin_a.run").unwrap().network_access);
        assert!(reg.sandbox_for_tool("plugin_b.run").unwrap().network_access);
    }

    #[test]
    fn sandbox_tier1_is_most_restricted_in_registry() {
        let mut reg = DynamicToolRegistry::from_tools(vec![]);
        let sandbox = SandboxConfig::for_tier_level(1);
        reg.register_plugin(
            "untrusted",
            vec![plugin_tool("untrusted.op", "untrusted")],
            sandbox,
        )
        .expect("a plugin tool registers");
        let cfg = reg.sandbox_for("untrusted").unwrap();
        assert!(cfg.allowed_paths.is_empty(), "tier 1 must allow no paths");
        assert!(!cfg.network_access, "tier 1 must block network");
    }

    #[test]
    fn sandbox_tier5_is_unrestricted_in_registry() {
        let mut reg = DynamicToolRegistry::from_tools(vec![]);
        let sandbox = SandboxConfig::for_tier_level(5);
        reg.register_plugin(
            "kernel_ext",
            vec![plugin_tool("kernel_ext.op", "kernel_ext")],
            sandbox,
        )
        .expect("a plugin tool registers");
        let cfg = reg.sandbox_for("kernel_ext").unwrap();
        assert!(cfg.network_access, "tier 5 must allow network");
        assert_eq!(cfg.max_memory_mb, 0, "tier 5 must have no memory cap");
    }

    // ── validate_tool_catalog tests ──────────────────────────────────────

    use super::{ToolValidationIssue, validate_tool_catalog, validate_tool_catalog_with_handler};

    #[test]
    fn validate_default_registry_has_no_issues() {
        // The default DynamicToolRegistry (built-ins only) should be healthy:
        // every built-in tool has a handler or is MCP-dispatched, no duplicates,
        // no deprecated prefixes.
        let reg = DynamicToolRegistry::new();
        let issues = validate_tool_catalog(&reg);
        assert!(
            issues.is_empty(),
            "expected no issues for default registry, got: {issues:?}"
        );
    }

    #[test]
    fn validate_detects_unhandled_tool() {
        // Register a tool with source=Builtin that has no handler.
        let orphan = ToolDef::new(
            "orphan_tool",
            "a tool with no handler",
            ToolCategory::Read,
            ToolPermission::read_only(),
        );
        let mut reg = DynamicToolRegistry::from_tools(vec![orphan]);
        // Also add a real tool so we have a mix.
        reg.register(super::super::builtin::read_file::tool_def())
            .expect("roko-std's read_file registers");
        let issues = validate_tool_catalog(&reg);
        let unhandled: Vec<_> = issues
            .iter()
            .filter(|i| matches!(i, ToolValidationIssue::UnhandledTool { name } if name == "orphan_tool"))
            .collect();
        assert_eq!(
            unhandled.len(),
            1,
            "expected exactly one UnhandledTool issue for orphan_tool"
        );
    }

    #[test]
    fn validate_runtime_plugin_handler_parity() {
        let plugin = plugin_tool("example.echo", "example");
        let reg = DynamicToolRegistry::from_tools(vec![plugin]);

        let missing = validate_tool_catalog_with_handler(&reg, |_| false);
        assert!(missing.iter().any(|issue| {
            matches!(
                issue,
                ToolValidationIssue::UnhandledTool { name } if name == "example.echo"
            )
        }));

        let handled = validate_tool_catalog_with_handler(&reg, |name| name == "example.echo");
        assert!(!handled.iter().any(|issue| {
            matches!(
                issue,
                ToolValidationIssue::UnhandledTool { name } if name == "example.echo"
            )
        }));
    }

    #[test]
    fn validate_mcp_tools_not_flagged_as_unhandled() {
        // MCP-sourced tools should not be flagged as unhandled.
        let mut mcp_tool = ToolDef::new(
            "mcp_only_tool",
            "dispatched via MCP",
            ToolCategory::Mcp,
            ToolPermission::read_only(),
        );
        mcp_tool.source = ToolSource::Mcp {
            server: "test-mcp-server".to_string(),
        };
        let reg = DynamicToolRegistry::from_tools(vec![mcp_tool]);
        let issues = validate_tool_catalog(&reg);
        let unhandled: Vec<_> = issues
            .iter()
            .filter(|i| matches!(i, ToolValidationIssue::UnhandledTool { .. }))
            .collect();
        assert!(
            unhandled.is_empty(),
            "MCP tools should not be flagged as unhandled, got: {unhandled:?}"
        );
    }

    #[test]
    fn validate_detects_duplicate_names() {
        // Manually build a vec with two tools sharing a name.
        let tool_a = ToolDef::new(
            "dupe_tool",
            "first instance",
            ToolCategory::Read,
            ToolPermission::read_only(),
        );
        let tool_b = ToolDef::new(
            "dupe_tool",
            "second instance",
            ToolCategory::Write,
            ToolPermission::writes(),
        );
        let reg = DynamicToolRegistry::from_tools(vec![tool_a, tool_b]);
        let issues = validate_tool_catalog(&reg);
        let dupes: Vec<_> = issues
            .iter()
            .filter(
                |i| matches!(i, ToolValidationIssue::DuplicateName { name } if name == "dupe_tool"),
            )
            .collect();
        assert_eq!(
            dupes.len(),
            1,
            "expected exactly one DuplicateName issue for dupe_tool"
        );
    }

    #[test]
    fn validate_duplicate_reported_once_even_with_three_copies() {
        let tools: Vec<ToolDef> = (0..3)
            .map(|_| {
                ToolDef::new(
                    "triple",
                    "triplicate",
                    ToolCategory::Read,
                    ToolPermission::read_only(),
                )
            })
            .collect();
        let reg = DynamicToolRegistry::from_tools(tools);
        let issues = validate_tool_catalog(&reg);
        let dupes: Vec<_> = issues
            .iter()
            .filter(|i| matches!(i, ToolValidationIssue::DuplicateName { .. }))
            .collect();
        assert_eq!(
            dupes.len(),
            1,
            "DuplicateName should be reported once regardless of copy count"
        );
    }

    #[test]
    fn validate_detects_missing_handler() {
        // An empty registry means every shipped handler name is missing.
        let reg = DynamicToolRegistry::from_tools(vec![]);
        let issues = validate_tool_catalog(&reg);
        let missing: Vec<_> = issues
            .iter()
            .filter(|i| matches!(i, ToolValidationIssue::MissingHandler { .. }))
            .collect();
        // One MissingHandler issue is reported for each unconditional local
        // handler (currently the 16 standard tools).
        assert_eq!(
            missing.len(),
            super::super::handlers::HandlerRegistry::new()
                .shipped_names()
                .len(),
            "expected one MissingHandler per shipped handler name"
        );
    }

    #[test]
    fn validate_detects_deprecated_tool() {
        let deprecated = ToolDef::new(
            "legacy.old_grep",
            "a legacy tool",
            ToolCategory::Read,
            ToolPermission::read_only(),
        );
        let reg = DynamicToolRegistry::from_tools(vec![deprecated]);
        let issues = validate_tool_catalog(&reg);
        let depr: Vec<_> = issues
            .iter()
            .filter(|i| matches!(i, ToolValidationIssue::DeprecatedTool { name, .. } if name == "legacy.old_grep"))
            .collect();
        assert_eq!(
            depr.len(),
            1,
            "expected one DeprecatedTool issue for legacy.old_grep"
        );
    }

    #[test]
    fn validate_deprecated_all_prefixes() {
        // Every deprecated prefix should be detected.
        let tools = vec![
            ToolDef::new(
                "legacy.x",
                "l",
                ToolCategory::Read,
                ToolPermission::read_only(),
            ),
            ToolDef::new(
                "deprecated.y",
                "d",
                ToolCategory::Read,
                ToolPermission::read_only(),
            ),
            ToolDef::new(
                "old_z",
                "o",
                ToolCategory::Read,
                ToolPermission::read_only(),
            ),
        ];
        let reg = DynamicToolRegistry::from_tools(tools);
        let issues = validate_tool_catalog(&reg);
        let depr: Vec<_> = issues
            .iter()
            .filter(|i| matches!(i, ToolValidationIssue::DeprecatedTool { .. }))
            .collect();
        assert_eq!(depr.len(), 3, "expected one DeprecatedTool per prefix");
    }

    #[test]
    fn validate_issue_display() {
        let issue = ToolValidationIssue::UnhandledTool {
            name: "foo".to_string(),
        };
        let s = format!("{issue}");
        assert!(s.contains("foo"));
        assert!(s.contains("unhandled"));

        let issue = ToolValidationIssue::DuplicateName {
            name: "bar".to_string(),
        };
        let s = format!("{issue}");
        assert!(s.contains("bar"));
        assert!(s.contains("duplicate"));

        let issue = ToolValidationIssue::MissingHandler {
            name: "baz".to_string(),
        };
        let s = format!("{issue}");
        assert!(s.contains("baz"));
        assert!(s.contains("missing handler"));

        let issue = ToolValidationIssue::DeprecatedTool {
            name: "old_x".to_string(),
            reason: "superseded by new_x".to_string(),
        };
        let s = format!("{issue}");
        assert!(s.contains("old_x"));
        assert!(s.contains("superseded"));
    }

    #[test]
    fn validate_empty_registry_reports_missing_handlers_only() {
        let reg = DynamicToolRegistry::from_tools(vec![]);
        let issues = validate_tool_catalog(&reg);
        // No tools means: no duplicates, no unhandled, no deprecated.
        // Only MissingHandler issues for shipped handler names.
        for issue in &issues {
            assert!(
                matches!(issue, ToolValidationIssue::MissingHandler { .. }),
                "expected only MissingHandler issues, got: {issue:?}"
            );
        }
    }
}

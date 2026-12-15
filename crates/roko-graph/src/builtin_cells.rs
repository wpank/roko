//! The built-in cell kinds.
//!
//! [`default_registry`] builds the catalogue of cell types an authored graph
//! can name: what `roko graph run`, `roko graph validate` and `roko graph
//! show` accept, and what the graphs triggers start may use.
//!
//! The Graph engine (`engine.rs`) runs whatever a [`CellRegistry`] builds; this
//! module only says which kinds the default registry offers and how each is
//! built. Hosts add their own on top: roko-cli's `graph_registry` runs the
//! shell cells and cargo gates in its workspace and adds `agent.task` and
//! `plan.run`, and the plan runner registers the task executor with its
//! dispatcher. Kinds that do not do their job (`noop`, and the cognitive loop's
//! `act`, `verify`, `persist` and their aliases) are marked as stubs, which a
//! production start refuses.

use std::time::Duration;

use roko_core::{Kind, ProtocolId, TypeSchema};

use crate::cell::{Cell, CellContext};
use crate::registry::{CellDescriptor, CellRegistry};

/// Build the default cell registry: the built-in cell kinds an authored graph
/// can name, one family at a time.
///
/// - `security.verify.*` -- independently hosted corrigibility Verify Cells
/// - `security.immune.*` -- ordered runtime immune-pipeline Cells
/// - `shell.exec`, `verify.command`, `gate.compile`, `gate.test`,
///   `gate.clippy` -- shell commands (`register_shell_cells`)
/// - `noop` -- `NoopCell`, a test stub (`register_test_stubs`)
/// - the cognitive loop's cells and their legacy aliases
///   (`register_cognitive_cells`, `register_cognitive_aliases`)
/// - `task-executor` -- unconfigured until a host gives it a dispatcher
///   (`register_task_executor`)
#[must_use]
pub fn default_registry() -> CellRegistry {
    let mut registry = CellRegistry::new();
    crate::cells::register_corrigibility_cells(&mut registry);
    crate::cells::register_immune_cells(&mut registry);
    register_shell_cells(&mut registry);
    register_test_stubs(&mut registry);
    register_cognitive_cells(&mut registry);
    register_cognitive_aliases(&mut registry);
    register_task_executor(&mut registry);
    registry
}

/// Operator-authored shell commands (9126): `shell.exec` fails its node on a
/// non-zero exit, and `verify.command` outputs a pass or fail verdict. The
/// cargo gate kinds are `shell.exec` cells with a default command
/// (find-961425). Their commands run in the process's working directory;
/// roko-cli's `graph_registry` registers them again to run in its workspace.
fn register_shell_cells(registry: &mut CellRegistry) {
    registry.register("shell.exec", crate::cells::shell_exec::exec_cell);
    registry.register("verify.command", crate::cells::shell_exec::verify_cell);
    crate::cells::shell_exec::register_cargo_gates(registry, None);
}

/// `noop`, which passes its input through: a test stub, which production
/// starts refuse.
fn register_test_stubs(registry: &mut CellRegistry) {
    registry.register_with_descriptor("noop", CellDescriptor::test_stub("noop"), |_config| {
        Box::new(NoopCell::default())
    });
}

/// The cognitive loop's cells (E22-T01), each with an explicit
/// `CellDescriptor` for side-effect-free edge validation (backlog #271)
/// that carries its protocols and whether it is predictive (#268).
fn register_cognitive_cells(registry: &mut CellRegistry) {
    registry.register_with_descriptor(
        "sense",
        CellDescriptor::new(
            "sense",
            (0, 2, 0),
            None,
            Some(TypeSchema::OfKind(Kind::AgentMessage)),
        )
        .with_protocols(vec![ProtocolId::Observe])
        .with_display_name("SenseCell"),
        |_config| Box::new(crate::cells::cognitive::SenseCell::new()),
    );
    registry.register_with_descriptor(
        "assess",
        CellDescriptor::new(
            "assess",
            (0, 2, 0),
            Some(TypeSchema::OfKind(Kind::AgentMessage)),
            Some(TypeSchema::OfKind(Kind::AgentMessage)),
        )
        .with_protocols(vec![ProtocolId::Score])
        .with_predictive(true)
        .with_display_name("AssessCell"),
        |_config| Box::new(crate::cells::cognitive::AssessCell::new()),
    );

    registry.register_with_descriptor(
        "compose",
        CellDescriptor::new(
            "compose",
            (0, 2, 0),
            Some(TypeSchema::OfKind(Kind::AgentMessage)),
            Some(TypeSchema::OfKind(Kind::Prompt)),
        )
        .with_protocols(vec![ProtocolId::Compose])
        .with_display_name("CognitiveComposeCell"),
        |_config| Box::new(crate::cells::cognitive::CognitiveComposeCell::new()),
    );
    // ActCell passes its input through without dispatching to a provider
    // (gap-3d5cce), so `act` and its `claude-agent` alias are stubs: a
    // production start refuses graphs that use them (bug-91a34e).
    registry.register_with_descriptor(
        "act",
        CellDescriptor::new(
            "act",
            (0, 2, 0),
            Some(TypeSchema::OfKind(Kind::Prompt)),
            Some(TypeSchema::OfKind(Kind::Episode)),
        )
        .with_protocols(vec![ProtocolId::Connect])
        .with_display_name("ActCell")
        .with_stub(true),
        |_config| Box::new(crate::cells::cognitive::ActCell::new()),
    );
    // VerifyCell checks nothing and PersistCell writes nothing: both pass
    // their input through. A graph that used them would run green with no
    // check run and nothing stored, so `verify`, `persist` and their
    // `gate-pipeline` and `store-writer` aliases are stubs, which production
    // starts refuse. An authored graph runs a check with `verify.command`.
    registry.register_with_descriptor(
        "verify",
        CellDescriptor::new(
            "verify",
            (0, 2, 0),
            Some(TypeSchema::OfKind(Kind::Episode)),
            Some(TypeSchema::OfKind(Kind::GateVerdict)),
        )
        .with_protocols(vec![ProtocolId::Verify])
        .with_display_name("VerifyCell")
        .with_stub(true),
        |_config| Box::new(crate::cells::cognitive::VerifyCell::new()),
    );
    registry.register_with_descriptor(
        "persist",
        CellDescriptor::new(
            "persist",
            (0, 2, 0),
            Some(TypeSchema::OfKind(Kind::GateVerdict)),
            None,
        )
        .with_protocols(vec![ProtocolId::Store])
        .with_display_name("PersistCell")
        .with_stub(true),
        |_config| Box::new(crate::cells::cognitive::PersistCell::new()),
    );
    registry.register_with_descriptor(
        "react",
        CellDescriptor::new("react", (0, 2, 0), None, None)
            .with_protocols(vec![ProtocolId::React, ProtocolId::Trigger])
            .with_display_name("ReactCell"),
        |_config| Box::new(crate::cells::cognitive::ReactCell::new()),
    );
}

/// Legacy cognitive loop aliases: each builds the same cognitive Cell as
/// the kind it aliases, with the same descriptor, stub flag included.
#[allow(clippy::too_many_lines)]
fn register_cognitive_aliases(registry: &mut CellRegistry) {
    // "score" is an alias for "assess" in legacy graph definitions.
    registry.register_with_descriptor(
        "score",
        CellDescriptor::new(
            "score",
            (0, 2, 0),
            Some(TypeSchema::OfKind(Kind::AgentMessage)),
            Some(TypeSchema::OfKind(Kind::AgentMessage)),
        )
        .with_protocols(vec![ProtocolId::Score])
        .with_predictive(true)
        .with_display_name("AssessCell (score alias)"),
        |_config| Box::new(crate::cells::cognitive::AssessCell::new()),
    );
    registry.register_with_descriptor(
        "signal-reader",
        CellDescriptor::new(
            "signal-reader",
            (0, 2, 0),
            None,
            Some(TypeSchema::OfKind(Kind::AgentMessage)),
        )
        .with_protocols(vec![ProtocolId::Observe])
        .with_display_name("SenseCell (signal-reader alias)"),
        |_config| Box::new(crate::cells::cognitive::SenseCell::new()),
    );
    registry.register_with_descriptor(
        "relevance-scorer",
        CellDescriptor::new(
            "relevance-scorer",
            (0, 2, 0),
            Some(TypeSchema::OfKind(Kind::AgentMessage)),
            Some(TypeSchema::OfKind(Kind::AgentMessage)),
        )
        .with_protocols(vec![ProtocolId::Score])
        .with_predictive(true)
        .with_display_name("AssessCell (relevance-scorer alias)"),
        |_config| Box::new(crate::cells::cognitive::AssessCell::new()),
    );
    registry.register_with_descriptor(
        "system-prompt-builder",
        CellDescriptor::new(
            "system-prompt-builder",
            (0, 2, 0),
            Some(TypeSchema::OfKind(Kind::AgentMessage)),
            Some(TypeSchema::OfKind(Kind::Prompt)),
        )
        .with_protocols(vec![ProtocolId::Compose])
        .with_display_name("CognitiveComposeCell (system-prompt-builder alias)"),
        |_config| Box::new(crate::cells::cognitive::CognitiveComposeCell::new()),
    );
    registry.register_with_descriptor(
        "claude-agent",
        CellDescriptor::new(
            "claude-agent",
            (0, 2, 0),
            Some(TypeSchema::OfKind(Kind::Prompt)),
            Some(TypeSchema::OfKind(Kind::Episode)),
        )
        .with_protocols(vec![ProtocolId::Connect])
        .with_display_name("ActCell (claude-agent alias)")
        .with_stub(true),
        |_config| Box::new(crate::cells::cognitive::ActCell::new()),
    );
    registry.register_with_descriptor(
        "gate-pipeline",
        CellDescriptor::new(
            "gate-pipeline",
            (0, 2, 0),
            Some(TypeSchema::OfKind(Kind::Episode)),
            Some(TypeSchema::OfKind(Kind::GateVerdict)),
        )
        .with_protocols(vec![ProtocolId::Verify])
        .with_display_name("VerifyCell (gate-pipeline alias)")
        .with_stub(true),
        |_config| Box::new(crate::cells::cognitive::VerifyCell::new()),
    );
    registry.register_with_descriptor(
        "store-writer",
        CellDescriptor::new(
            "store-writer",
            (0, 2, 0),
            Some(TypeSchema::OfKind(Kind::GateVerdict)),
            None,
        )
        .with_protocols(vec![ProtocolId::Store])
        .with_display_name("PersistCell (store-writer alias)")
        .with_stub(true),
        |_config| Box::new(crate::cells::cognitive::PersistCell::new()),
    );
    registry.register_with_descriptor(
        "event-publisher",
        CellDescriptor::new("event-publisher", (0, 2, 0), None, None)
            .with_protocols(vec![ProtocolId::React, ProtocolId::Trigger])
            .with_display_name("ReactCell (event-publisher alias)"),
        |_config| Box::new(crate::cells::cognitive::ReactCell::new()),
    );
}

/// Task executor cell for plan-to-graph converted tasks (task 101).
fn register_task_executor(registry: &mut CellRegistry) {
    registry.register("task-executor", |config| {
        Box::new(crate::cells::task_executor::TaskExecutorCell::unconfigured(
            config,
        ))
    });
}

// ─── Built-in cell implementations ──────────────────────────────────────────

/// A no-op cell that passes its input through unchanged. Useful for testing
/// and as a placeholder in graph definitions.
pub(crate) struct NoopCell {
    id: &'static str,
    name: &'static str,
}

impl NoopCell {
    #[cfg(test)]
    pub(crate) const fn with_id_and_name(id: &'static str, name: &'static str) -> Self {
        Self { id, name }
    }
}

impl Default for NoopCell {
    fn default() -> Self {
        Self {
            id: "noop",
            name: "NoopCell",
        }
    }
}

#[async_trait::async_trait]
impl Cell for NoopCell {
    fn cell_id(&self) -> &str {
        self.id
    }
    fn cell_name(&self) -> &str {
        self.name
    }
    fn cell_version(&self) -> crate::cell::CellVersion {
        (0, 1, 0)
    }
    fn is_stub(&self) -> bool {
        true
    }
    fn protocols(&self) -> Vec<roko_core::ProtocolId> {
        Vec::new()
    }
    fn estimated_cost(&self) -> Option<f64> {
        None
    }
    fn estimated_duration(&self) -> Option<Duration> {
        Some(Duration::from_millis(1))
    }
    async fn execute(
        &self,
        input: Vec<roko_core::Signal>,
        _ctx: &CellContext,
    ) -> roko_core::error::Result<Vec<roko_core::Signal>> {
        Ok(input)
    }
}

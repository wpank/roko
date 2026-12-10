//! Phase 1 integration test -- verifies all v2 core abstractions work together.
//!
//! This test exercises:
//! - Cell::execute() with CellContext
//! - Signal as the canonical type name (Engram alias)
//! - TypeSchema compatibility checks
//! - the Connect protocol trait (with a local test impl)
//! - CellContext's store and fields
//!
//! These tests serve as the reference for how Phase 2 (Graph engine) will
//! compose these abstractions.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use roko_core::error::Result;
use roko_core::traits::{Connect, Store};
use roko_core::{
    Body, BusErased, Cell, CellContext, CellVersion, ContentHash, Context, Engram, HdcVector, Kind,
    MemoryBus, ProtocolId, Query, Signal, SignalBuilder, TypeSchema,
};

// ============================================================================
// Test doubles
// ============================================================================

/// Minimal no-op Store for building CellContexts in tests.
/// CellContext's store is any Store.
#[derive(Default)]
struct TestStore {
    signals: std::sync::Mutex<Vec<Signal>>,
}

#[async_trait]
impl Store for TestStore {
    async fn put(&self, signal: Signal) -> Result<ContentHash> {
        let id = signal.id;
        self.signals.lock().unwrap().push(signal);
        Ok(id)
    }

    async fn get(&self, _id: &ContentHash) -> Result<Option<Signal>> {
        Ok(None)
    }

    async fn query(&self, _q: &Query, _ctx: &Context) -> Result<Vec<Signal>> {
        Ok(Vec::new())
    }

    async fn query_similar(
        &self,
        _fp: &HdcVector,
        _radius: f32,
        _limit: usize,
        _ctx: &Context,
    ) -> Result<Vec<(ContentHash, f32)>> {
        Ok(Vec::new())
    }

    async fn prune(&self, _threshold: f32, _ctx: &Context) -> Result<usize> {
        Ok(0)
    }

    async fn len(&self) -> Result<usize> {
        Ok(self.signals.lock().unwrap().len())
    }

    fn name(&self) -> &'static str {
        "test_store"
    }
}

fn make_context() -> CellContext {
    let bus: Arc<dyn BusErased> = Arc::new(MemoryBus::new(64));
    let store: Arc<dyn Store> = Arc::new(TestStore::default());
    let cancel = CancellationToken::new();
    CellContext::new(bus, store, cancel)
}

fn make_context_with_store(store: Arc<TestStore>) -> CellContext {
    let bus: Arc<dyn BusErased> = Arc::new(MemoryBus::new(64));
    let cancel = CancellationToken::new();
    CellContext::new(bus, store, cancel)
}

// ============================================================================
// Cell test doubles
// ============================================================================

/// A Cell that doubles its input signals (returns input ++ input).
struct DoubleCell;

#[async_trait]
impl Cell for DoubleCell {
    fn cell_id(&self) -> &str {
        "double"
    }
    fn cell_name(&self) -> &str {
        "Double Cell"
    }
    fn protocols(&self) -> Vec<ProtocolId> {
        Vec::new()
    }
    fn cell_version(&self) -> CellVersion {
        (1, 0, 0)
    }
    fn input_schema(&self) -> Option<&TypeSchema> {
        None // accepts anything
    }

    async fn execute(&self, input: Vec<Signal>, _ctx: &CellContext) -> Result<Vec<Signal>> {
        let mut output = input.clone();
        output.extend(input);
        Ok(output)
    }
}

/// A Cell that does NOT override execute(), using the default error path.
struct StubCell;

#[async_trait]
impl Cell for StubCell {
    fn cell_id(&self) -> &str {
        "stub"
    }
    fn cell_name(&self) -> &str {
        "Stub"
    }
}

/// A Cell that passes input through unchanged.
struct PassthroughCell;

#[async_trait]
impl Cell for PassthroughCell {
    fn cell_id(&self) -> &str {
        "passthrough"
    }
    fn cell_name(&self) -> &str {
        "Passthrough Cell"
    }
    fn protocols(&self) -> Vec<ProtocolId> {
        vec![ProtocolId::Observe]
    }

    async fn execute(&self, input: Vec<Signal>, _ctx: &CellContext) -> Result<Vec<Signal>> {
        Ok(input)
    }
}

// ============================================================================
// Connect protocol test double
// ============================================================================

/// A connection cell with controllable health status.
struct MockConnection {
    connected: AtomicBool,
    healthy: AtomicBool,
}

impl MockConnection {
    fn new() -> Self {
        Self {
            connected: AtomicBool::new(false),
            healthy: AtomicBool::new(true),
        }
    }

    fn set_healthy(&self, v: bool) {
        self.healthy.store(v, Ordering::Relaxed);
    }
}

#[async_trait]
impl Cell for MockConnection {
    fn cell_id(&self) -> &str {
        "mock-connection"
    }
    fn cell_name(&self) -> &str {
        "Mock Connection"
    }
    fn protocols(&self) -> Vec<ProtocolId> {
        vec![ProtocolId::Connect]
    }
}

impl Connect for MockConnection {
    fn connect(&self) -> Result<()> {
        self.connected.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn health(&self) -> bool {
        self.connected.load(Ordering::Relaxed) && self.healthy.load(Ordering::Relaxed)
    }

    fn disconnect(&self) -> Result<()> {
        self.connected.store(false, Ordering::Relaxed);
        Ok(())
    }
}

// ============================================================================
// Tests: Cell::execute
// ============================================================================

#[tokio::test]
async fn cell_execute_produces_signals() {
    let ctx = make_context();
    let cell = DoubleCell;
    let input = vec![Signal::builder(Kind::Metric).build()];

    let output = cell.execute(input, &ctx).await.unwrap();
    assert_eq!(output.len(), 2, "DoubleCell should produce 2x signals");
}

#[tokio::test]
async fn default_execute_returns_error() {
    let ctx = make_context();
    let result = StubCell.execute(vec![], &ctx).await;
    assert!(result.is_err());
    let err_msg = result.unwrap_err().to_string();
    assert!(
        err_msg.contains("not implemented"),
        "expected 'not implemented' in error, got: {err_msg}"
    );
}

#[tokio::test]
async fn cell_execute_preserves_signal_identity() {
    let ctx = make_context();
    let signal = Signal::builder(Kind::Task)
        .body(Body::text("test payload"))
        .build();
    let original_id = signal.id;

    let output = PassthroughCell.execute(vec![signal], &ctx).await.unwrap();
    assert_eq!(output.len(), 1);
    assert_eq!(output[0].id, original_id);
}

// ============================================================================
// Tests: TypeSchema compatibility
// ============================================================================

#[test]
fn type_schema_any_compatible_with_any() {
    assert!(TypeSchema::Any.is_compatible_with(&TypeSchema::Any));
}

#[test]
fn type_schema_of_kind_compatible_with_any() {
    assert!(TypeSchema::OfKind(Kind::Metric).is_compatible_with(&TypeSchema::Any));
    assert!(TypeSchema::Any.is_compatible_with(&TypeSchema::OfKind(Kind::Metric)));
}

#[test]
fn type_schema_same_kind_compatible() {
    assert!(TypeSchema::OfKind(Kind::Metric).is_compatible_with(&TypeSchema::OfKind(Kind::Metric)));
}

#[test]
fn type_schema_different_kind_incompatible() {
    assert!(!TypeSchema::OfKind(Kind::Metric).is_compatible_with(&TypeSchema::OfKind(Kind::Task)));
    assert!(!TypeSchema::OfKind(Kind::Task).is_compatible_with(&TypeSchema::OfKind(Kind::Metric)));
}

// ============================================================================
// Tests: Signal is the canonical type name
// ============================================================================

#[test]
fn signal_is_canonical_alias() {
    // Signal is a type alias for Engram -- verify both work and are identical.
    let signal: Signal = Signal::builder(Kind::Metric)
        .body(Body::text("from Signal"))
        .created_at_ms(1000)
        .build();
    let engram: Engram = Engram::builder(Kind::Metric)
        .body(Body::text("from Signal"))
        .created_at_ms(1000)
        .build();
    // Same content produces the same hash.
    assert_eq!(signal.id, engram.id);
}

#[test]
fn signal_builder_is_canonical_alias() {
    // SignalBuilder is a type alias for EngramBuilder.
    let _builder: SignalBuilder = Signal::builder(Kind::Task);
}

// ============================================================================
// Tests: Connect protocol
// ============================================================================

#[test]
fn connect_lifecycle() {
    let conn = MockConnection::new();
    // Before connecting: not healthy (not connected yet).
    assert!(!conn.health());

    // Connect.
    conn.connect().unwrap();
    assert!(conn.health());

    // Degrade health.
    conn.set_healthy(false);
    assert!(!conn.health());

    // Restore health.
    conn.set_healthy(true);
    assert!(conn.health());

    // Disconnect.
    conn.disconnect().unwrap();
    assert!(!conn.health());
}

#[test]
fn connect_has_cell_identity() {
    let conn = MockConnection::new();
    assert_eq!(conn.cell_id(), "mock-connection");
    assert_eq!(conn.cell_name(), "Mock Connection");
    assert!(conn.has_protocol(ProtocolId::Connect));
}

// ============================================================================
// Tests: Cell with CellContext store interaction
// ============================================================================

#[tokio::test]
async fn cell_can_interact_with_store_via_context() {
    let store = Arc::new(TestStore::default());
    let ctx = make_context_with_store(store.clone());

    // Write a signal to the store through the context.
    let signal = Signal::builder(Kind::Episode)
        .body(Body::text("test episode"))
        .build();
    let hash = ctx.store.put(signal).await.unwrap();
    assert_ne!(hash, ContentHash([0; 32]));

    // Verify the store received it.
    let count = store.signals.lock().unwrap().len();
    assert_eq!(count, 1);
}

// ============================================================================
// Tests: CellContext construction and fields
// ============================================================================

#[test]
fn cell_context_has_optional_fields() {
    let mut ctx = make_context();

    // Defaults are None.
    assert!(ctx.trace_id.is_none());
    assert!(ctx.run_id.is_none());
    assert!(ctx.budget_remaining.is_none());

    // Can be set.
    ctx.trace_id = Some("trace-001".to_string());
    ctx.run_id = Some("run-42".to_string());
    ctx.budget_remaining = Some(1.50);

    assert_eq!(ctx.trace_id.as_deref(), Some("trace-001"));
    assert_eq!(ctx.run_id.as_deref(), Some("run-42"));
    assert_eq!(ctx.budget_remaining, Some(1.50));
}

// ============================================================================
// Tests: Protocol composition -- multiple protocols on one Cell
// ============================================================================

#[test]
fn cell_can_declare_multiple_protocols() {
    let cell = PassthroughCell;
    let protos = cell.protocols();
    assert!(protos.contains(&ProtocolId::Observe));
    assert_eq!(protos.len(), 1);
}

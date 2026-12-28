//! Typed, bounded broadcast event bus with replay support.
//!
//! This generalises the pattern used in `roko-core` event fabric and the
//! ad-hoc `mpsc::UnboundedSender<AgentEvent>` channels in the legacy mori agent.
//!
//! # Architecture
//!
//! ```text
//!   Producer ──emit()──► EventBus ──broadcast──► Subscriber₁
//!                           │                    Subscriber₂
//!                           │                    Subscriber₃
//!                           ▼
//!                      ReplayRing (bounded deque)
//! ```
//!
//! The bus is parameterised over a single event type `E: Clone + Send + Sync + 'static`.
//! It combines:
//! - A `tokio::sync::broadcast` channel for live fan-out to all subscribers.
//! - A bounded `VecDeque` ring for durable replay (new subscribers can catch up).
//! - Monotonic sequence numbering for gap detection and ordered replay.
//!
//! # Example
//!
//! ```
//! use roko_runtime::event_bus::EventBus;
//!
//! #[derive(Debug, Clone)]
//! enum MyEvent {
//!     Tick(u64),
//!     Message(String),
//! }
//!
//! let bus = EventBus::<MyEvent>::new(1024);
//! let mut rx = bus.subscribe();
//!
//! bus.emit(MyEvent::Tick(1));
//! bus.emit(MyEvent::Message("hello".into()));
//!
//! // Replay all events from sequence 0
//! let events = bus.replay_from(0);
//! assert_eq!(events.len(), 2);
//! ```

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{
    any::{Any, TypeId},
    collections::{HashMap, VecDeque},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use tokio::sync::broadcast;
use tracing::trace;

use crate::heartbeat_types::{CognitiveSignal, HeartbeatTick, WakeupCondition};
use crate::lifecycle::LifecycleTransition;

/// A sequenced, timestamped envelope wrapping a user event.
#[derive(Debug, Clone)]
pub struct Envelope<E> {
    /// Monotonically increasing sequence number (bus-scoped).
    pub seq: u64,
    /// Unix timestamp in milliseconds when the event was emitted.
    pub ts_millis: u64,
    /// Exact durable per-run byte cursor established before live publication.
    pub cursor: Option<u64>,
    /// The wrapped event payload.
    pub payload: E,
}

/// A compact summary of a gate verdict included in plan-revision events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateVerdictSummary {
    /// The gate name that produced the verdict.
    pub gate: String,
    /// Whether the gate passed.
    pub passed: bool,
    /// Optional structured failure classification, such as `type_error`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classification: Option<String>,
    /// Stable failure pattern ids associated with this verdict.
    #[serde(default)]
    pub failure_pattern_ids: Vec<String>,
    /// Blocking findings that make same-prompt retry insufficient.
    #[serde(default)]
    pub blocking_findings: Vec<String>,
    /// Optional free-form details from the gate or logger.
    pub details: Option<String>,
}

/// Why a plan revision event was emitted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanRevisionReason {
    /// The task exhausted its gate-failure retry budget.
    GateFailureLimit {
        /// The number of gate attempts that were allowed before revision.
        attempts: u32,
    },
}

/// Events shared across the runtime event bus.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RokoEvent {
    /// Emitted when repeated gate failures should trigger a plan revision.
    PlanRevision {
        /// Durable request id for the future planner agent.
        request_id: String,
        /// The plan being revised.
        plan_id: String,
        /// The task that exhausted its retries.
        task_id: String,
        /// The reason the plan revision was requested.
        reason: PlanRevisionReason,
        /// Structured next action that produced this event.
        required_next_action: String,
        /// De-duplicated failure pattern ids across the request.
        failure_pattern_ids: Vec<String>,
        /// Blocking findings the planner must address.
        blocking_findings: Vec<String>,
        /// Summaries of the failing gate verdicts.
        failing_verdicts: Vec<GateVerdictSummary>,
        /// Tail of the task log captured at the point of failure.
        log_tail: String,
        /// UTC timestamp for when the revision event was emitted.
        issued_at: chrono::DateTime<chrono::Utc>,
    },
    /// Emitted when the runtime heartbeat policy publishes a cognitive tick.
    HeartbeatTick(HeartbeatTick),
    /// Emitted when an urgent condition bypasses normal heartbeat cadence.
    HeartbeatWakeup {
        /// Wakeup condition that triggered the early gamma tick.
        condition: WakeupCondition,
        /// UTC timestamp for when the wakeup was emitted.
        issued_at: chrono::DateTime<chrono::Utc>,
    },
    /// Emitted when heartbeat meta-cognition or scheduling requests loop control.
    CognitiveSignal {
        /// Control signal produced by heartbeat governance.
        signal: CognitiveSignal,
        /// UTC timestamp for when the signal was emitted.
        issued_at: chrono::DateTime<chrono::Utc>,
    },
    /// Emitted when an agent lifecycle state changes.
    AgentLifecycleTransition(LifecycleTransition),
    /// BEAT-05 BROADCAST step: published after PERSIST to notify downstream
    /// consumers (dashboard, watchers, other agents) of tick outcomes.
    TickBroadcast {
        /// Tick sequence number.
        tick_id: u64,
        /// Agent that produced the tick.
        agent_id: String,
        /// Selected inference tier.
        tier: roko_primitives::tier::InferenceTier,
        /// Whether the tick outcome passed verification.
        passed: Option<bool>,
        /// Total cost of this tick in USD.
        cost_usd: f64,
        /// UTC timestamp of the broadcast.
        broadcast_at: chrono::DateTime<chrono::Utc>,
    },
    /// BEAT-05 REACT step: emitted when the React.decide() react hook fires.
    ReactDecision {
        /// Tick that triggered the react.
        tick_id: u64,
        /// Decision made by the policy.
        decision: String,
        /// Cognitive signals generated by the react step.
        signals: Vec<CognitiveSignal>,
        /// UTC timestamp.
        decided_at: chrono::DateTime<chrono::Utc>,
    },
}

/// Shared interior state backing both [`EventBus`] and [`BusSender`].
struct Shared<E> {
    tx: broadcast::Sender<Envelope<E>>,
    /// The replay ring. Its lock also orders emission: an event takes its
    /// sequence number, enters the ring and is broadcast under it, so seq
    /// order, ring order and broadcast order are one, and a subscriber
    /// installed under it ([`EventBus::subscribe_from`]) gets each event
    /// either in its replay or on its live receiver, never both or neither.
    ring: Mutex<VecDeque<Envelope<E>>>,
    /// The sequence number the next event takes. Written only under the
    /// ring lock; [`EventBus::total_emitted`] reads it without the lock.
    seq: AtomicU64,
    capacity: usize,
}

impl<E: Clone + Send + Sync + 'static> Shared<E> {
    fn emit_inner(&self, event: E, cursor: Option<u64>) -> u64 {
        let seq = {
            let mut ring = self.ring.lock();
            let seq = self.seq.load(Ordering::Relaxed);
            let envelope = Envelope {
                seq,
                ts_millis: current_ts_millis(),
                cursor,
                payload: event,
            };
            if ring.len() >= self.capacity {
                ring.pop_front();
            }
            ring.push_back(envelope.clone());
            // A broadcast send never blocks: a full channel overwrites its
            // oldest slot, and its laggards learn so on their next receive.
            let _ = self.tx.send(envelope);
            self.seq.store(seq + 1, Ordering::Release);
            seq
        };
        trace!(seq = seq, "event emitted");
        seq
    }
}

/// The retained events from a sequence number on and a live receiver that
/// starts right after them, taken together: what
/// [`EventBus::subscribe_from`] returns.
pub struct Subscription<E> {
    /// Retained events with `seq >= after_seq`, oldest first.
    pub replay: Vec<Envelope<E>>,
    /// Live events, the first of which has sequence number `next_seq`.
    pub live: broadcast::Receiver<Envelope<E>>,
    /// The sequence number of the next event emitted after the subscription.
    pub next_seq: u64,
}

/// A typed, bounded broadcast event bus with replay ring.
///
/// Generic over any `E: Clone + Send + Sync + 'static`. The bus never blocks
/// producers: if a subscriber falls behind, it will miss events on the live
/// broadcast channel (but can always catch up via [`replay_from`]).
pub struct EventBus<E: Clone + Send + Sync + 'static> {
    shared: Arc<Shared<E>>,
}

impl<E: Clone + Send + Sync + 'static> Clone for EventBus<E> {
    fn clone(&self) -> Self {
        Self {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl<E: Clone + Send + Sync + 'static> EventBus<E> {
    /// Creates a new event bus with the given capacity for both the broadcast
    /// channel and the replay ring.
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity);
        Self {
            shared: Arc::new(Shared {
                tx,
                ring: Mutex::new(VecDeque::with_capacity(capacity)),
                seq: AtomicU64::new(0),
                capacity,
            }),
        }
    }

    /// Emits an event to all live subscribers and appends it to the replay ring.
    ///
    /// This never blocks. If the ring is full, the oldest event is evicted.
    /// If all subscribers have dropped, the event is still recorded in the ring.
    /// Returns the sequence number assigned to the emitted event.
    pub fn emit(&self, event: E) -> u64 {
        self.shared.emit_inner(event, None)
    }

    /// Emit an event that has already crossed a durable persistence boundary.
    pub fn emit_with_cursor(&self, event: E, cursor: Option<u64>) -> u64 {
        self.shared.emit_inner(event, cursor)
    }

    /// Subscribes to live events. Returns a broadcast receiver.
    ///
    /// Events emitted before this call are not received on this channel —
    /// use [`replay_from`] to catch up, or [`Self::subscribe_from`] to do
    /// both at one point.
    pub fn subscribe(&self) -> broadcast::Receiver<Envelope<E>> {
        self.shared.tx.subscribe()
    }

    /// Subscribe to live events and take the retained events with
    /// `seq >= after_seq`, at one point of the bus: every event emitted is
    /// in the replay or on the live receiver, exactly once. Calling
    /// [`replay_from`] and [`Self::subscribe`] apart loses what is emitted
    /// between them, or delivers it twice.
    pub fn subscribe_from(&self, after_seq: u64) -> Subscription<E> {
        let ring = self.shared.ring.lock();
        Subscription {
            live: self.shared.tx.subscribe(),
            replay: ring
                .iter()
                .filter(|e| e.seq >= after_seq)
                .cloned()
                .collect(),
            next_seq: self.shared.seq.load(Ordering::Relaxed),
        }
    }

    /// Returns a snapshot of all events in the replay ring with `seq >= after_seq`.
    pub fn replay_from(&self, after_seq: u64) -> Vec<Envelope<E>> {
        self.shared
            .ring
            .lock()
            .iter()
            .filter(|e| e.seq >= after_seq)
            .cloned()
            .collect()
    }

    /// Returns the total number of events ever emitted (including evicted ones).
    pub fn total_emitted(&self) -> u64 {
        self.shared.seq.load(Ordering::Acquire)
    }

    /// Returns the current number of events in the replay ring.
    pub fn ring_len(&self) -> usize {
        self.shared.ring.lock().len()
    }

    /// Returns the capacity of the event bus.
    pub fn capacity(&self) -> usize {
        self.shared.capacity
    }

    /// Returns a sender handle that can be shared across tasks/threads.
    ///
    /// The `BusSender` only supports emission — it cannot subscribe or replay.
    /// This is useful for passing to subsystems that only produce events.
    pub fn sender(&self) -> BusSender<E> {
        BusSender {
            shared: Arc::clone(&self.shared),
        }
    }
}

/// A cloneable, send-safe handle for emitting events into an [`EventBus`].
///
/// Created via [`EventBus::sender`]. Only supports emitting — cannot subscribe
/// or replay. Safe to send across threads and tasks.
#[derive(Clone)]
pub struct BusSender<E: Clone + Send + Sync + 'static> {
    shared: Arc<Shared<E>>,
}

impl<E: Clone + Send + Sync + 'static> BusSender<E> {
    /// Emit an event. Same semantics as [`EventBus::emit`].
    /// Returns the sequence number assigned to the emitted event.
    pub fn emit(&self, event: E) -> u64 {
        self.shared.emit_inner(event, None)
    }

    /// Emit an event with an exact durable per-run byte cursor.
    pub fn emit_with_cursor(&self, event: E, cursor: Option<u64>) -> u64 {
        self.shared.emit_inner(event, cursor)
    }
}

static ROKO_EVENT_BUS: OnceLock<EventBus<RokoEvent>> = OnceLock::new();
static RUNTIME_EVENT_BUSES: OnceLock<Mutex<HashMap<TypeId, &'static (dyn Any + Send + Sync)>>> =
    OnceLock::new();

/// Returns the process-local shared runtime event bus for `RokoEvent`.
pub fn global_event_bus() -> &'static EventBus<RokoEvent> {
    ROKO_EVENT_BUS.get_or_init(|| EventBus::new(1024))
}

/// Global event bus for workflow runtime events.
///
/// The workflow engine emits `RuntimeEvent`s here; adapters (ACP, SSE, JSONL, TUI)
/// subscribe to receive them.
pub fn runtime_event_bus<RuntimeEvent>() -> &'static EventBus<RuntimeEvent>
where
    RuntimeEvent: Clone + Send + Sync + 'static,
{
    let buses = RUNTIME_EVENT_BUSES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut buses = buses.lock();
    let type_id = TypeId::of::<RuntimeEvent>();

    if let Some(bus) = buses.get(&type_id) {
        // SAFETY: We always insert an `EventBus<RuntimeEvent>` keyed by
        // `TypeId::of::<RuntimeEvent>()`, so the downcast is infallible.
        if let Some(typed) = bus.downcast_ref::<EventBus<RuntimeEvent>>() {
            return typed;
        }
        unreachable!("invariant: runtime event bus registry stores EventBus by TypeId");
    }

    // The bus is generic over `RuntimeEvent` by design: callers parameterise
    // with `roko_core::RuntimeEvent` (or any other `Clone + Send + Sync + 'static`
    // type) so the event bus layer stays domain-agnostic.
    let bus: &'static EventBus<RuntimeEvent> = Box::leak(Box::new(EventBus::new(2048)));
    buses.insert(type_id, bus);
    bus
}

/// Emit a RuntimeEvent to the global runtime bus.
/// Convenience wrapper around `runtime_event_bus().emit(event)`.
pub fn emit_runtime_event<RuntimeEvent>(event: RuntimeEvent) -> u64
where
    RuntimeEvent: Clone + Send + Sync + 'static,
{
    let bus = runtime_event_bus::<RuntimeEvent>();
    bus.emit(event)
}

/// Emit a RuntimeEvent after its durable consumer returns a per-run cursor.
pub fn emit_runtime_event_with_cursor<RuntimeEvent>(event: RuntimeEvent, cursor: Option<u64>) -> u64
where
    RuntimeEvent: Clone + Send + Sync + 'static,
{
    let bus = runtime_event_bus::<RuntimeEvent>();
    bus.emit_with_cursor(event, cursor)
}

#[allow(clippy::cast_possible_truncation)]
fn current_ts_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq)]
    enum TestEvent {
        Ping(u32),
        Pong(String),
    }

    #[test]
    fn emit_and_replay() {
        let bus = EventBus::new(16);
        bus.emit(TestEvent::Ping(1));
        bus.emit(TestEvent::Pong("hello".into()));
        bus.emit(TestEvent::Ping(2));

        let all = bus.replay_from(0);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].seq, 0);
        assert_eq!(all[1].seq, 1);
        assert_eq!(all[2].seq, 2);
        assert!(all.iter().all(|envelope| envelope.cursor.is_none()));

        // Replay from midpoint.
        let partial = bus.replay_from(2);
        assert_eq!(partial.len(), 1);
        assert_eq!(partial[0].payload, TestEvent::Ping(2));
    }

    #[test]
    fn ring_eviction() {
        let bus = EventBus::new(3);
        bus.emit(TestEvent::Ping(1));
        bus.emit(TestEvent::Ping(2));
        bus.emit(TestEvent::Ping(3));
        bus.emit(TestEvent::Ping(4)); // evicts Ping(1)

        assert_eq!(bus.ring_len(), 3);
        assert_eq!(bus.total_emitted(), 4);

        let all = bus.replay_from(0);
        // seq 0 (Ping(1)) was evicted, so only seq 1, 2, 3 remain.
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].seq, 1);
    }

    #[tokio::test]
    async fn subscribe_receives_live_events() {
        let bus = EventBus::new(16);
        let mut rx = bus.subscribe();

        bus.emit(TestEvent::Ping(42));

        let env = rx
            .recv()
            .await
            .expect("invariant: subscriber should receive the emitted live event");
        assert_eq!(env.payload, TestEvent::Ping(42));
        assert_eq!(env.seq, 0);
        assert!(env.ts_millis > 0);
    }

    #[tokio::test]
    async fn durable_cursor_survives_live_and_replay_delivery() {
        let bus = EventBus::new(16);
        let mut rx = bus.subscribe();

        bus.emit_with_cursor(TestEvent::Ping(42), Some(128));

        let live = rx
            .recv()
            .await
            .expect("subscriber should receive cursor-bearing event");
        assert_eq!(live.cursor, Some(128));
        assert_eq!(bus.replay_from(0)[0].cursor, Some(128));
    }

    /// ASYNC-04: emitters on several threads at once. The ring and a live
    /// subscriber both see every event in strictly increasing `seq` order,
    /// so a reader that keeps a high-water mark (`/ws`, `/api/events`) never
    /// skips a late lower seq, and a replay never looks like a gap.
    #[test]
    fn concurrent_emitters_keep_seq_order_in_ring_and_broadcast() {
        const THREADS: usize = 8;
        const PER_THREAD: usize = 10_000;
        let total = THREADS * PER_THREAD;
        let bus = EventBus::<usize>::new(total);
        let mut live = bus.subscribe();
        let start = Arc::new(std::sync::Barrier::new(THREADS));
        let emitters: Vec<_> = (0..THREADS)
            .map(|thread| {
                let bus = bus.clone();
                let start = Arc::clone(&start);
                std::thread::spawn(move || {
                    start.wait();
                    for index in 0..PER_THREAD {
                        bus.emit(thread * PER_THREAD + index);
                    }
                })
            })
            .collect();
        for emitter in emitters {
            emitter.join().expect("an emitter thread");
        }

        let ring: Vec<u64> = bus.replay_from(0).iter().map(|event| event.seq).collect();
        assert_eq!(ring.len(), total);
        if let Some(pair) = ring.windows(2).find(|pair| pair[0] >= pair[1]) {
            panic!("the ring holds seq {} before seq {}", pair[0], pair[1]);
        }
        let mut previous = None;
        for _ in 0..total {
            let seq = live.try_recv().expect("every event is broadcast").seq;
            if let Some(previous) = previous {
                assert!(
                    seq > previous,
                    "a subscriber received seq {seq} after seq {previous}"
                );
            }
            previous = Some(seq);
        }
    }

    /// ASYNC-03: subscribing while another thread emits. The replay and the
    /// live receiver together hold every event from the requested sequence
    /// on, each once and in order, and the live receiver starts at
    /// `next_seq`.
    #[test]
    fn subscribe_from_hands_over_from_replay_to_live_without_gap_or_repeat() {
        const EVENTS: usize = 4_000;
        let bus = EventBus::<usize>::new(2 * EVENTS);
        for index in 0..100 {
            bus.emit(index);
        }
        let emitter = {
            let bus = bus.clone();
            std::thread::spawn(move || {
                for index in 100..EVENTS {
                    bus.emit(index);
                }
            })
        };
        while bus.total_emitted() < 1_000 {
            std::thread::yield_now();
        }
        let Subscription {
            replay,
            mut live,
            next_seq,
        } = bus.subscribe_from(50);
        emitter.join().expect("the emitter thread");

        assert_eq!(replay.first().map(|event| event.seq), Some(50));
        assert_eq!(replay.last().map(|event| event.seq + 1), Some(next_seq));
        let mut seqs: Vec<u64> = replay.iter().map(|event| event.seq).collect();
        while let Ok(event) = live.try_recv() {
            seqs.push(event.seq);
        }
        assert_eq!(seqs, (50..EVENTS as u64).collect::<Vec<_>>());
    }

    #[test]
    fn sender_handle() {
        let bus = EventBus::new(16);
        let sender = bus.sender();
        sender.emit(TestEvent::Pong("from sender".into()));

        let all = bus.replay_from(0);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].payload, TestEvent::Pong("from sender".into()));
    }

    #[test]
    fn plan_revision_event_round_trips_through_json() {
        let event = RokoEvent::PlanRevision {
            request_id: "replan-abc".into(),
            plan_id: "plan-123".into(),
            task_id: "task-abc".into(),
            reason: PlanRevisionReason::GateFailureLimit { attempts: 3 },
            required_next_action: "needs_replan".into(),
            failure_pattern_ids: vec!["E0277::src/lib.rs".into()],
            blocking_findings: vec!["failure requires plan shape revision".into()],
            failing_verdicts: vec![
                GateVerdictSummary {
                    gate: "compile".into(),
                    passed: false,
                    classification: Some("type_error".into()),
                    failure_pattern_ids: vec!["E0277::src/lib.rs".into()],
                    blocking_findings: vec!["failure requires plan shape revision".into()],
                    details: Some("E0277".into()),
                },
                GateVerdictSummary {
                    gate: "clippy".into(),
                    passed: false,
                    classification: None,
                    failure_pattern_ids: Vec::new(),
                    blocking_findings: Vec::new(),
                    details: None,
                },
            ],
            log_tail: "line 1\nline 2".into(),
            issued_at: chrono::Utc::now(),
        };

        let json = serde_json::to_string(&event)
            .expect("invariant: plan revision event should serialize to JSON");
        let decoded: RokoEvent = serde_json::from_str(&json)
            .expect("invariant: serialized plan revision event should deserialize");

        assert_eq!(decoded, event);
    }

    #[test]
    fn plan_revision_event_flows_through_bus() {
        let bus = EventBus::new(8);
        let event = RokoEvent::PlanRevision {
            request_id: "replan-def".into(),
            plan_id: "plan-123".into(),
            task_id: "task-abc".into(),
            reason: PlanRevisionReason::GateFailureLimit { attempts: 3 },
            required_next_action: "needs_replan".into(),
            failure_pattern_ids: vec!["test::panic".into()],
            blocking_findings: vec!["repeated test failure exhausted retry budget".into()],
            failing_verdicts: vec![GateVerdictSummary {
                gate: "test".into(),
                passed: false,
                classification: Some("test_expectation_failure".into()),
                failure_pattern_ids: vec!["test::panic".into()],
                blocking_findings: vec!["repeated test failure exhausted retry budget".into()],
                details: Some("tests failed".into()),
            }],
            log_tail: "tail".into(),
            issued_at: chrono::Utc::now(),
        };

        bus.emit(event.clone());

        let replayed = bus.replay_from(0);
        assert_eq!(replayed.len(), 1);
        assert_eq!(replayed[0].payload, event);
    }
}

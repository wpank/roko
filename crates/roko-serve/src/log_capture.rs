//! Test support: the messages a closure logs through `tracing`, so a test can
//! assert what a check reports (an auth or CORS misconfiguration warning)
//! rather than only that it does not panic.
//!
//! [`messages_at`] installs a recording subscriber as this thread's default
//! for the closure alone, so tests running on other threads neither reach it
//! nor see its events.

use std::fmt;
use std::sync::{Arc, Mutex};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

/// The messages `f` logged at `level` on this thread, in order.
pub(crate) fn messages_at(level: Level, f: impl FnOnce()) -> Vec<String> {
    let events = Arc::new(Mutex::new(Vec::new()));
    let dispatch = tracing::Dispatch::new(Recorder(Arc::clone(&events)));
    tracing::dispatcher::with_default(&dispatch, f);
    let events = events.lock().expect("the captured events");
    events
        .iter()
        .filter(|(at, _)| *at == level)
        .map(|(_, message)| message.clone())
        .collect()
}

/// A subscriber that keeps each event's level and message.
struct Recorder(Arc<Mutex<Vec<(Level, String)>>>);

impl Subscriber for Recorder {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut message = Message::default();
        event.record(&mut message);
        self.0
            .lock()
            .expect("the captured events")
            .push((*event.metadata().level(), message.0));
    }

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

/// An event's `message` field, as the event's format string renders it.
#[derive(Default)]
struct Message(String);

impl Visit for Message {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

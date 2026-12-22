//! Fuzz target: JSONL parsing in roko-fs (FileSubstrate line reader).
//!
//! Exercises the `serde_json::from_str::<Signal>` path `FileSubstrate` takes
//! for each line when it replays `.roko/signals.jsonl` on startup. The log is
//! untrusted on-disk bytes, and a bad line must be skipped, never panic or
//! allocate unboundedly.

#![no_main]

use libfuzzer_sys::fuzz_target;
use roko_core::Signal;

fuzz_target!(|data: &[u8]| {
    // The reader requires valid UTF-8; skip non-UTF-8 sequences.
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    // The replay path: one Signal per line.
    for line in text.lines() {
        let _ = serde_json::from_str::<Signal>(line);
    }

    // Also try treating the entire input as a single JSONL line.
    let _ = serde_json::from_str::<Signal>(text);
});

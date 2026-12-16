# 27.04 -- Mutation Consent and Experiments

> Depth file for [27-ACP.md](../../27-ACP.md).

---

## Mutation Consent Protocol

ACP sessions use a consent protocol before performing file mutations. The
server can request permission from the IDE before making changes to the
workspace.

### Request Flow

```
Server -> Client: session/request_permission
   { "sessionId": "abc", "action": "file_write", "path": "src/main.rs" }

Client -> Server: (response)
   { "approved": true }
```

The `send_request()` method on `StdioTransport` sends a JSON-RPC request and
waits for the matching response via a `oneshot` channel:

```rust
pub async fn send_request(
    &mut self,
    method: &str,
    params: serde_json::Value,
) -> TransportResult<JsonRpcResponse> {
    let request_id = self.next_id.fetch_add(1, Ordering::Relaxed);
    let (sender, receiver) = oneshot::channel();
    self.pending_requests.lock()?.insert(request_id, sender);
    // Send request and await response
    self.write_message(&request).await?;
    receiver.await
        .map_err(|_| TransportError::ResponseChannelClosed { request_id })
}
```

### Cancellation Safety

A `PendingRequestGuard` ensures the pending registry is cleaned up if the
request future is cancelled (e.g., by a `session/cancel` notification):

```rust
struct PendingRequestGuard {
    request_id: u64,
    pending_requests: Arc<Mutex<HashMap<u64, oneshot::Sender<JsonRpcResponse>>>>,
}

impl Drop for PendingRequestGuard {
    fn drop(&mut self) {
        self.pending_requests.lock().ok().map(|mut p| p.remove(&self.request_id));
    }
}
```

### File Change Notifications

After mutations are performed, the server notifies the IDE:

```rust
pub struct FileChangeNotification {
    pub path: String,
    pub change_type: FileChangeType,  // Created | Modified | Deleted
}
```

These are sent as `session/update` notifications:

```json
{
  "sessionUpdate": "file_change",
  "fileChange": {
    "path": "src/main.rs",
    "changeType": "modified"
  }
}
```

### Worktree Change Detection

The `WorktreeChangeSnapshot` struct in the ACP runner captures git state before
and after opaque provider phases:

```rust
pub(crate) struct WorktreeChangeSnapshot {
    head: Option<String>,           // HEAD commit hash
    dirty: BTreeMap<String, Option<String>>,  // path -> content hash
}
```

`capture()` records HEAD and content signatures for all dirty paths.
`changed_files()` diffs the before/after snapshots to identify net changes,
including files modified by commits the provider created internally.

## Prompt Experiments (A/B Testing)

An ACP prompt takes no part in prompt experiments: it draws no arm and neither
reads nor writes `.roko/learn/experiments.json`. A prompt is a capture, with no
check to settle a trial (find-e6f156, find-c4e0f8). Prompt experiments run on Graph
tasks, which draw an arm per attempt and settle its trial from the attempt's
verdict (`crates/roko-cli/src/graph_task_dispatch/prompt_experiment.rs`).

## Session Modes

ACP sessions support multiple editing modes that affect prompt composition
and tool availability:

```rust
pub struct ModeInfo {
    pub id: String,
    pub name: String,
    pub description: String,
}

pub struct ModesInfo {
    pub available_modes: Vec<ModeInfo>,
    pub current_mode: String,
}
```

Mode changes are applied via `session/set_mode`:

```json
{
  "sessionId": "abc-123",
  "modeId": "plan"
}
```

The server responds with updated config options that reflect the new mode's
available settings.

## Session Config Options

The config option system provides a typed interface for IDE dropdowns and
toggles:

```rust
pub struct ConfigOption {
    pub id: String,
    pub label: String,
    pub option_type: ConfigOptionType,
    pub current_value: ConfigOptionValue,
    pub enum_values: Option<Vec<String>>,
}

pub enum ConfigOptionType {
    String,
    Number,
    Boolean,
    Enum,
}
```

Standard config options include:

| Option ID | Type | Description |
|---|---|---|
| `model` | Enum | Active model selection |
| `effort` | Enum | Reasoning effort (low/medium/high/max) |
| `budget` | Number | Session budget in USD |
| `sandbox_level` | Enum | Sandbox enforcement level |
| `review_strictness` | Enum | Gate review strictness |
| `clippy_enabled` | Boolean | Run clippy gate |
| `tests_enabled` | Boolean | Run test gate |

Config updates trigger `session/update` notifications with the full updated
option list.

## Source

- `crates/roko-acp/src/transport.rs` -- Request/response with pending registry
- `crates/roko-acp/src/runner.rs` -- WorktreeChangeSnapshot and file change detection
- `crates/roko-acp/src/session.rs` -- Session config options and modes
- `crates/roko-acp/src/types.rs` -- ConfigOption, ModeInfo, FileChangeNotification
- `crates/roko-learn/src/prompt_experiment.rs` -- ExperimentStore

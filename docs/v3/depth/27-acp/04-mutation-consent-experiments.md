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
    pub current_mode_id: String,
    pub available_modes: Vec<ModeInfo>,
}
```

The modes are `AcpMode` (`crates/roko-acp/src/mode.rs`), each working as an
agent role whose bundled contract gates the session's tools: `code` (the
implementer, the default), `plan` (the strategist) and `research` (the
researcher). Mode changes are applied via `session/set_mode`:

```json
{
  "sessionId": "abc-123",
  "modeId": "plan"
}
```

The server responds with the session's config options. A change of mode clears
the conversation history. An id that names no mode is refused with
`INVALID_PARAMS` (`unknown mode '<id>': expected one of code, plan, research`),
never read as `code`.

## Session Config Options

The config option system provides a typed interface for IDE dropdowns and
toggles:

```rust
pub struct ConfigOption {
    pub id: String,
    pub name: String,
    pub option_type: ConfigOptionType, // serialized as `type`
    pub category: String,
    pub current_value: serde_json::Value,
    pub description: Option<String>,
    pub options: Option<Vec<ConfigOptionValue>>,
}

pub enum ConfigOptionType {
    Select,
    Boolean,
}
```

A session advertises these options, all of them selects:

| Option ID | Values | Description |
|---|---|---|
| `provider` | The `[providers.*]` keys | Active provider |
| `model` | The provider's `[models.*]` keys | Active model selection |
| `effort` | `low`, `medium`, `high`, `max` | Reasoning effort |
| `workflow` | `none` (the default), `express`, `standard`, `full`, `auto` | How a prompt runs: one agent dispatch, or a workflow pipeline (`auto` picks one from the prompt) |
| `clippy` | `on`, `off` | Whether the pipeline's check phase runs a declared rung that lints, or the built-in clippy check; `[gates] clippy_enabled` sets the default |
| `tests` | `on`, `off` | Whether the check phase runs a declared rung that tests, or the built-in test check; on unless `[gates] skip_tests` |

`session/config/update` also takes `review_strictness` and `max_iterations` (1
to 3), which the session does not advertise. Its response carries the full
updated option list; a `config_option_update` notification sends it when the
config files change on disk and on `session/resume`.

The check phase runs the workspace's required `[[gates.rungs]]`; a Cargo
workspace that declares none gets the built-in compile, test and clippy checks,
the test and clippy checks skipped once the adaptive thresholds have seen them
pass often enough, and any other workspace gets no check
(`check_phase_checks`, `crates/roko-acp/src/runner.rs`). A check that runs cargo
first waits for the repository's compile lock
(`crates/roko-gate/src/compile_lock.rs`), as a plan's cargo verify step does.

## Source

- `crates/roko-acp/src/transport.rs` -- Request/response with pending registry
- `crates/roko-acp/src/runner.rs` -- WorktreeChangeSnapshot and file change detection
- `crates/roko-acp/src/session.rs` -- Session config options and modes
- `crates/roko-acp/src/types.rs` -- ConfigOption, ModeInfo, FileChangeNotification
- `crates/roko-learn/src/prompt_experiment.rs` -- ExperimentStore

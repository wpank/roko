//! Cross-process IPC layer for [`SharedStateHub`].
//!
//! Enables `roko dashboard` running in a second terminal to connect to the
//! live [`StateHub`] inside a running `roko plan run` process.
//!
//! # Protocol
//!
//! All frames are **length-prefixed JSON**: a 4-byte big-endian `u32` body
//! length followed by a UTF-8 JSON object.  Each message has a `"type"`
//! discriminator and a `"data"` payload:
//!
//! ```json
//! { "type": "snapshot", "data": { /* DashboardSnapshot */ } }
//! { "type": "event",    "data": { /* DashboardEvent   */ } }
//! ```
//!
//! On each new connection the client first sends one hello frame carrying the
//! hub token (see *Authentication*).  The server then sends one `snapshot`
//! frame (the current materialized state) and streams `event` frames for every
//! subsequent [`DashboardEvent`] published to the hub.  The client applies the
//! snapshot to a fresh in-process hub, then subscribes to the live event stream
//! from that hub — so the TUI sees zero-copy local state just like a co-located
//! run.
//!
//! ```json
//! { "token": "<contents of .roko/runtime/hub.token>" }
//! ```
//!
//! # Authentication
//!
//! Before it binds the socket, the server writes a random per-run token to
//! `.roko/runtime/hub.token`, created with mode `0600`.  A connection whose
//! first frame is missing, oversized, malformed or carries another token is
//! closed without a single frame being sent, so the event stream (plan and
//! task progress, agent output, cost events) reaches only callers that can read
//! that file.  This is the socket's counterpart of the launch token in
//! `.roko/runtime/serve.token`: it admits the processes of the user who
//! started the server.  It does not hold back other processes of that same
//! user, or root, which can read the token file; roko treats those as the
//! operator.  What it adds to the socket's own mode `0600`:
//!
//! - the socket is bound before it is chmod-ed, so for a moment it carries
//!   umask-default permissions; the token file never does;
//! - some platforms ignore permissions on socket files, while every platform
//!   enforces them on a regular file.
//!
//! # Socket path
//!
//! `.roko/runtime/hub.sock` — alongside the daemon socket.  The socket and
//! `hub.token` are created when the server starts and removed when it exits.
//! A Unix socket path must fit `sun_path` (104 bytes on macOS, 108 on Linux),
//! so under a deep checkout the server binds `hub.sock` in a short private
//! directory instead, `/tmp/roko-<uid>/<workspace hash>/`, and writes that
//! path to `.roko/runtime/hub.sock.path`, which clients read first (1224).
//! That directory is removed with the last socket in it (bug-d5cddf).
//!
//! # Fallback
//!
//! When no socket exists (or the connection fails), `try_connect_hub_ipc`
//! returns `None` and the caller falls back to the existing file-polling path.

#[cfg(unix)]
mod unix {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    use anyhow::{Context as _, Result};
    use serde::de::DeserializeOwned;
    use serde::{Deserialize, Serialize};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{UnixListener, UnixStream};
    use tokio::task::JoinHandle;
    use tokio_util::sync::CancellationToken;
    use tracing::{debug, warn};

    use roko_core::dashboard_snapshot::{DashboardEvent, DashboardSnapshot};

    use crate::state_hub::SharedStateHub;

    // ── Wire protocol ─────────────────────────────────────────────────────────

    /// A framed IPC message with a type discriminator.
    #[derive(Debug, Serialize, Deserialize)]
    #[serde(tag = "type", content = "data", rename_all = "snake_case")]
    enum HubIpcMessage {
        /// Full materialized snapshot sent once on connect.
        ///
        /// Boxed to reduce the enum stack size (DashboardSnapshot is ~1360 bytes).
        Snapshot(Box<DashboardSnapshot>),
        /// One event to be applied incrementally after the snapshot.
        ///
        /// Boxed too: the largest event (`call_cost`) is over 200 bytes.
        Event(Box<DashboardEvent>),
    }

    /// The first frame a client sends: the token it read from `hub.token`.
    ///
    /// No `Debug` derive, so the token cannot end up in a log line.
    #[derive(Serialize, Deserialize)]
    struct HubIpcHello {
        token: String,
    }

    /// Largest hello frame the server reads. A token is 64 bytes; the cap
    /// stops a client from making the server allocate a large buffer.
    const MAX_HELLO_FRAME_BYTES: u32 = 4096;

    /// How long the server waits for a client's hello before closing.
    const HELLO_TIMEOUT: Duration = Duration::from_secs(5);

    /// Write a length-prefixed JSON frame to `stream`.
    ///
    /// Format: 4-byte big-endian body length + UTF-8 JSON body.
    pub(crate) async fn write_frame<T: Serialize>(stream: &mut UnixStream, msg: &T) -> Result<()> {
        let body = serde_json::to_vec(msg).context("serialize IPC frame")?;
        let len = u32::try_from(body.len()).context("frame too large")?;
        stream
            .write_all(&len.to_be_bytes())
            .await
            .context("write IPC frame length")?;
        stream
            .write_all(&body)
            .await
            .context("write IPC frame body")?;
        Ok(())
    }

    /// Read one length-prefixed JSON frame from `stream`.
    ///
    /// A declared length above `max_len` fails before anything is allocated.
    pub(crate) async fn read_frame<T: DeserializeOwned>(
        stream: &mut UnixStream,
        max_len: u32,
    ) -> Result<T> {
        let mut len_buf = [0u8; 4];
        stream
            .read_exact(&mut len_buf)
            .await
            .context("read IPC frame length")?;
        let len = u32::from_be_bytes(len_buf);
        anyhow::ensure!(
            len <= max_len,
            "IPC frame of {len} bytes exceeds the {max_len}-byte limit"
        );
        let mut body = vec![0u8; len as usize];
        stream
            .read_exact(&mut body)
            .await
            .context("read IPC frame body")?;
        serde_json::from_slice(&body).context("deserialize IPC frame")
    }

    // ── Path helpers ─────────────────────────────────────────────────────────

    /// `.roko/runtime/hub.sock` — the well-known path for the StateHub IPC socket.
    /// When it is too long for a Unix socket, the server binds elsewhere and
    /// names the path in the pointer file `hub.sock.path` (1224).
    pub fn hub_socket_path(workdir: &Path) -> PathBuf {
        roko_fs::RokoLayout::for_project(&workdir)
            .runtime_dir()
            .join("hub.sock")
    }

    /// The longest path `bind` takes for a Unix socket: `sun_path` holds 108
    /// bytes on Linux and 104 on macOS and the BSDs, the closing NUL included.
    const MAX_SOCKET_PATH_BYTES: usize = if cfg!(target_os = "linux") { 107 } else { 103 };

    /// The file beside a socket's home in the workspace that names the path
    /// the socket is bound at instead: `hub.sock.path`, `<pid>.sock.path`.
    pub(crate) fn socket_pointer_path(home: &Path) -> PathBuf {
        let mut pointer = home.as_os_str().to_os_string();
        pointer.push(".path");
        PathBuf::from(pointer)
    }

    /// Where the socket whose home is `home` listens: the path its pointer
    /// file names, when there is one, else `home`.
    pub(crate) fn bound_socket_path(home: &Path) -> PathBuf {
        std::fs::read_to_string(socket_pointer_path(home))
            .ok()
            .map(|path| PathBuf::from(path.trim()))
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| home.to_path_buf())
    }

    /// Bind the Unix socket whose home is `home`, a path in `workdir`, and
    /// make it owner-only (`0600`). A home too long for `sun_path` (a deep
    /// checkout, 1224) is bound under [`short_socket_dir`] instead, and its
    /// pointer file names that path for clients ([`bound_socket_path`]).
    /// Returns the listener and the path it is bound at; the caller removes
    /// that path and the pointer file when it stops.
    pub(crate) fn bind_socket(workdir: &Path, home: &Path) -> Result<(UnixListener, PathBuf)> {
        let pointer = socket_pointer_path(home);
        // A pointer an earlier run left behind.
        let _ = std::fs::remove_file(&pointer);
        let path = if home.as_os_str().len() <= MAX_SOCKET_PATH_BYTES {
            home.to_path_buf()
        } else {
            let name = home
                .file_name()
                .with_context(|| format!("socket path {} has no file name", home.display()))?;
            short_socket_dir(workdir)?.join(name)
        };
        // A socket an earlier run left behind.
        let _ = std::fs::remove_file(&path);
        let listener = match UnixListener::bind(&path) {
            // Another process of this workspace removed the short directory
            // as it stopped ([`remove_bound_socket`]): make it again.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && path != home => {
                short_socket_dir(workdir)?;
                UnixListener::bind(&path)
            }
            bound => bound,
        }
        .with_context(|| format!("bind socket {}", path.display()))?;
        // Owner-only. The token handshake is the check that holds while this
        // chmod has not happened yet, and on platforms that ignore
        // socket-file permissions.
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .with_context(|| format!("chmod 0600 socket {}", path.display()))?;
        }
        if path != home {
            write_owner_only(&pointer, &path.to_string_lossy(), "socket pointer")?;
        }
        Ok((listener, path))
    }

    /// Remove the socket whose home is `home`, bound at `bound`
    /// ([`bind_socket`]), and its pointer file; and, for one bound in a short
    /// directory ([`short_socket_dir`]), that directory once it holds no other
    /// socket of the workspace, so each deep workspace that ever ran leaves
    /// no directory behind in `/tmp`. Best effort: what cannot be removed is
    /// left.
    pub(crate) fn remove_bound_socket(home: &Path, bound: &Path) {
        let _ = std::fs::remove_file(bound);
        let _ = std::fs::remove_file(socket_pointer_path(home));
        if bound != home
            && let Some(dir) = bound.parent()
        {
            // Fails, and leaves it, while another socket is bound there.
            let _ = std::fs::remove_dir(dir);
        }
    }

    /// The directory for the sockets of `workdir` whose homes are too long:
    /// `/tmp/roko-<uid>/<the first 16 hex digits of the SHA-256 of the
    /// canonical workdir>`. Each level is created `0700` and must be this
    /// user's own directory, closed to everyone else, so no other user can
    /// plant a socket there for a client to send its token to.
    fn short_socket_dir(workdir: &Path) -> Result<PathBuf> {
        use sha2::{Digest as _, Sha256};
        use std::os::unix::ffi::OsStrExt as _;

        let canonical = workdir
            .canonicalize()
            .with_context(|| format!("resolve {}", workdir.display()))?;
        let digest = format!("{:x}", Sha256::digest(canonical.as_os_str().as_bytes()));
        let uid = rustix::process::geteuid().as_raw();
        let user = Path::new("/tmp").join(format!("roko-{uid}"));
        let dir = user.join(&digest[..16]);
        private_dir(&user)?;
        private_dir(&dir)?;
        Ok(dir)
    }

    /// Create `dir` with mode `0700` unless it exists, then check that it is
    /// a directory, not a link, that this user owns and no one else can open.
    fn private_dir(dir: &Path) -> Result<()> {
        use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};

        if let Err(error) = std::fs::DirBuilder::new().mode(0o700).create(dir)
            && error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(error).with_context(|| format!("create {}", dir.display()));
        }
        let meta =
            std::fs::symlink_metadata(dir).with_context(|| format!("inspect {}", dir.display()))?;
        // No permission bits for the group or for others.
        let shared_bits = meta.mode() & 0o077;
        anyhow::ensure!(
            meta.is_dir() && meta.uid() == rustix::process::geteuid().as_raw() && shared_bits == 0,
            "{} is not a private directory of this user",
            dir.display()
        );
        Ok(())
    }

    /// `.roko/runtime/hub.token` — the per-run token a client must present
    /// before the server sends it anything.
    pub fn hub_token_path(workdir: &Path) -> PathBuf {
        roko_fs::RokoLayout::for_project(&workdir)
            .runtime_dir()
            .join("hub.token")
    }

    // ── Token ────────────────────────────────────────────────────────────────

    /// A fresh random token: two v4 UUIDs, as the serve launch token uses.
    pub(crate) fn mint_hub_token() -> String {
        format!(
            "{}{}",
            uuid::Uuid::new_v4().as_simple(),
            uuid::Uuid::new_v4().as_simple()
        )
    }

    /// Write `token` to `path`, readable and writable only by its owner.
    ///
    /// The file is created with mode `0600` under a temporary name and then
    /// renamed into place, so it is never wider than `0600`, even briefly.
    pub(crate) fn write_hub_token(path: &Path, token: &str) -> Result<()> {
        write_owner_only(path, token, "hub token")
    }

    /// Write `contents` to `path` as [`write_hub_token`] writes a token;
    /// `what` names the file in errors.
    fn write_owner_only(path: &Path, contents: &str, what: &str) -> Result<()> {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;

        let mut tmp = path.as_os_str().to_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        // A leftover from a crashed start; `create_new` below refuses to
        // reuse it (or to follow a link planted in its place).
        let _ = std::fs::remove_file(&tmp);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .with_context(|| format!("create {what} {}", tmp.display()))?;
        file.write_all(contents.as_bytes())
            .with_context(|| format!("write {what} {}", tmp.display()))?;
        drop(file);
        std::fs::rename(&tmp, path)
            .with_context(|| format!("install {what} {}", path.display()))?;
        Ok(())
    }

    /// Compare two tokens without stopping at the first differing byte.
    pub(crate) fn tokens_match(presented: &str, expected: &str) -> bool {
        let (presented, expected) = (presented.as_bytes(), expected.as_bytes());
        if presented.len() != expected.len() {
            return false;
        }
        let diff = presented
            .iter()
            .zip(expected)
            .fold(0u8, |diff, (lhs, rhs)| diff | (lhs ^ rhs));
        std::hint::black_box(diff) == 0
    }

    /// Read the client's hello and check the token it carries.
    ///
    /// Fails when no hello arrives within [`HELLO_TIMEOUT`], when the frame
    /// is oversized or malformed, and when the token does not match.
    async fn authenticate_client(stream: &mut UnixStream, expected: &str) -> Result<()> {
        let read = read_frame::<HubIpcHello>(stream, MAX_HELLO_FRAME_BYTES);
        let hello = tokio::time::timeout(HELLO_TIMEOUT, read)
            .await
            .context("no hub token within the handshake timeout")?
            .context("read hub hello")?;
        anyhow::ensure!(
            tokens_match(&hello.token, expected),
            "hub token does not match"
        );
        Ok(())
    }

    // ── Server ────────────────────────────────────────────────────────────────

    /// Start the StateHub IPC server.
    ///
    /// Writes a fresh token to `.roko/runtime/hub.token`, binds
    /// `.roko/runtime/hub.sock` (or, under a deep checkout, the path
    /// `hub.sock.path` names), and accepts connections. A client that
    /// presents the token gets the current snapshot once, then live
    /// `DashboardEvent`s until the connection is closed or `shutdown` is
    /// cancelled; any other client is disconnected (see the module docs).
    ///
    /// Returns a `JoinHandle` for the accept loop.  The socket and the token
    /// file are removed when the task exits (either via shutdown or accept
    /// error).
    pub fn start_hub_ipc_server(
        hub: SharedStateHub,
        workdir: &Path,
        shutdown: CancellationToken,
    ) -> Result<JoinHandle<()>> {
        let socket_path = hub_socket_path(workdir);
        let token_path = hub_token_path(workdir);

        // Ensure the parent directory exists.
        if let Some(parent) = socket_path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
        }

        // Remove a stale socket from a previous run.
        if socket_path.exists() {
            std::fs::remove_file(&socket_path)
                .with_context(|| format!("remove stale hub socket {}", socket_path.display()))?;
        }

        // Mint this run's token before binding, so every client that finds the
        // socket also finds the token it has to present.
        let token: Arc<str> = mint_hub_token().into();
        write_hub_token(&token_path, &token)?;

        // Bound owner-only (0600), at the socket's home or, when that is too
        // long for a Unix socket, at the path its pointer file names.
        let (listener, bound_path) = bind_socket(workdir, &socket_path)
            .with_context(|| format!("bind hub socket {}", socket_path.display()))?;

        tracing::debug!(path = %bound_path.display(), "StateHub IPC server bound");

        let handle = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown.cancelled() => {
                        debug!("StateHub IPC server shutdown requested");
                        break;
                    }
                    result = listener.accept() => {
                        let (stream, _peer) = match result {
                            Ok(pair) => pair,
                            Err(err) => {
                                warn!(error = %err, "StateHub IPC accept failed; stopping server");
                                break;
                            }
                        };
                        let hub_clone = hub.clone();
                        let token = Arc::clone(&token);
                        tokio::spawn(async move {
                            let result = handle_hub_connection(stream, hub_clone, &token).await;
                            if let Err(err) = result {
                                debug!(error = %err, "StateHub IPC connection closed");
                            }
                        });
                    }
                }
            }

            // Clean up the socket, pointer and token files on exit.
            remove_bound_socket(&socket_path, &bound_path);
            let _ = tokio::fs::remove_file(&token_path).await;
        });

        Ok(handle)
    }

    /// Handle one accepted IPC connection.
    ///
    /// Checks the client's hub token, then sends a `snapshot` frame and
    /// streams `event` frames until the connection is dropped or the hub's
    /// broadcast channel lags. A client that fails the check is dropped
    /// before anything is sent to it.
    async fn handle_hub_connection(
        mut stream: UnixStream,
        hub: SharedStateHub,
        token: &str,
    ) -> Result<()> {
        if let Err(err) = authenticate_client(&mut stream, token).await {
            warn!(error = %err, "StateHub IPC client rejected");
            return Ok(());
        }

        // Atomically capture snapshot + subscribe to live events in one lock
        // cycle so no event can slip between snapshot and subscription.
        let subscription = hub.subscribe_events_from(hub.cursor_snapshot().next_seq);
        let snapshot = subscription.cursor.snapshot.clone();
        let mut live_rx = subscription.live;

        // Send the snapshot first.
        write_frame(&mut stream, &HubIpcMessage::Snapshot(Box::new(snapshot)))
            .await
            .context("send snapshot frame")?;

        // Replay any ring-buffered events the client missed between the
        // snapshot and now (typically zero for a fresh connection).
        for envelope in subscription.replay {
            write_frame(
                &mut stream,
                &HubIpcMessage::Event(Box::new(envelope.payload)),
            )
            .await
            .context("send replay event frame")?;
        }

        // Stream live events.
        loop {
            match live_rx.recv().await {
                Ok(envelope) => {
                    let event = HubIpcMessage::Event(Box::new(envelope.payload));
                    if let Err(err) = write_frame(&mut stream, &event).await {
                        // Broken pipe / client disconnected — log at debug, not warn.
                        debug!(error = %err, "StateHub IPC stream write failed; closing connection");
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    // The client is too slow; the ring buffer wrapped.
                    // Re-snapshot to restore coherence and continue.
                    warn!(
                        skipped = n,
                        "StateHub IPC client lagged; re-sending snapshot"
                    );
                    let snapshot = hub.current_snapshot();
                    if let Err(err) =
                        write_frame(&mut stream, &HubIpcMessage::Snapshot(Box::new(snapshot))).await
                    {
                        debug!(error = %err, "StateHub IPC re-snapshot write failed; closing connection");
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    // Hub has been dropped; plan run ended.
                    debug!("StateHub IPC broadcast channel closed; closing connection");
                    break;
                }
            }
        }

        Ok(())
    }

    // ── Client ────────────────────────────────────────────────────────────────

    /// Attempt to connect to a live StateHub IPC server.
    ///
    /// If `.roko/runtime/hub.sock` (or the path `hub.sock.path` names, 1224)
    /// exists and is connectable, presents the token from
    /// `.roko/runtime/hub.token` and returns a [`SharedStateHub`]
    /// pre-seeded with the full current snapshot and wired to stream live
    /// events from the remote hub into its in-process event bus.
    ///
    /// Returns `None` when no socket exists, the token file cannot be read,
    /// the connection is refused or rejected, or any protocol error occurs.
    /// The caller should fall back to file polling.
    pub async fn try_connect_hub_ipc(workdir: &Path) -> Option<SharedStateHub> {
        let socket_path = bound_socket_path(&hub_socket_path(workdir));
        if !socket_path.exists() {
            return None;
        }

        match connect_hub_ipc(socket_path, hub_token_path(workdir)).await {
            Ok(hub) => Some(hub),
            Err(err) => {
                debug!(error = %err, "StateHub IPC connect failed; falling back to file polling");
                None
            }
        }
    }

    async fn connect_hub_ipc(socket_path: PathBuf, token_path: PathBuf) -> Result<SharedStateHub> {
        let token = tokio::fs::read_to_string(&token_path)
            .await
            .with_context(|| format!("read hub token {}", token_path.display()))?;
        let token = token.trim().to_string();

        let mut stream = UnixStream::connect(&socket_path)
            .await
            .with_context(|| format!("connect hub socket {}", socket_path.display()))?;

        write_frame(&mut stream, &HubIpcHello { token })
            .await
            .context("send hub token")?;

        // Read the first frame — must be a snapshot. The server rejects a
        // wrong token by closing the connection, which fails this read.
        let first: HubIpcMessage = read_frame(&mut stream, u32::MAX)
            .await
            .context("read initial snapshot frame")?;

        let initial_snapshot = match first {
            HubIpcMessage::Snapshot(snap) => *snap,
            HubIpcMessage::Event(_) => {
                anyhow::bail!("expected snapshot frame, got event frame");
            }
        };

        // Build an in-process hub and seed it with the snapshot from the server.
        let hub = SharedStateHub::new_in_process();
        hub.apply_snapshot(initial_snapshot);

        // Spawn a background task that reads frames and publishes them into
        // the local hub so TUI consumers see live updates.
        let hub_clone = Arc::new(hub.clone());
        tokio::spawn(async move {
            loop {
                match read_frame::<HubIpcMessage>(&mut stream, u32::MAX).await {
                    Ok(HubIpcMessage::Event(event)) => {
                        hub_clone.sender().publish(*event);
                    }
                    Ok(HubIpcMessage::Snapshot(snap)) => {
                        // Server sent a re-snapshot (client lagged).
                        hub_clone.apply_snapshot(*snap);
                    }
                    Err(err) => {
                        debug!(error = %err, "StateHub IPC reader stream ended");
                        break;
                    }
                }
            }
        });

        Ok(hub)
    }
}

// ── Public surface (unix-only) ───────────────────────────────────────────────

#[cfg(unix)]
pub use unix::{hub_socket_path, hub_token_path, start_hub_ipc_server, try_connect_hub_ipc};
// The frames and the token handshake of the `roko inject` socket (gap-f118b3).
#[cfg(unix)]
pub(crate) use unix::{mint_hub_token, read_frame, tokens_match, write_frame, write_hub_token};
// Sockets whose homes are too long for `sun_path` (1224).
#[cfg(unix)]
pub(crate) use unix::{bind_socket, bound_socket_path, remove_bound_socket, socket_pointer_path};

/// On non-Unix targets there is no socket support; the client always returns
/// `None` (file-polling fallback) and the server is a no-op.
#[cfg(not(unix))]
pub mod stubs {
    use std::path::Path;

    use crate::state_hub::SharedStateHub;

    pub async fn try_connect_hub_ipc(_workdir: &Path) -> Option<SharedStateHub> {
        None
    }
}

#[cfg(not(unix))]
pub use stubs::try_connect_hub_ipc;

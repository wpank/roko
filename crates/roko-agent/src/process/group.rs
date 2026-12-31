//! Process-group primitives: set process group, collect descendants, signal groups.
//!
//! On Unix, child agents are placed in their own process group via `setpgid(0,0)`
//! so that an entire agent tree (agent + MCP servers + subshells) can be signaled
//! atomically with a single negative-PID `kill()`.
//!
//! Non-Unix targets provide no-op stubs.

use tokio::process::{Child, Command};

/// Verify that this process can create a child whose descendants are prevented
/// by the kernel. Privileged identities are rejected because they can bypass
/// `RLIMIT_NPROC`.
#[allow(unsafe_code)]
pub fn validate_no_descendant_context() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        // SAFETY: these libc calls have no preconditions.
        let real_uid = unsafe { libc::getuid() };
        // SAFETY: these libc calls have no preconditions.
        let effective_uid = unsafe { libc::geteuid() };
        if real_uid == 0 || effective_uid == 0 || real_uid != effective_uid {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "no-descendant process containment requires an unprivileged matching identity",
            ));
        }
        #[cfg(target_os = "linux")]
        {
            let status = std::fs::read_to_string("/proc/self/status")?;
            for field in ["CapPrm:", "CapEff:", "CapAmb:"] {
                let value = status
                    .lines()
                    .find_map(|line| line.strip_prefix(field))
                    .ok_or_else(|| std::io::Error::other("cannot prove Linux capability state"))?
                    .trim();
                if u64::from_str_radix(value, 16)
                    .map_err(|_| std::io::Error::other("invalid Linux capability state"))?
                    != 0
                {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "no-descendant process containment rejects Linux capabilities",
                    ));
                }
            }
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "no-descendant process containment requires Unix",
        ))
    }
}

/// Configure a direct child so it cannot create descendants.
#[allow(unsafe_code)]
pub fn configure_no_descendant_process(cmd: &mut Command) -> std::io::Result<()> {
    validate_no_descendant_context()?;
    #[cfg(unix)]
    // SAFETY: the post-fork closure uses only async-signal-safe libc calls.
    unsafe {
        cmd.pre_exec(|| {
            #[cfg(target_os = "linux")]
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let limit = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            if libc::setrlimit(libc::RLIMIT_NPROC, &raw const limit) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(())
}

/// Configure a [`Command`] to spawn its child in a new process group.
///
/// On Unix this installs a `pre_exec` hook calling `libc::setpgid(0, 0)`.
/// On other platforms this is a no-op.
#[cfg(unix)]
#[allow(unsafe_code)]
pub fn set_process_group(cmd: &mut Command) {
    // SAFETY: `setpgid(0, 0)` is async-signal-safe and only touches the child's
    // process group before `exec`. No shared state is accessed.
    unsafe {
        cmd.pre_exec(|| {
            libc::setpgid(0, 0);
            Ok(())
        });
    }
}

/// No-op on non-Unix platforms.
#[cfg(not(unix))]
pub fn set_process_group(_cmd: &mut Command) {}

/// Configure a [`std::process::Command`] to start its child in a new session
/// (`setsid`), with no controlling terminal and its own process group, so the
/// child outlives the process that started it: neither that process's exit
/// nor a closed terminal stops it. The one detach of roko's long-lived
/// children (`roko serve --detach`, `roko daemon start`, the openclaw
/// gateway); a `tokio::process::Command` passes `as_std_mut()`.
///
/// On other platforms this is a no-op.
#[cfg(unix)]
#[allow(unsafe_code)]
pub fn detach_into_new_session(cmd: &mut std::process::Command) {
    use std::os::unix::process::CommandExt as _;
    // SAFETY: `setsid()` is async-signal-safe and only changes the child's own
    // session before `exec`. No shared state is accessed.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// No-op on non-Unix platforms.
#[cfg(not(unix))]
pub fn detach_into_new_session(_cmd: &mut std::process::Command) {}

/// Breadth-first collection of all descendant PIDs rooted at `root_pid`.
///
/// Uses `pgrep -P <pid>` at each level. Returns PIDs in breadth-first order
/// (immediate children first, then grandchildren, etc.). The walk is capped at
/// depth 8 to prevent infinite loops from circular reparenting.
#[cfg(unix)]
pub fn collect_descendants(root_pid: u32) -> Vec<u32> {
    let mut descendants = Vec::new();
    let mut queue = vec![root_pid];
    let mut depth = 0;

    while !queue.is_empty() && depth < 8 {
        depth += 1;
        let mut next_queue = Vec::new();

        for parent in &queue {
            if let Ok(output) = std::process::Command::new("pgrep")
                .args(["-P", &parent.to_string()])
                .output()
                && output.status.success()
            {
                for line in String::from_utf8_lossy(&output.stdout).lines() {
                    if let Ok(pid) = line.trim().parse::<u32>() {
                        descendants.push(pid);
                        next_queue.push(pid);
                    }
                }
            }
        }
        queue = next_queue;
    }
    descendants
}

/// No-op on non-Unix platforms — returns an empty vec.
#[cfg(not(unix))]
pub fn collect_descendants(_root_pid: u32) -> Vec<u32> {
    Vec::new()
}

/// Signal the entire process group rooted at `child`, plus any descendants that
/// escaped into their own process groups.
///
/// Strategy:
/// 1. **Snapshot** all descendant PIDs *before* signaling (the tree is intact while
///    the parent is alive).
/// 2. **Signal the process group** (negative PID) — covers children that stayed in-group.
/// 3. **Signal each descendant individually** — covers processes that called
///    `setpgid(0,0)` and left the group (e.g. codex zsh shells).
///
/// Returns the list of descendant PIDs that were signaled (caller may want to
/// register them for the reaper).
#[cfg(unix)]
#[allow(unsafe_code, clippy::cast_possible_wrap, clippy::cast_sign_loss)]
pub fn kill_process_group(child: &Child, signal: i32) -> Vec<u32> {
    let Some(pid) = child.id() else {
        return Vec::new();
    };

    // Step 1: snapshot descendants before killing anything.
    let descendants = collect_descendants(pid);

    // Step 2: signal the process group.
    // SAFETY: `libc::kill` with negative PID is standard POSIX signal delivery.
    unsafe {
        libc::kill(-(pid as i32), signal);
    }

    // Step 3: signal each descendant individually.
    for dpid in &descendants {
        unsafe {
            libc::kill(*dpid as i32, signal);
        }
    }

    if !descendants.is_empty() {
        tracing::debug!(
            pid,
            descendant_count = descendants.len(),
            "kill_process_group: signaled {} descendants",
            descendants.len()
        );
    }

    descendants
}

/// No-op on non-Unix platforms.
#[cfg(not(unix))]
pub fn kill_process_group(_child: &Child, _signal: i32) -> Vec<u32> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A process with no children, and a PID no process holds, have no
    /// descendants.
    #[cfg(unix)]
    #[tokio::test]
    async fn collect_descendants_no_children() {
        assert!(collect_descendants(u32::MAX - 1).is_empty());
        let mut childless = Command::new("sleep")
            .arg("30")
            .kill_on_drop(true)
            .spawn()
            .expect("spawn sleep");
        let pid = childless.id().expect("a running child has a pid");
        assert_eq!(collect_descendants(pid), Vec::<u32>::new());
        childless.kill().await.expect("kill sleep");
    }

    /// A child spawned after [`set_process_group`] leads a process group of
    /// its own, which a negative-PID signal reaches whole.
    #[cfg(unix)]
    #[tokio::test]
    #[allow(unsafe_code)]
    async fn set_process_group_makes_the_child_a_group_leader() {
        let mut cmd = Command::new("sleep");
        cmd.arg("30").kill_on_drop(true);
        set_process_group(&mut cmd);
        let mut child = cmd.spawn().expect("spawn sleep");
        let pid = child.id().expect("a running child has a pid") as i32;
        // SAFETY: getpgid reads the process group of a child this test owns.
        let group = unsafe { libc::getpgid(pid) };
        assert_eq!(group, pid, "the child leads its own process group");
        child.kill().await.expect("kill sleep");
    }

    /// A child that was already waited on has no PID, and signalling its
    /// group signals nothing.
    #[cfg(unix)]
    #[tokio::test]
    async fn kill_process_group_with_no_child_pid() {
        let mut child = Command::new("true").spawn().expect("spawn true");
        child.wait().await.expect("wait for true");
        assert_eq!(child.id(), None);
        assert_eq!(kill_process_group(&child, libc::SIGKILL), Vec::<u32>::new());
    }
}

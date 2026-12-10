//! Who may write the repository the worktree manager changes.
//!
//! Before it creates or removes a linked worktree, the manager binds the
//! repository root, its `.git` entry and the Git common directory by inode and
//! holds them open (`creation_journal`), and Git then works from the
//! repository's own metadata (`config`, `HEAD`, refs, `worktrees/`). An account
//! that could write one of those entries could swap it between that check and
//! Git's use of it, or plant configuration that runs its code as this user. So
//! each entry must be owned by the effective user, must not be a symbolic link
//! (callers open them with `O_NOFOLLOW`), and must be writable by no other
//! account: [`check_repository_entry`] is that one check.
//!
//! Group write is the mode bit a single-user repository commonly carries:
//! under umask 002, Debian's and Ubuntu's default for a user who has a group of
//! their own, `git init`, `git clone` and `mkdir` make directories `0775` and
//! files `0664`. Write through a group whose only member is the user grants
//! nothing the owner bit does not, so group write is accepted when the entry's
//! group is private to the user ([`group_access`]) and refused otherwise, as
//! world write and another owner always are. A refusal names the entry, says
//! why and gives the `chmod` that fixes it: roko never changes the modes of the
//! user's repository itself. roko's own claim and marker directories keep their
//! stricter rule (`0700`, `creation_journal::validate_secure_directory`).

use std::path::Path;

/// The owner, group and mode bits of a repository entry: what decides which
/// accounts can write it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RepositoryEntryAccess {
    pub(super) owner: u32,
    pub(super) group: u32,
    pub(super) mode: u32,
}

/// What the account database says about an entry's group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GroupAccess {
    /// The group's name, when the group database has one.
    pub(super) name: Option<String>,
    /// Whether the group lets no account but the effective user write
    /// through it (see [`group_access`]).
    pub(super) private_to_user: bool,
}

impl RepositoryEntryAccess {
    /// Why an account other than `euid` could write this entry, ending with
    /// the command that stops it, or `None` when none can. `group` is asked
    /// about the entry's group only when the entry is group-writable, so a
    /// repository under umask 022 never reads the account database.
    pub(super) fn refusal(
        self,
        path: &Path,
        euid: u32,
        group: impl FnOnce(u32) -> GroupAccess,
    ) -> Option<String> {
        if self.owner != euid {
            return Some(format!(
                "is owned by uid {}, not by you (uid {euid}); roko changes worktrees only in a \
                 repository you own",
                self.owner
            ));
        }
        let world_writable = self.mode & 0o002 != 0;
        let shared_group = (self.mode & 0o020 != 0)
            .then(|| group(self.group))
            .filter(|access| !access.private_to_user);
        let (who, fix) = match (&shared_group, world_writable) {
            (None, false) => return None,
            (None, true) => ("every account".to_string(), "o-w"),
            (Some(access), false) => (self.group_label(access), "g-w"),
            (Some(access), true) => (
                format!("{} and by every account", self.group_label(access)),
                "go-w",
            ),
        };
        Some(format!(
            "is writable by {who}, so another account could change the repository while roko \
             runs Git in it; remove that access with `chmod {fix} {}`",
            path.display()
        ))
    }

    fn group_label(self, access: &GroupAccess) -> String {
        match &access.name {
            Some(name) => format!(
                "its group {name} (gid {}), which other accounts share",
                self.group
            ),
            None => format!("its group (gid {}), which other accounts share", self.group),
        }
    }
}

/// Refuse a repository directory or identity file that an account other than
/// the effective user could write, with an error that names `label` and
/// `path`, says why and gives the fix. The entry's type is the caller's to
/// check.
pub(super) fn check_repository_entry(
    stat: &rustix::fs::Stat,
    path: &Path,
    label: &str,
) -> std::io::Result<()> {
    let access = RepositoryEntryAccess {
        owner: stat.st_uid as u32,
        group: stat.st_gid as u32,
        mode: stat.st_mode as u32,
    };
    match access.refusal(
        path,
        rustix::process::geteuid().as_raw(),
        checked_group_access,
    ) {
        None => Ok(()),
        Some(reason) => Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("{label} {} {reason}", path.display()),
        )),
    }
}

#[cfg(not(test))]
fn checked_group_access(gid: u32) -> GroupAccess {
    group_access(gid)
}

/// Tests can stand in a private group through the environment, so the
/// umask-002 test creates a worktree past this check on a host that has
/// none (macOS).
#[cfg(test)]
fn checked_group_access(gid: u32) -> GroupAccess {
    let stand_in = std::env::var("ROKO_TEST_PRIVATE_GID")
        .ok()
        .and_then(|value| value.parse::<u32>().ok());
    if stand_in == Some(gid) {
        return GroupAccess {
            name: None,
            private_to_user: true,
        };
    }
    group_access(gid)
}

/// Whether group `gid` is private to the effective user: the user's primary
/// group, no other account's primary group, and with no member but the user
/// in its member list. That is the user-private group Debian and Ubuntu give
/// each account, through which group write under umask 002 lets no one else
/// in. macOS gives every account the shared `staff` group instead, so there a
/// group-writable repository is refused.
///
/// "No other account" is an approximation: it covers the accounts the
/// password database enumerates (`getpwent`). A host whose accounts come from
/// a network directory that does not enumerate (LDAP, or SSSD with
/// enumeration off) can have accounts it leaves out, and such an account
/// whose primary group is `gid` would go unseen; one listed as a member of
/// the group is still seen (`getgrgid_r`). An account database that cannot be
/// read counts as not private.
pub(super) fn group_access(gid: u32) -> GroupAccess {
    let euid = rustix::process::geteuid().as_raw();
    let group = account_db::group(gid);
    let name = group.as_ref().map(|group| group.name.clone());
    let private_to_user = account_db::user(euid).is_some_and(|user| {
        user.primary_gid == gid
            && group
                .as_ref()
                .is_some_and(|group| group.members.iter().all(|member| *member == user.name))
            && !account_db::another_account_has_primary_group(gid, euid)
    });
    GroupAccess {
        name,
        private_to_user,
    }
}

/// The password and group database lookups [`group_access`] needs, which
/// only libc offers.
mod account_db {
    use std::ffi::CStr;

    /// The fields of a password database entry that [`super::group_access`]
    /// reads.
    pub(super) struct User {
        pub(super) name: String,
        pub(super) primary_gid: u32,
    }

    /// The fields of a group database entry that [`super::group_access`]
    /// reads.
    pub(super) struct Group {
        pub(super) name: String,
        pub(super) members: Vec<String>,
    }

    /// The largest buffer a reentrant lookup is retried with after `ERANGE`.
    const MAX_LOOKUP_BUFFER: usize = 1 << 20;

    /// `getpwent` walks one process-wide cursor, so walks take turns.
    static PASSWORD_WALK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

    /// The password database entry of `uid`, or `None` when it has none or
    /// cannot be read.
    #[allow(unsafe_code)]
    pub(super) fn user(uid: u32) -> Option<User> {
        let mut buffer = vec![0_u8; 1024];
        loop {
            // SAFETY: `passwd` is plain C data, valid zeroed; `buffer` outlives
            // the call and the reads of `entry`'s string fields, which point
            // into it; `result` is written by the call.
            let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
            let mut result: *mut libc::passwd = std::ptr::null_mut();
            let status = unsafe {
                libc::getpwuid_r(
                    uid,
                    &raw mut entry,
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                    &raw mut result,
                )
            };
            if status == libc::ERANGE && buffer.len() < MAX_LOOKUP_BUFFER {
                buffer.resize(buffer.len() * 2, 0);
                continue;
            }
            if status != 0 || result.is_null() || entry.pw_name.is_null() {
                return None;
            }
            // SAFETY: a successful lookup leaves `pw_name` a NUL-terminated
            // string inside `buffer`.
            let name = unsafe { CStr::from_ptr(entry.pw_name) };
            return Some(User {
                name: name.to_string_lossy().into_owned(),
                primary_gid: entry.pw_gid,
            });
        }
    }

    /// The group database entry of `gid`, or `None` when it has none or
    /// cannot be read.
    #[allow(unsafe_code)]
    pub(super) fn group(gid: u32) -> Option<Group> {
        let mut buffer = vec![0_u8; 1024];
        loop {
            // SAFETY: as in `user`; `gr_mem` is a NULL-terminated array of
            // NUL-terminated strings inside `buffer`.
            let mut entry: libc::group = unsafe { std::mem::zeroed() };
            let mut result: *mut libc::group = std::ptr::null_mut();
            let status = unsafe {
                libc::getgrgid_r(
                    gid,
                    &raw mut entry,
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                    &raw mut result,
                )
            };
            if status == libc::ERANGE && buffer.len() < MAX_LOOKUP_BUFFER {
                buffer.resize(buffer.len() * 2, 0);
                continue;
            }
            if status != 0 || result.is_null() || entry.gr_name.is_null() {
                return None;
            }
            let mut members = Vec::new();
            if !entry.gr_mem.is_null() {
                for index in 0.. {
                    // SAFETY: `gr_mem` is NULL-terminated, and every pointer
                    // before the terminator is a NUL-terminated string.
                    let member = unsafe { *entry.gr_mem.add(index) };
                    if member.is_null() {
                        break;
                    }
                    let member = unsafe { CStr::from_ptr(member) };
                    members.push(member.to_string_lossy().into_owned());
                }
            }
            // SAFETY: a successful lookup leaves `gr_name` a NUL-terminated
            // string inside `buffer`.
            let name = unsafe { CStr::from_ptr(entry.gr_name) };
            return Some(Group {
                name: name.to_string_lossy().into_owned(),
                members,
            });
        }
    }

    /// Whether an account other than `uid` has `gid` as its primary group,
    /// among the accounts the password database enumerates.
    #[allow(unsafe_code)]
    pub(super) fn another_account_has_primary_group(gid: u32, uid: u32) -> bool {
        let _turn = PASSWORD_WALK.lock();
        let mut found = false;
        // SAFETY: the walk holds `PASSWORD_WALK`, so no other walk in this
        // process moves the cursor; each entry is read before the next call,
        // which may overwrite it.
        unsafe {
            libc::setpwent();
            loop {
                let entry = libc::getpwent();
                if entry.is_null() {
                    break;
                }
                if (*entry).pw_gid == gid && (*entry).pw_uid != uid {
                    found = true;
                    break;
                }
            }
            libc::endpwent();
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::path::PathBuf;

    const ME: u32 = 1000;

    fn entry(owner: u32, mode: u32) -> RepositoryEntryAccess {
        RepositoryEntryAccess {
            owner,
            group: 1000,
            mode,
        }
    }

    fn group(private_to_user: bool) -> impl FnOnce(u32) -> GroupAccess {
        move |_| GroupAccess {
            name: Some("users".to_string()),
            private_to_user,
        }
    }

    fn repo() -> PathBuf {
        PathBuf::from("/home/me/repo")
    }

    #[test]
    fn group_write_through_a_private_group_is_accepted() {
        assert_eq!(entry(ME, 0o40775).refusal(&repo(), ME, group(true)), None);
    }

    #[test]
    fn group_write_through_a_shared_group_is_refused_with_its_fix() {
        let refusal = entry(ME, 0o40775)
            .refusal(&repo(), ME, group(false))
            .unwrap();
        assert!(refusal.contains("its group users (gid 1000)"), "{refusal}");
        assert!(refusal.ends_with("`chmod g-w /home/me/repo`"), "{refusal}");
    }

    #[test]
    fn world_write_is_refused_whatever_the_group() {
        let refusal = entry(ME, 0o40757)
            .refusal(&repo(), ME, group(true))
            .unwrap();
        assert!(refusal.contains("every account"), "{refusal}");
        assert!(refusal.ends_with("`chmod o-w /home/me/repo`"), "{refusal}");
        let both = entry(ME, 0o40777)
            .refusal(&repo(), ME, group(false))
            .unwrap();
        assert!(both.ends_with("`chmod go-w /home/me/repo`"), "{both}");
    }

    #[test]
    fn another_owner_is_refused() {
        let refusal = entry(ME + 1, 0o40755)
            .refusal(&repo(), ME, group(true))
            .unwrap();
        assert!(
            refusal.contains("owned by uid 1001, not by you"),
            "{refusal}"
        );
    }

    #[test]
    fn an_entry_without_group_write_never_reads_the_group_database() {
        let asked = Cell::new(false);
        let lookup = |_| {
            asked.set(true);
            GroupAccess {
                name: None,
                private_to_user: false,
            }
        };
        assert_eq!(entry(ME, 0o40755).refusal(&repo(), ME, lookup), None);
        assert!(!asked.get());
    }

    #[test]
    fn a_group_that_is_not_the_users_primary_group_is_not_private() {
        let primary =
            account_db::user(rustix::process::geteuid().as_raw()).map(|user| user.primary_gid);
        // gid 0 belongs to root; a group no database lists is unknown.
        for gid in [0_u32, 0x7fff_fff0] {
            if Some(gid) != primary {
                assert!(!group_access(gid).private_to_user, "gid {gid}");
            }
        }
    }
}

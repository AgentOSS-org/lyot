//! Decide whether other accounts can write to a group-writable directory.

use rustix::{
    fd::OwnedFd,
    fs::{self, Stat},
    io::Errno,
    process::geteuid,
};

// Many distributions give each user a group of their own and umask 002, so a
// plain mkdir makes ~/.local/share group-writable without sharing it. The
// installer applies the same rule to its binary directory.
pub(super) fn shared(dir: &OwnedFd, meta: &Stat) -> bool {
    let mode = meta.st_mode;
    if mode & 0o022 == 0 || mode & 0o1000 != 0 {
        return false;
    }
    mode & 0o002 != 0 || has_acl(dir) || !private_group(meta.st_gid)
}

// With an access list, the group bits show the most that any listed account
// may do. They no longer describe the group alone.
fn has_acl(dir: &OwnedFd) -> bool {
    let mut size_only = [0_u8; 0];
    !matches!(
        fs::fgetxattr(dir, "system.posix_acl_access", &mut size_only[..]),
        Err(Errno::NODATA | Errno::NOTSUP)
    )
}

fn private_group(gid: u32) -> bool {
    let read = |path| std::fs::read_to_string(path).ok();
    let (Some(users), Some(groups)) = (read("/etc/passwd"), read("/etc/group")) else {
        return false;
    };
    only_member(geteuid().as_raw(), gid, &users, &groups).unwrap_or(false)
}

// None means a line could not be read, such as a directory service entry. The
// caller must then assume that the group has other members.
fn only_member(uid: u32, gid: u32, users: &str, groups: &str) -> Option<bool> {
    let users: Vec<(&str, u32, u32)> = rows::<7>(users)
        .map(|row| {
            let [name, _, user, group, ..] = row?;
            Some((name, user.parse().ok()?, group.parse().ok()?))
        })
        .collect::<Option<_>>()?;
    let groups: Vec<(&str, u32, &str)> = rows::<4>(groups)
        .map(|row| {
            let [name, _, id, members] = row?;
            Some((name, id.parse().ok()?, members))
        })
        .collect::<Option<_>>()?;
    let (me, _, primary) = *users.iter().find(|user| user.1 == uid)?;
    let mut same = groups.iter().filter(|group| group.1 == gid).peekable();
    Some(
        primary == gid
            && same.peek().is_some()
            && same.all(|(name, _, members)| {
                *name == me && members.split(',').all(|m| m.is_empty() || m == me)
            })
            && users.iter().all(|user| user.2 != gid || user.0 == me),
    )
}

fn rows<const N: usize>(text: &str) -> impl Iterator<Item = Option<[&str; N]>> {
    text.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| line.split(':').collect::<Vec<_>>().try_into().ok())
}

#[cfg(test)]
mod tests {
    use super::{only_member, shared};
    use rustix::fs::{self, Mode, OFlags};

    const USERS: &str = "root:x:0:0:root:/root:/bin/bash\n# note\n\nana:x:1000:1000:Ana:/home/ana:/bin/sh\nben:x:1001:1001::/home/ben:/bin/sh\n";
    const GROUPS: &str = "root:x:0:\nana:x:1000:\nben:x:1001:\ndev:x:2000:ana\n";

    #[test]
    fn accepts_only_a_group_with_no_other_member() {
        let check = |users: &str, groups: &str| only_member(1000, 1000, users, groups);
        assert_eq!(check(USERS, GROUPS), Some(true));
        let named = GROUPS.replace("ana:x:1000:", "ana:x:1000:ana");
        assert_eq!(check(USERS, &named), Some(true));
        for groups in [
            GROUPS.replace("ana:x:1000:", "ana:x:1000:ben"),
            GROUPS.replace("ana:x:1000:", "ana:x:1000:ana,ben"),
            GROUPS.replace("ana:x:1000:", "users:x:1000:"),
            GROUPS.replace("ana:x:1000:", "ana:x:1002:"),
            format!("{GROUPS}team:x:1000:\n"),
        ] {
            assert_eq!(check(USERS, &groups), Some(false), "{groups}");
        }
        let joined = USERS.replace("1001:1001", "1001:1000");
        assert_eq!(check(&joined, GROUPS), Some(false));
        // A group the user joined is shared even while it lists nobody else.
        assert_eq!(only_member(1000, 2000, USERS, GROUPS), Some(false));
        assert_eq!(only_member(1000, 0, USERS, GROUPS), Some(false));
    }

    #[test]
    fn unknown_membership_is_never_private() {
        for (users, groups) in [
            (format!("{USERS}+::::::\n"), GROUPS.into()),
            (format!("{USERS}+\n"), GROUPS.into()),
            (USERS.into(), format!("{GROUPS}+:::\n")),
            (USERS.into(), format!("{GROUPS}ana:x\n")),
            (USERS.replace(":1000:", ":9:"), GROUPS.into()),
            (String::new(), String::new()),
        ] {
            assert_eq!(only_member(1000, 1000, &users, &groups), None);
        }
    }

    #[test]
    fn a_directory_is_shared_when_others_may_write_to_it() {
        let dir = tempfile::tempdir().expect("folder");
        let open = fs::open(dir.path(), OFlags::RDONLY, Mode::empty()).expect("open");
        let mut meta = fs::fstat(&open).expect("stat");
        // No group has this number, so nobody can say who its members are.
        meta.st_gid = u32::MAX;
        for (mode, expected) in [
            (0o700, false),
            (0o755, false),
            (0o720, true),
            (0o770, true),
            (0o702, true),
            (0o777, true),
            // Others may add files here, but not replace those of the user.
            (0o1777, false),
            (0o1770, false),
        ] {
            meta.st_mode = 0o040_000 | mode;
            assert_eq!(shared(&open, &meta), expected, "{mode:o}");
        }
    }

    // The suite for this needs setfacl, which many computers do not have.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_access_list_makes_a_private_group_shared() {
        use rustix::{fs::XattrFlags, io::Errno};
        let dir = tempfile::tempdir().expect("folder");
        let open = fs::open(dir.path(), OFlags::RDONLY, Mode::empty()).expect("open");
        assert!(!super::has_acl(&open));
        // Version 2, then tag, rights and account number of each entry: the
        // owner, account 65533, the group, the mask and everybody else.
        let mut list = 2_u32.to_le_bytes().to_vec();
        for (tag, rights, id) in [
            (0x01_u16, 7_u16, u32::MAX),
            (0x02, 7, 65533),
            (0x04, 0, u32::MAX),
            (0x10, 7, u32::MAX),
            (0x20, 0, u32::MAX),
        ] {
            list.extend(tag.to_le_bytes());
            list.extend(rights.to_le_bytes());
            list.extend(id.to_le_bytes());
        }
        let name = "system.posix_acl_access";
        match fs::fsetxattr(&open, name, &list, XattrFlags::empty()) {
            // This file system has no access lists.
            Err(Errno::NOTSUP) => return,
            result => result.expect("access list"),
        }
        assert!(super::has_acl(&open));
        assert!(shared(&open, &fs::fstat(&open).expect("stat")));
    }
}

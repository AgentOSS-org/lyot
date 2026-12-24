//! Read and write security descriptors: who owns a file, and which accounts
//! its access list names. The layout is the self-relative form in the Windows
//! data types reference (MS-DTYP 2.4).

// Administrators and the system account can open any file on the computer, as
// root can on Linux. Naming them in a list gives them nothing new.
const SYSTEM: &[u8] = &[1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
const ADMINISTRATORS: &[u8] = &[1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 32, 2, 0, 0];
// These two stand for the owner, which `private` checks on its own.
const CREATOR_OWNER: &[u8] = &[1, 1, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0];
const OWNER_RIGHTS: &[u8] = &[1, 1, 0, 0, 0, 0, 0, 3, 4, 0, 0, 0];

const HAS_LIST: u16 = 0x0004;
const PROTECTED: u16 = 0x1000;
const SELF_RELATIVE: u16 = 0x8000;
const ALLOW: u8 = 0;
const DENY: u8 = 1;
const INHERIT: u8 = 0x03;
const FULL_CONTROL: u32 = 0x001F_01FF;

fn word(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}

fn long(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

/// The account identifier that starts at this offset.
pub(crate) fn account(data: &[u8], at: usize) -> Option<&[u8]> {
    let count = usize::from(*data.get(at.checked_add(1)?)?);
    let id = data.get(at..at.checked_add(8 + 4 * count)?)?;
    (id[0] == 1 && count <= 15).then_some(id)
}

/// Whether this account owns the object and no other account can open it.
/// Anything unreadable or unfamiliar counts as shared.
pub(crate) fn private(descriptor: &[u8], me: &[u8]) -> bool {
    check(descriptor, me).unwrap_or(false)
}

fn check(data: &[u8], me: &[u8]) -> Option<bool> {
    let owner = account(data, usize::try_from(long(data, 4)?).ok()?)?;
    if ![me, SYSTEM, ADMINISTRATORS].contains(&owner) {
        return Some(false);
    }
    // Without a list, Windows lets every account in.
    let list = usize::try_from(long(data, 16)?).ok()?;
    if word(data, 2)? & HAS_LIST == 0 || list == 0 {
        return Some(false);
    }
    let size = usize::from(word(data, list.checked_add(2)?)?);
    let count = word(data, list.checked_add(4)?)?;
    let list = data.get(list..list.checked_add(size)?)?;
    let mut at = 8;
    for _ in 0..count {
        let size = usize::from(word(list, at + 2)?);
        let entry = list.get(at..at + size)?;
        match *entry.first()? {
            ALLOW => {
                let who = account(entry, 8)?;
                if ![me, SYSTEM, ADMINISTRATORS, CREATOR_OWNER, OWNER_RIGHTS].contains(&who) {
                    return Some(false);
                }
            }
            DENY => (),
            _ => return Some(false),
        }
        at += size;
    }
    Some(true)
}

/// A descriptor that admits this account, administrators and the system, and
/// ignores the list of the parent folder. Files created inside inherit it.
pub(crate) fn only(me: &[u8]) -> Vec<u8> {
    let mut entries = Vec::new();
    for who in [me, SYSTEM, ADMINISTRATORS] {
        entries.extend([ALLOW, INHERIT]);
        entries.extend(size(8 + who.len()));
        entries.extend(FULL_CONTROL.to_le_bytes());
        entries.extend(who);
    }
    let mut data = vec![1, 0];
    data.extend((HAS_LIST | PROTECTED | SELF_RELATIVE).to_le_bytes());
    // The owner, group and audit list stay at the Windows defaults.
    for offset in [0_u32, 0, 0, 20] {
        data.extend(offset.to_le_bytes());
    }
    data.extend([2, 0]);
    data.extend(size(8 + entries.len()));
    data.extend([3, 0, 0, 0]);
    data.extend(entries);
    data
}

// An account identifier has at most 68 bytes, so every size here fits.
fn size(n: usize) -> [u8; 2] {
    u16::try_from(n).unwrap_or(u16::MAX).to_le_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &[u8] = &[
        1, 5, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 233, 3, 0, 0,
    ];
    const EVERYONE: &[u8] = &[1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0];

    fn owned(owner: &[u8], entries: &[(u8, &[u8])]) -> Vec<u8> {
        let mut list = Vec::new();
        for (kind, who) in entries {
            list.extend([*kind, 0]);
            list.extend(size(8 + who.len()));
            list.extend([1, 0, 0, 0]);
            list.extend(*who);
        }
        let mut data = vec![1, 0, 4, 128];
        let end = u32::try_from(20 + 8 + list.len()).unwrap_or_default();
        for offset in [end, 0, 0, 20] {
            data.extend(offset.to_le_bytes());
        }
        data.extend([2, 0]);
        data.extend(size(8 + list.len()));
        data.extend(size(entries.len()));
        data.extend([0, 0]);
        data.extend(list);
        data.extend(owner);
        data
    }

    #[test]
    fn only_this_account_and_administrators_may_be_listed() {
        let usual = [(ALLOW, SYSTEM), (ALLOW, ADMINISTRATORS), (ALLOW, ME)];
        for owner in [ME, ADMINISTRATORS, SYSTEM] {
            assert!(private(&owned(owner, &usual), ME));
        }
        assert!(private(&owned(ME, &[]), ME));
        assert!(private(&owned(ME, &[(ALLOW, CREATOR_OWNER)]), ME));
        assert!(private(&owned(ME, &[(DENY, EVERYONE), (ALLOW, ME)]), ME));
        let mut other = ME.to_vec();
        other[24] ^= 1;
        assert!(!private(&owned(&other, &usual), ME));
        for guest in [EVERYONE, &other] {
            assert!(!private(&owned(ME, &[(ALLOW, ME), (ALLOW, guest)]), ME));
        }
        // An unfamiliar entry could grant access, such as a conditional one.
        assert!(!private(&owned(ME, &[(9, ME)]), ME));
    }

    #[test]
    fn missing_or_damaged_lists_are_shared() {
        let good = owned(ME, &[(ALLOW, ME)]);
        for at in 0..good.len() {
            assert!(!private(&good[..at], ME), "{at}");
        }
        let mut no_list = good.clone();
        no_list[16] = 0;
        assert!(!private(&no_list, ME));
        let mut absent = good.clone();
        absent[2] = 0;
        assert!(!private(&absent, ME));
        for at in [4, 5, 6, 7, 16, 17, 18, 19, 22, 23, 24, 25, 30, 31] {
            let mut bad = good.clone();
            bad[at] = 255;
            assert!(!private(&bad, ME), "{at}");
        }
    }

    #[test]
    fn a_new_folder_admits_only_this_account() {
        let mut data = only(ME);
        assert_eq!(data.len() % 4, 0);
        let owner = u32::try_from(data.len()).unwrap_or_default();
        data[4..8].copy_from_slice(&owner.to_le_bytes());
        data.extend(ME);
        assert!(private(&data, ME));
        assert!(!private(&data, EVERYONE));
    }
}

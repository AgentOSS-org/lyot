#![allow(unsafe_code)]

use crate::access;
use std::{
    fs::File,
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::{null, null_mut},
    sync::OnceLock,
};
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation},
    Security::{
        DACL_SECURITY_INFORMATION, GetKernelObjectSecurity, GetTokenInformation,
        OWNER_SECURITY_INFORMATION, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, GetFileInformationByHandle,
    },
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

const fn size<T>() -> u32 {
    assert!(size_of::<T>() < 4096);
    #[allow(clippy::cast_possible_truncation)]
    {
        size_of::<T>() as u32
    }
}

fn done(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

// Windows wants these structures aligned, so keep them in whole words.
fn bytes(words: &[u64]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_ne_bytes()).collect()
}

/// Ask once for the size and once for the data.
fn read(mut call: impl FnMut(*mut u64, u32, &mut u32) -> i32) -> io::Result<Vec<u64>> {
    let mut data = Vec::new();
    let mut needed = 0;
    for _ in 0..4 {
        let room = u32::try_from(data.len() * 8).map_err(io::Error::other)?;
        match done(call(data.as_mut_ptr(), room, &mut needed)) {
            Ok(()) => return Ok(data),
            Err(e) if e.raw_os_error() == Some(ERROR_INSUFFICIENT_BUFFER.cast_signed()) => {
                data.resize((needed as usize).div_ceil(8), 0);
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::InvalidData.into())
}

/// The identifier of the account that runs this process.
fn me() -> io::Result<&'static [u8]> {
    static ME: OnceLock<Vec<u8>> = OnceLock::new();
    if let Some(me) = ME.get() {
        return Ok(me);
    }
    let mut token: HANDLE = null_mut();
    // SAFETY: The process handle is a constant and `token` is a valid place to
    // write a handle.
    done(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
    // SAFETY: The call above succeeded, so `token` is open and nothing else
    // will close it.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let data = read(|to, room, needed| {
        // SAFETY: `to` points to `room` writable bytes, or `room` is 0.
        unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, to.cast(), room, needed) }
    })?;
    if data.len() * 8 < size_of::<TOKEN_USER>() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // SAFETY: Windows wrote a TOKEN_USER at the start of `data`, which is long
    // enough and aligned to 8 bytes.
    let user = unsafe { data.as_ptr().cast::<TOKEN_USER>().read() };
    // The identifier is in the same buffer. Turn its address into an offset.
    let at = (user.User.Sid as usize).wrapping_sub(data.as_ptr() as usize);
    let id = access::account(&bytes(&data), at)
        .ok_or(io::ErrorKind::InvalidData)?
        .to_vec();
    Ok(ME.get_or_init(|| id))
}

/// Whether only this account, administrators and the system can open a file or
/// folder. The handle needs the right to read permissions.
pub fn private(file: &File) -> io::Result<bool> {
    let wanted = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let data = read(|to, room, needed| {
        // SAFETY: The handle is open while `file` is borrowed, and `to` points
        // to `room` writable bytes, or `room` is 0.
        unsafe { GetKernelObjectSecurity(file.as_raw_handle(), wanted, to.cast(), room, needed) }
    })?;
    Ok(access::private(&bytes(&data), me()?))
}

/// How many names the file has.
pub fn links(file: &File) -> io::Result<u32> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: The handle is open while `file` is borrowed, and `info` is a
    // valid place to write the result.
    done(unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) })?;
    Ok(info.nNumberOfLinks)
}

/// Create a folder that other accounts cannot open, whatever its parent allows.
pub fn create_private_dir(path: &Path) -> io::Result<()> {
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    if name.iter().filter(|c| **c == 0).count() != 1 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut words: Vec<u64> = access::only(me()?)
        .chunks(8)
        .map(|chunk| {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            u64::from_ne_bytes(word)
        })
        .collect();
    let rules = SECURITY_ATTRIBUTES {
        nLength: size::<SECURITY_ATTRIBUTES>(),
        lpSecurityDescriptor: words.as_mut_ptr().cast(),
        bInheritHandle: 0,
    };
    // SAFETY: `name` ends in a zero and has no other. `rules` points to a
    // complete descriptor in `words`. Both outlive the call.
    done(unsafe { CreateDirectoryW(name.as_ptr(), &rules) })
}

/// Keep the input and output of this process from the programs it starts.
/// Whoever reads that output would otherwise wait for those to end too.
pub fn keep_output() -> io::Result<()> {
    let handles = [
        io::stdin().as_raw_handle(),
        io::stdout().as_raw_handle(),
        io::stderr().as_raw_handle(),
    ];
    for handle in handles.into_iter().filter(|h| !h.is_null()) {
        // SAFETY: The handle belongs to this process, which never closes it.
        // The call only changes whether other processes get a copy.
        done(unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) })?;
    }
    Ok(())
}

/// Ties every process started from now on to this one. If this process ends
/// while it holds the job, Windows ends them all.
#[derive(Debug)]
pub struct Job(OwnedHandle);

impl Job {
    /// This process is in the job too, so closing the handle would end it as
    /// well. It therefore stays open for as long as the process runs.
    pub fn hold() -> io::Result<&'static Self> {
        // SAFETY: Both arguments may be null: no special access and no name.
        let job = unsafe { CreateJobObjectW(null(), null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: The call above succeeded, so `job` is open and nothing else
        // will close it.
        let job = Self(unsafe { OwnedHandle::from_raw_handle(job) });
        // SAFETY: Both handles are open. The second is a constant.
        done(unsafe { AssignProcessToJobObject(job.0.as_raw_handle(), GetCurrentProcess()) })?;
        let job: &'static Self = Box::leak(Box::new(job));
        job.limit(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)?;
        Ok(job)
    }

    /// Let processes that are still running outlive this one.
    pub fn release(&self) -> io::Result<()> {
        self.limit(0)
    }

    fn limit(&self, flags: u32) -> io::Result<()> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = flags;
        // SAFETY: The handle is open, and the pointer and size describe
        // `limits`, which outlives the call.
        done(unsafe {
            SetInformationJobObject(
                self.0.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>(),
            )
        })
    }
}

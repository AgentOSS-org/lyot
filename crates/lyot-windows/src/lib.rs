//! The Windows calls Lyot needs that the standard library does not cover.
//! All of Lyot's unsafe code is in `calls.rs`. It only moves bytes in and out
//! of Windows. `access.rs` decides what those bytes mean, in safe code that is
//! tested on every system.

#[cfg(any(windows, test))]
mod access;
#[cfg(windows)]
mod calls;
#[cfg(windows)]
pub use calls::{Job, create_private_dir, keep_output, links, private};

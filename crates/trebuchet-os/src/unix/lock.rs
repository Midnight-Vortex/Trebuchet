//! Advisory `flock` locks: the named mutex and the exclusive open (`FileShare.None`) of .NET on Unix.

use rustix::fs::{FlockOperation, flock};
use std::fs::File;
use std::io;

/// Takes an exclusive lock without waiting; `Ok(false)` when another open file holds one.
pub(crate) fn try_lock_exclusive(file: &File) -> io::Result<bool> {
    match flock(file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(true),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

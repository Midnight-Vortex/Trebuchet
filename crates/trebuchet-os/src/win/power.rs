#![allow(unsafe_code)]
//! `SetThreadExecutionState` of `Trebuchet/Utils/PowerManagement.cs`.

use windows_sys::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};

/// Keeps the system awake (`ES_CONTINUOUS | ES_SYSTEM_REQUIRED`) or lets it sleep again (`ES_CONTINUOUS`). The state
/// belongs to the calling thread.
pub(crate) fn set_awake(awake: bool) -> bool {
    let flags = if awake { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS };
    // SAFETY: plain call with flag constants; 0 means failure.
    unsafe { SetThreadExecutionState(flags) != 0 }
}

//! Keeps Windows from going to standby while servers run: a sleeping host kicks every player and stalls all
//! automation (port of `Trebuchet/Utils/PowerManagement.cs`).

use std::sync::{Mutex, PoisonError};

/// The last state that was set, so that repeated calls with the same value do nothing (`_awake`).
static AWAKE: Mutex<Option<bool>> = Mutex::new(None);

/// `PowerManagement.KeepAwake`: `true` keeps the system awake, `false` allows sleep again. A repeated value does
/// nothing. Windows ties the state to the calling thread: call it from the same thread each time (the launcher tick).
/// Nothing happens outside Windows.
pub fn keep_awake(awake: bool) {
    if !cfg!(windows) {
        return;
    }
    let mut current = AWAKE.lock().unwrap_or_else(PoisonError::into_inner);
    if *current == Some(awake) {
        return;
    }
    #[cfg(windows)]
    if crate::win::power::set_awake(awake) {
        *current = Some(awake);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_awake_can_be_switched_on_and_off() {
        keep_awake(true);
        keep_awake(true);
        keep_awake(false);
        let state = *AWAKE.lock().unwrap();
        assert_eq!(state, if cfg!(windows) { Some(false) } else { None });
    }
}

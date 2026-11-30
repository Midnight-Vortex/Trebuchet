//! Linux fallbacks: processes from `/proc`, signals, nice values, CPU affinity and advisory file locks through the safe
//! wrappers of `rustix`. No unsafe code here.

pub(crate) mod lock;
pub(crate) mod process;

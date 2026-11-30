//! Shared domain model of Trebuchet: game editions, Steam app IDs, file and folder names.
//!
//! Port of `TrebuchetLib/Constants.cs` and `TrebuchetLib/GameEdition.cs`. Names, numbers and
//! paths must stay identical to the C# version: the Rust port reads and writes the same files.

pub mod constants;
pub mod edition;
pub mod paths;
pub mod workshop;

pub use edition::GameEdition;

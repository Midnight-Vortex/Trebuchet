//! Small ports of .NET behaviour the C# data model relies on: `TimeSpan` and `DateTime` in JSON, number parsing,
//! Windows path rules and URI escaping. The Rust port reads and writes the same files, so these follow the .NET rules
//! instead of the Rust ones where they differ.

pub mod datetime;
pub mod number;
pub mod path;
pub mod timespan;
pub mod uri;

pub use timespan::TimeSpan;

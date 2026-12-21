//! The library behind `mcnet`: the network model, file rules and the
//! operations of every command.
//!
//! Nothing in this crate prints or reads from the terminal. Operations
//! return a [`report::Report`] that the caller renders.

#[macro_use]
mod macros;

pub mod env;
pub mod error;
pub mod gitignore;
pub mod jar;
pub mod lock;
pub mod model;
pub mod network;
pub mod ops;
pub mod pattern;
pub mod plan;
pub mod progress;
pub mod report;
pub mod resolve;
pub mod schema;
pub mod secrets;
pub mod source;

pub use error::Error;

/// How mcnet names itself to web services.
pub(crate) const USER_AGENT: &str = concat!("mcnet/", env!("CARGO_PKG_VERSION"));

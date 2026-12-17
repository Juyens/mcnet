//! The library behind `mcnet`: the network model, file rules and the
//! operations of every command.
//!
//! Nothing in this crate prints or reads from the terminal. Operations
//! return a [`report::Report`] that the caller renders.

#[macro_use]
mod macros;

pub mod error;
pub mod model;
pub mod pattern;
pub mod report;
pub mod schema;

pub use error::Error;

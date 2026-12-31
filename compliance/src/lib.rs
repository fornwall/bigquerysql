#![forbid(unsafe_code)]

//! Scores bigquerysql against the corpora of GoogleSQL, with a harness that other tiers use too.

pub mod analyzer;
pub mod corpus;
pub mod feature;
pub mod harness;
pub mod parser;
pub mod reference;

/// What regenerates this crate's ledgers, as their headers and failures name it.
const UPDATE_COMMAND: &str = "cargo run -p bigquerysql-compliance -- --update";

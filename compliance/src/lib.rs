#![forbid(unsafe_code)]

//! Scores smallquery against the corpora GoogleSQL ships with itself.

pub mod analyzer;
pub mod corpus;
pub mod feature;
pub mod harness;
pub mod parser;
pub mod reference;

/// What regenerates this crate's ledgers, as their headers and failures name it.
const UPDATE_COMMAND: &str = "cargo run -p smallquery-compliance -- --update";

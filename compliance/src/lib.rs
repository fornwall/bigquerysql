#![forbid(unsafe_code)]

//! Scores bigquerysql's parser and analyzer against the corpora GoogleSQL ships
//! with itself, and holds the ledger mechanics other tiers score with.

pub mod analyzer;
pub mod corpus;
pub mod evidence;
pub mod feature;
pub mod harness;
pub mod parser;
pub mod reference;

/// What regenerates this crate's ledgers, as their headers and failures name it.
const UPDATE_COMMAND: &str = "cargo run -p bigquerysql-compliance -- --update";

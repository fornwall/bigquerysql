#![forbid(unsafe_code)]

//! Scores smallquery against the corpora GoogleSQL ships with itself.

pub mod analyzer;
pub mod corpus;
pub mod feature;
pub mod harness;
pub mod parser;
pub mod reference;

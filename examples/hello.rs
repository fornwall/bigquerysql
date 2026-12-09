//! Prints the parse tree and the resolved tree of each query, or the error that rejects it.
//!
//! ```sh
//! cargo run --example hello
//! cargo run --example hello -- "SELECT x, label FROM t WHERE x > 0"
//! ```
//!
//! The catalog holds one table, `t(x INT64, label STRING)`.

use bigquerysql::ast::visit::Visitable as _;
use bigquerysql::{
    AnalyzeOptions, Column, REQUIRED_STACK_SIZE, SimpleCatalog, SimpleTable, Type, analyze_parsed,
    parse,
};

fn main() {
    // Parsing and analysis recurse, so they run on a thread with the stack they need.
    std::thread::Builder::new()
        .stack_size(REQUIRED_STACK_SIZE)
        .spawn(run)
        .expect("failed to start analysis thread")
        .join()
        .expect("analysis thread panicked");
}

fn run() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "t",
        vec![
            Column::new("x", Type::Int64),
            Column::new("label", Type::String),
        ],
    ));

    let queries: Vec<String> = if args.is_empty() {
        vec![
            "SELECT 1 + 2 AS answer".into(),
            "SELECT x, label FROM t WHERE x > 0".into(),
        ]
    } else {
        vec![args.join(" ")]
    };

    for sql in queries {
        println!("=== {sql} ===");
        let statement = match parse(&sql) {
            Ok(statement) => statement,
            Err(error) => {
                println!("{}\n", error.caret_string(&sql));
                continue;
            }
        };
        println!("-- parse tree --\n{}", statement.debug_string(&sql));
        // Analyzing the parsed statement spares parsing it again, as `analyze` would.
        match analyze_parsed(&statement, &sql, &catalog, &AnalyzeOptions::default()) {
            Ok(analysis) => {
                println!("-- resolved --\n{}", analysis.statement().debug_string());
                for warning in analysis.deprecation_warnings() {
                    println!("-- deprecation warning --\n{}", warning.caret_string(&sql));
                }
            }
            Err(error) => println!("{}", error.caret_string(&sql)),
        }
        println!();
    }
}

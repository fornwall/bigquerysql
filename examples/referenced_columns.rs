//! Lists the tables and columns a query reads and the columns it returns, by analyzing it
//! against a catalog and walking the resolved tree.
//!
//! ```sh
//! cargo run --example referenced_columns
//! cargo run --example referenced_columns -- "SELECT name FROM customers WHERE id > 10"
//! ```

use bigquerysql::resolved::Statement;
use bigquerysql::resolved::visit::Visitable as _;
use bigquerysql::{Column, REQUIRED_STACK_SIZE, SimpleCatalog, SimpleTable, Type, analyze};

const DEFAULT_QUERY: &str = "\
SELECT c.name, SUM(o.amount) AS total
FROM customers AS c JOIN orders AS o ON o.customer_id = c.id
WHERE c.country = 'SE'
GROUP BY c.name";

fn main() {
    let sql = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    let sql = if sql.is_empty() {
        DEFAULT_QUERY.to_owned()
    } else {
        sql
    };
    // Parsing and analysis recurse, so they run on a thread with the stack they need.
    let outcome = std::thread::Builder::new()
        .stack_size(REQUIRED_STACK_SIZE)
        .spawn(move || report(&sql))
        .expect("failed to start the analysis thread")
        .join()
        .expect("the analysis thread panicked");
    if let Err(rejection) = outcome {
        eprintln!("{rejection}");
        std::process::exit(1);
    }
}

fn report(sql: &str) -> Result<(), String> {
    let catalog = SimpleCatalog::new()
        .with_table(SimpleTable::new(
            "customers",
            vec![
                Column::new("id", Type::Int64),
                Column::new("name", Type::String),
                Column::new("country", Type::String),
            ],
        ))
        .with_table(SimpleTable::new(
            "orders",
            vec![
                Column::new("order_id", Type::Int64),
                Column::new("customer_id", Type::Int64),
                Column::new("amount", Type::Numeric),
                Column::new("created_at", Type::Timestamp),
            ],
        ));

    // An error renders with the offending line and a caret under its position.
    let analysis = analyze(sql, &catalog).map_err(|error| error.caret_string(sql))?;

    // Every table a statement reads appears as a `TableScan` somewhere in its tree. Analysis
    // prunes each scan's `column_list` to the columns the statement uses.
    for node in analysis.statement().descendants() {
        if let Some(scan) = node.base_table() {
            let columns: Vec<String> = scan
                .column_list
                .iter()
                .map(|column| format!("{} {}", column.name, column.ty))
                .collect();
            println!("reads {}: {}", scan.table.name(), columns.join(", "));
        }
    }

    if let Statement::Query(query) = analysis.statement() {
        for output in &query.output_columns {
            println!("returns {} {}", output.name, output.column.ty);
        }
    }
    Ok(())
}

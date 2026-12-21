#[path = "../support/cases.rs"]
mod cases;
#[path = "../support/nestings.rs"]
mod nestings;
#[path = "../support/sink.rs"]
mod sink;
#[path = "../support/stack_budget.rs"]
mod stack_budget;

mod entry_points;
mod errors;
mod expr_predicate;
mod long_chain;
mod nesting;
mod path;
mod set_op;
mod spine;
mod standalone;
mod utf8_boundaries;
mod visit;
mod window;

use bigquerysql::ast::visit::Visitable as _;
use bigquerysql::service::StatementType;
use bigquerysql::{Error, parse, parse_script};
use nestings::parse_as;

fn statement_type(sql: &str) -> Result<String, Error> {
    let script = parse_script(sql)?;
    let [statement] = &script.statements.statements[..] else {
        panic!("one statement");
    };
    let statement_type = statement.kind.statement_type();
    Ok(statement_type.map_or("none", StatementType::as_str).into())
}

#[test]
fn case_files_have_their_recorded_outcomes() {
    cases::assert_case_files("tests/parse", |topic| {
        let topic = topic.to_string();
        move |sql: &str| match topic.as_str() {
            "entry_points" => entry_points::parse_with_all(sql),
            "expression" | "script" | "type" => Ok(parse_as(&topic, sql)?.debug_string(sql)),
            "statement_type" => statement_type(sql),
            _ => Ok(parse(sql)?.debug_string(sql)),
        }
    });
}

#![no_main]

use bigquerysql::ast::visit::Visitable;
use bigquerysql::{parse, parse_expression, parse_script, parse_statements, parse_type};
use libfuzzer_sys::fuzz_target;

fn consume_tree(tree: &impl Visitable, sql: &str) {
    let _ = tree.debug_string(sql);
    let _ = tree.debug_string_without_snippets(sql);

    for node in tree.descendants() {
        let span = node.span();
        assert!(span.start <= span.end, "inverted span {span:?}");
        assert!(span.end <= sql.len(), "out-of-bounds span {span:?}");
        assert!(sql.is_char_boundary(span.start), "span starts within UTF-8");
        assert!(sql.is_char_boundary(span.end), "span ends within UTF-8");
    }
}

fuzz_target!(|sql: &str| {
    match parse(sql) {
        Ok(statement) => consume_tree(&statement, sql),
        Err(error) => _ = error.to_string(),
    }
    match parse_script(sql) {
        Ok(script) => consume_tree(&script, sql),
        Err(error) => _ = error.to_string(),
    }
    match parse_type(sql) {
        Ok(ty) => consume_tree(&ty, sql),
        Err(error) => _ = error.to_string(),
    }
    match parse_expression(sql) {
        Ok(expr) => consume_tree(&expr, sql),
        Err(error) => _ = error.to_string(),
    }

    for result in parse_statements(sql) {
        match result {
            Ok(statement) => consume_tree(&statement, sql),
            Err(error) => _ = error.to_string(),
        }
    }
});

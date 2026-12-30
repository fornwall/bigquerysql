use super::stub_function::{StubFunction, templated_function};
use super::{catalog, resolved};
use bigquerysql::catalog::{CatalogError, Table, UserDefinedFunction};
use bigquerysql::{Catalog, ErrorKind, analyze};
use std::cell::Cell;
use std::sync::Arc;

#[test]
fn a_parenthesized_query_resolves_as_the_query_inside_it() {
    assert_eq!(resolved("((SELECT 1 AS x))"), resolved("SELECT 1 AS x"));
    assert_eq!(
        resolved("SELECT a FROM ((SELECT 1 AS a))"),
        resolved("SELECT a FROM (SELECT 1 AS a)"),
    );
}

#[test]
fn deeply_nested_expression_subqueries_are_bounded_by_the_parser() {
    super::stack_budget::on_the_parser_stack_budget(|| {
        let nested =
            |depth: usize| format!("SELECT {}1{}", "(SELECT ".repeat(depth), ")".repeat(depth));
        assert_eq!(resolved(&nested(19)).matches("SubqueryExpr").count(), 19);
        assert_eq!(
            analyze(&nested(5_000), &catalog())
                .map_err(|error| error.kind())
                .err(),
            Some(ErrorKind::Parse)
        );
    });
}

#[test]
fn a_json_literal_nests_at_most_500_deep_in_a_query() {
    const TOO_DEEP: &str = "Max nesting of 500 has been exceeded while parsing JSON document";
    let deep = |depth: usize| format!("JSON '{}{}'", "[".repeat(depth), "]".repeat(depth));
    let outcome = |sql: &str| {
        analyze(sql, &catalog()).map_or_else(|error| error.to_string(), |_| String::new())
    };
    let literal = deep(501);
    // Measured, 2026-12-22.
    assert_eq!(outcome(&format!("SELECT {}", deep(500))), "");
    for sql in [
        format!("SELECT {literal}"),
        format!("SELECT {literal}, ARRAY_INCLUDES([true], true)"),
        format!("SELECT ARRAY_INCLUDES([{literal} IS NULL], true)"),
        format!("SELECT * EXCEPT (b) FROM (SELECT 1 AS a, {literal} AS b)"),
        format!("WITH a AS (SELECT {literal} AS b) SELECT 1"),
        format!("SELECT 1 AS a, 2 AS a, {literal} AS b"),
        format!("SELECT (SELECT AS STRUCT {literal} AS a).a.b"),
        format!("ASSERT {literal} IS NULL"),
    ] {
        assert_eq!(outcome(&sql), TOO_DEEP, "{}", sql.replace(&literal, "…"));
    }
    for sql in [
        format!("SELECT [{literal}]"),
        format!("SELECT STRUCT({literal})"),
        format!("CREATE VIEW d.v AS SELECT {literal} AS b"),
        format!("CREATE FUNCTION d.f() AS ({literal})"),
        format!("CREATE TABLE d.t (x JSON DEFAULT {literal})"),
    ] {
        assert_eq!(outcome(&sql), "", "{}", sql.replace(&literal, "…"));
    }
    assert_eq!(
        outcome(&format!("SELECT ARRAY_INCLUDES([true], true), {literal}")),
        "Function ARRAY_INCLUDES is not yet implemented."
    );
    assert_eq!(
        outcome(&format!("SELECT {literal}, JSON 'tru'")),
        "Invalid JSON literal: syntax error while parsing value - invalid literal; last read: \
         'tru' at [1:1019]"
    );
}

/// Resolving a clause twice, as GoogleSQL does with some, would double the work with each level.
#[test]
fn nested_queries_look_up_the_innermost_table_once() {
    const LEVELS: usize = 14;
    // `{k}` is a column of the level and `{outer}` one of the level around it.
    let lists = [
        "{} + {outer} + ROW_NUMBER() OVER () FROM UNNEST([0]) AS {k}",
        "IF({k} IN ({}), 1, 0) + ROW_NUMBER() OVER () FROM UNNEST([0]) AS {k}",
        "ROW_NUMBER() OVER (ORDER BY {}) FROM UNNEST([0]) AS {k}",
        "ROW_NUMBER() OVER (ORDER BY {}) FROM UNNEST([0]) AS {k} GROUP BY {k}",
        "WITH(v AS {k}, (SELECT MAX({k} + v) FROM (SELECT {} AS {k}))) + SUM({k}) OVER () \
         FROM UNNEST([0]) AS {k}",
        "COUNT(*) + {} FROM UNNEST([0]) AS {k}",
        "WITH(v AS MAX({k}), (SELECT v + {})) FROM UNNEST([0]) AS {k}",
        "MAX({k}) + {k} + {outer} + {} FROM UNNEST([0]) AS {k} GROUP BY {k}",
        "WITH(v AS MAX({k}) + {k}, (SELECT v + {outer} + {})) FROM UNNEST([0]) AS {k} GROUP BY {k}",
        "{k} + SUM(MAX({k}) GROUP BY {k}) + {} FROM UNNEST([0]) AS {k} GROUP BY {k}",
        "a FROM (SELECT (SELECT AS STRUCT {} AS a).*, ROW_NUMBER() OVER () FROM UNNEST([0]))",
    ];
    let clauses = [
        "1 FROM UNNEST([0]) AS {k} QUALIFY ROW_NUMBER() OVER (ORDER BY {}) = 1",
        "1 FROM UNNEST([0]) AS {k} QUALIFY ROW_NUMBER() OVER () = (SELECT {k} + {outer} + {})",
        "{k} + 1 AS a FROM UNNEST([0]) AS {k} QUALIFY ROW_NUMBER() OVER () = (SELECT a + {})",
        "ROW_NUMBER() OVER () AS a FROM UNNEST([0]) QUALIFY a = (SELECT a + {})",
        "1 FROM UNNEST([0]) AS {k} QUALIFY SUM((SELECT {k} + {})) = ROW_NUMBER() OVER ()",
        "5 AS {k} FROM UNNEST([0]) AS {k} QUALIFY SUM((SELECT {k} + {})) = ROW_NUMBER() OVER ()",
        "1 AS a FROM UNNEST([0]) AS {k} QUALIFY SUM({k}) = ROW_NUMBER() OVER (ORDER BY (SELECT a + {}))",
    ];
    let failing = [
        "{k} FROM UNNEST([0]) AS {k} ORDER BY {}",
        "MAX({k}) FROM UNNEST([0]) AS {k} ORDER BY (SELECT {})",
    ];
    super::stack_budget::on_the_parser_stack_budget(move || {
        let valid = lists.iter().chain(&clauses);
        let valid = valid.map(|select| (select, "(SELECT x FROM t)", true));
        let failing = failing.iter();
        let failing = failing.map(|select| (select, "(SELECT missing FROM t)", false));
        for (select, innermost, is_valid) in valid.chain(failing) {
            let sql = (1..LEVELS)
                .rev()
                .fold(innermost.to_owned(), |inner, level| {
                    let select = (select.replace("{k}", &format!("k{level}")))
                        .replace("{outer}", &format!("k{}", level - 1))
                        .replace("{}", &inner);
                    format!("(SELECT {select})")
                });
            let sql = format!("SELECT {sql} FROM UNNEST([0]) AS k0");
            let (is_accepted, lookups) = table_lookups(&sql);
            assert_eq!(is_accepted, is_valid, "{select}");
            assert_eq!(lookups, 1, "{select}");
        }
    });
}

/// Whether `sql` resolves, to a well-formed tree, and how often it looks up a table.
fn table_lookups(sql: &str) -> (bool, usize) {
    struct CountingCatalog(Cell<usize>);

    impl Catalog for CountingCatalog {
        fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
            assert_eq!(path, ["t"]);
            self.0.set(self.0.get() + 1);
            Ok(Arc::new(super::schema::table("t", "x INT64")))
        }
    }

    let catalog = CountingCatalog(Cell::new(0));
    let analysis = analyze(sql, &catalog);
    if let Ok(statement) = &analysis {
        super::assert_well_formed(sql, statement.statement());
    }
    (analysis.is_ok(), catalog.0.get())
}

#[test]
fn templates_that_each_call_the_two_before_resolve_once() {
    /// The functions `d.f0`, `d.f1` and so on, and how often one is looked up.
    struct Chain(Vec<Arc<StubFunction>>, Cell<usize>);

    impl Catalog for Chain {
        fn find_function(
            &self,
            path: &[&str],
        ) -> Result<Arc<dyn UserDefinedFunction>, CatalogError> {
            let number = path[path.len() - 1].trim_start_matches('f');
            self.1.set(self.1.get() + 1);
            Ok(self.0[number.parse::<usize>().expect("a number")].clone())
        }
    }

    let functions = (0..24).map(|at: usize| {
        let body = match at {
            0 | 1 => "x".to_owned(),
            _ => format!("d.f{}(x) + d.f{}(x)", at - 1, at - 2),
        };
        Arc::new(StubFunction {
            name_path: vec!["d".to_owned(), format!("f{at}")],
            ..templated_function(&body)
        })
    });
    let chain = Chain(functions.collect(), Cell::new(0));
    analyze("SELECT d.f23(1)", &chain).unwrap();
    // The call, and the two in each body but the first two.
    assert_eq!(chain.1.get(), 1 + 2 * 22);
}

use bigquerysql::{Error, ast, parse, parse_expression, parse_script, parse_type};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ParseRoot {
    Statement,
    Expression,
    Script,
    Type,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Parsed {
    Statement(Box<ast::Statement>),
    Expression(Box<ast::Expr>),
    Script(Box<ast::Script>),
    Type(Box<ast::Type>),
}

impl ParseRoot {
    pub(crate) fn parse(self, sql: &str) -> Result<Parsed, Error> {
        match self {
            Self::Statement => parse(sql).map(|node| Parsed::Statement(Box::new(node))),
            Self::Expression => {
                parse_expression(sql).map(|node| Parsed::Expression(Box::new(node)))
            }
            Self::Script => parse_script(sql).map(|node| Parsed::Script(Box::new(node))),
            Self::Type => parse_type(sql).map(|node| Parsed::Type(Box::new(node))),
        }
    }
}

pub(crate) struct Nesting {
    pub(crate) name: &'static str,
    pub(crate) depth: usize,
    pub(crate) guard: &'static str,
    pub(crate) root: ParseRoot,
    pub(crate) nest: fn(usize) -> String,
}

fn nested_parenthesized_join(n: usize) -> String {
    let mut inner = String::from("t");
    for _ in 0..n {
        inner = format!("({inner} JOIN t ON true)");
    }
    format!("SELECT * FROM {inner}")
}

pub(crate) const NESTINGS: &[Nesting] = &[
    Nesting {
        name: "paren",
        depth: 126,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| format!("SELECT {}1{}", "(".repeat(n), ")".repeat(n)),
    },
    Nesting {
        name: "function_hint",
        depth: 126,
        guard: "expr::parse_expr (function hint)",
        root: ParseRoot::Statement,
        nest: |n| format!("SELECT {}1{}", "ABS(1) @{h=".repeat(n), "}".repeat(n)),
    },
    Nesting {
        name: "call_arguments",
        depth: 126,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT {}'x'{}",
                "CONCAT('x', 'y', ".repeat(n),
                ")".repeat(n)
            )
        },
    },
    Nesting {
        name: "right_add",
        depth: 63,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| format!("SELECT {}1{}", "1 + (".repeat(n), ")".repeat(n)),
    },
    Nesting {
        name: "right_shift",
        depth: 63,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| format!("SELECT {}1{}", "1 << (".repeat(n), ")".repeat(n)),
    },
    Nesting {
        name: "right_concat",
        depth: 63,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| format!("SELECT {}'x'{}", "'x' || (".repeat(n), ")".repeat(n)),
    },
    Nesting {
        name: "right_and",
        depth: 63,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| format!("SELECT {}true{}", "true AND (".repeat(n), ")".repeat(n)),
    },
    Nesting {
        name: "right_or",
        depth: 63,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| format!("SELECT {}true{}", "true OR (".repeat(n), ")".repeat(n)),
    },
    Nesting {
        name: "between_low",
        depth: 63,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT {}TRUE{}",
                "TRUE BETWEEN (".repeat(n),
                ") AND TRUE".repeat(n)
            )
        },
    },
    Nesting {
        name: "between_high",
        depth: 63,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT {}TRUE{}",
                "TRUE BETWEEN FALSE AND (".repeat(n),
                ")".repeat(n)
            )
        },
    },
    Nesting {
        name: "not_between_low",
        depth: 63,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT {}TRUE{}",
                "TRUE NOT BETWEEN (".repeat(n),
                ") AND TRUE".repeat(n)
            )
        },
    },
    Nesting {
        name: "in_list",
        depth: 126,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT {}TRUE{}",
                "TRUE IN (FALSE, ".repeat(n),
                ")".repeat(n)
            )
        },
    },
    Nesting {
        name: "not_in_list",
        depth: 126,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT {}TRUE{}",
                "TRUE NOT IN (FALSE, ".repeat(n),
                ")".repeat(n)
            )
        },
    },
    Nesting {
        name: "in_subquery",
        depth: 63,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT {}TRUE{}",
                "TRUE IN (SELECT ".repeat(n),
                ")".repeat(n)
            )
        },
    },
    Nesting {
        name: "in_unnest",
        depth: 63,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT {}TRUE{}",
                "TRUE IN UNNEST([".repeat(n),
                "])".repeat(n)
            )
        },
    },
    Nesting {
        name: "in_graph",
        depth: 63,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT {}TRUE{}",
                "TRUE IN { GRAPH g RETURN ".repeat(n),
                " AS c }".repeat(n)
            )
        },
    },
    Nesting {
        name: "like_operand",
        depth: 63,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT {}TRUE{}",
                "'x' LIKE IF(".repeat(n),
                ", 'x', 'y')".repeat(n)
            )
        },
    },
    Nesting {
        name: "quantified_like",
        depth: 63,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT {}'x'{}",
                "CAST('x' LIKE ANY (".repeat(n),
                ") AS STRING)".repeat(n)
            )
        },
    },
    Nesting {
        name: "quantified_comparison",
        depth: 126,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT {}TRUE{}",
                "TRUE = ANY (FALSE, ".repeat(n),
                ")".repeat(n)
            )
        },
    },
    Nesting {
        name: "is_distinct_from",
        depth: 63,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT {}TRUE{}",
                "TRUE IS DISTINCT FROM (".repeat(n),
                ")".repeat(n)
            )
        },
    },
    Nesting {
        name: "mixed_hint_subquery",
        depth: 42,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT {}1{}",
                "ABS(1) @{h=(SELECT ".repeat(n),
                ")}".repeat(n)
            )
        },
    },
    Nesting {
        name: "order_by_subquery",
        depth: 63,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "{}SELECT 1{}",
                "SELECT 1 ORDER BY (".repeat(n),
                ")".repeat(n)
            )
        },
    },
    Nesting {
        name: "array_constructor",
        depth: 127,
        guard: "expr::parse_expr (array constructor)",
        root: ParseRoot::Statement,
        nest: |n| format!("SELECT {}{}", "[".repeat(n), "]".repeat(n)),
    },
    Nesting {
        name: "mixed_right_subquery",
        depth: 42,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| format!("SELECT {}1{}", "1 + (SELECT ".repeat(n), ")".repeat(n)),
    },
    Nesting {
        name: "mixed_hint_call",
        depth: 63,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT {}1{}",
                "ABS(1) @{h=COALESCE(".repeat(n),
                ", 0)}".repeat(n)
            )
        },
    },
    Nesting {
        name: "mixed_struct_cast",
        depth: 63,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT {}1{}",
                "STRUCT(CAST(".repeat(n),
                " AS INT64) AS f).f".repeat(n)
            )
        },
    },
    Nesting {
        name: "struct_tuple",
        depth: 126,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| format!("SELECT {}1{}", "(".repeat(n), ", 2)".repeat(n)),
    },
    Nesting {
        name: "dot_star_subquery",
        depth: 63,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "{}SELECT AS STRUCT 1 AS x{}",
                "SELECT AS STRUCT (".repeat(n),
                ").*".repeat(n)
            )
        },
    },
    Nesting {
        name: "star_replace_subquery",
        depth: 126,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "{}SELECT 1 AS x{}",
                "SELECT * REPLACE(x + 1 AS x) FROM (".repeat(n),
                ")".repeat(n)
            )
        },
    },
    Nesting {
        name: "prefix",
        depth: 126,
        guard: "expr::parse_expr (prefix operator)",
        root: ParseRoot::Statement,
        nest: |n| format!("SELECT {}1", "NOT ".repeat(n)),
    },
    Nesting {
        name: "expression_root",
        depth: 127,
        guard: "expr::parse_expr (bare-expression root)",
        root: ParseRoot::Expression,
        nest: |n| format!("{}1{}", "(".repeat(n), ")".repeat(n)),
    },
    Nesting {
        name: "query_paren",
        depth: 125,
        guard: "query::parse_query (expression subquery)",
        root: ParseRoot::Statement,
        nest: |n| format!("SELECT {}SELECT 1{}", "(".repeat(n), ")".repeat(n)),
    },
    Nesting {
        name: "with",
        depth: 126,
        guard: "query::parse_query (WITH entry)",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "{}SELECT 1{}",
                "WITH q AS (".repeat(n),
                ") SELECT 1".repeat(n)
            )
        },
    },
    Nesting {
        name: "table_paren",
        depth: 126,
        guard: "query::parse_query (table subquery)",
        root: ParseRoot::Statement,
        nest: |n| format!("SELECT * FROM {}SELECT 1{}", "(".repeat(n), ")".repeat(n)),
    },
    Nesting {
        name: "parenthesized_join",
        depth: 126,
        guard: "from::parse_parenthesized_join",
        root: ParseRoot::Statement,
        nest: nested_parenthesized_join,
    },
    Nesting {
        name: "nested_dml",
        depth: 127,
        guard: "dml::parse_nested_dml_statement",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "UPDATE t SET {}x=1{}",
                "(UPDATE t SET ".repeat(n),
                ")".repeat(n)
            )
        },
    },
    Nesting {
        name: "subpipeline",
        depth: 127,
        guard: "pipe::parse_subpipeline",
        root: ParseRoot::Statement,
        nest: |n| format!("SELECT 1 {}{}", "|> FORK (".repeat(n), ")".repeat(n)),
    },
    Nesting {
        name: "cast_type",
        depth: 125,
        guard: "ty::parse_type",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT CAST(x AS {}INT64{})",
                "ARRAY<".repeat(n),
                ">".repeat(n)
            )
        },
    },
    Nesting {
        name: "type_root",
        depth: 127,
        guard: "ty::parse_type (bare-type root)",
        root: ParseRoot::Type,
        nest: |n| format!("{}INT64{}", "ARRAY<".repeat(n), ">".repeat(n)),
    },
    Nesting {
        name: "column_schema",
        depth: 127,
        guard: "column::parse_column_schema_inner",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "CREATE TABLE t(c {}INT64{})",
                "ARRAY<".repeat(n),
                ">".repeat(n)
            )
        },
    },
    Nesting {
        name: "struct_column",
        depth: 127,
        guard: "column::parse_column_schema_inner (struct fields)",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "CREATE TABLE t(c {}INT64{})",
                "STRUCT<f ".repeat(n),
                ">".repeat(n)
            )
        },
    },
    Nesting {
        name: "struct_column_unnamed",
        depth: 127,
        guard: "column::parse_column_schema_inner (unnamed struct fields)",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "CREATE TABLE t(c {}INT64{})",
                "STRUCT<".repeat(n),
                ">".repeat(n)
            )
        },
    },
    Nesting {
        name: "tvf",
        depth: 125,
        guard: "tvf::parse_tvf (table primary)",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT * FROM f({}1{})",
                "TABLE f(".repeat(n),
                ")".repeat(n)
            )
        },
    },
    Nesting {
        name: "pipe_tvf",
        depth: 125,
        guard: "tvf::parse_tvf (pipe CALL)",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT * FROM t |> CALL f({}1{})",
                "TABLE f(".repeat(n),
                ")".repeat(n)
            )
        },
    },
    Nesting {
        name: "procedure",
        depth: 126,
        guard: "script::parse_statement_list (procedure body)",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "CREATE PROCEDURE p() {}SELECT 1; {}END",
                "BEGIN ".repeat(n),
                "END; ".repeat(n - 1)
            )
        },
    },
    Nesting {
        name: "script",
        depth: 126,
        guard: "script::parse_statement_list (script root)",
        root: ParseRoot::Script,
        nest: |n| format!("{}SELECT 1; {}", "BEGIN ".repeat(n), "END; ".repeat(n)),
    },
    Nesting {
        name: "braced_value",
        depth: 126,
        guard: "expr::parse_expr (braced constructor value)",
        root: ParseRoot::Statement,
        nest: |n| format!("SELECT {}1{}", "{a:".repeat(n), "}".repeat(n)),
    },
    Nesting {
        name: "braced_omitted",
        depth: 126,
        guard: "braced::parse_braced_constructor_field_after_omitted_comma",
        root: ParseRoot::Statement,
        nest: |n| format!("SELECT {}{{}}{}", "{a: 1 b ".repeat(n), "}".repeat(n)),
    },
    Nesting {
        name: "new_braced_omitted",
        depth: 126,
        guard: "braced::parse_braced_constructor_field_after_omitted_comma (NEW)",
        root: ParseRoot::Statement,
        nest: |n| format!("SELECT NEW T{}{{}}{}", "{a: 1 b ".repeat(n), "}".repeat(n)),
    },
    Nesting {
        name: "graph_path",
        depth: 64,
        guard: "graph::parse_graph_path_pattern_expr / parse_graph_parenthesized_path_pattern",
        root: ParseRoot::Statement,
        nest: |n| format!("GRAPH g MATCH {}a{} RETURN *", "(".repeat(n), ")".repeat(n)),
    },
    Nesting {
        name: "graph_label_not",
        depth: 127,
        guard: "graph::parse_graph_label_primary",
        root: ParseRoot::Statement,
        nest: |n| format!("GRAPH g MATCH (a IS {}%) RETURN *", "!".repeat(n)),
    },
    Nesting {
        name: "graph_label_paren",
        depth: 127,
        guard: "graph::parse_graph_label_expr (parenthesized)",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "GRAPH g MATCH (a IS {}A{}) RETURN *",
                "(".repeat(n),
                ")".repeat(n)
            )
        },
    },
    Nesting {
        name: "row_pattern",
        depth: 126,
        guard: "match_recognize::parse_row_pattern_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT * FROM t MATCH_RECOGNIZE(ORDER BY k MEASURES max(v) AS m \
                 PATTERN ( {}a{} ) DEFINE a AS true)",
                "(".repeat(n),
                ")".repeat(n)
            )
        },
    },
    Nesting {
        name: "consecutive_on",
        depth: 127,
        guard: "join::require_nesting_room (consecutive ON)",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "SELECT * FROM t{}{}",
                " JOIN t".repeat(n),
                " ON true".repeat(n)
            )
        },
    },
    Nesting {
        name: "explain",
        depth: 126,
        guard: "stmt::parse_explain_statement",
        root: ParseRoot::Statement,
        nest: |n| format!("{}SELECT 1", "EXPLAIN ".repeat(n)),
    },
    Nesting {
        name: "alter_replica",
        depth: 128,
        guard: "entity::parse_alter_sub_entity_action",
        root: ParseRoot::Statement,
        nest: |n| {
            format!(
                "ALTER TABLE t {}SET OPTIONS()",
                "ALTER REPLICA r ".repeat(n)
            )
        },
    },
    Nesting {
        name: "graph_exists_linear",
        depth: 42,
        guard: "graph::subquery::parse_exists_graph_subquery (linear operator list)",
        root: ParseRoot::Statement,
        nest: |n| {
            let mut inner = String::from("true");
            for _ in 0..n {
                inner = format!("EXISTS {{ MATCH (a WHERE {inner}) }}");
            }
            format!("GRAPH g MATCH (x WHERE {inner}) RETURN *")
        },
    },
    Nesting {
        name: "graph_exists_pattern",
        depth: 42,
        guard: "graph::subquery::parse_exists_graph_subquery (bare pattern)",
        root: ParseRoot::Statement,
        nest: |n| {
            let mut inner = String::from("true");
            for _ in 0..n {
                inner = format!("EXISTS {{ (a WHERE {inner}) }}");
            }
            format!("GRAPH g MATCH (x WHERE {inner}) RETURN *")
        },
    },
    Nesting {
        name: "graph_exists_block",
        depth: 42,
        guard: "graph::subquery::parse_exists_graph_subquery (operation block)",
        root: ParseRoot::Statement,
        nest: |n| {
            let mut inner = String::from("true");
            for _ in 0..n {
                inner = format!(
                    "EXISTS {{ MATCH (a WHERE {inner}) RETURN 1 AS v NEXT MATCH (b) RETURN 1 AS v }}"
                );
            }
            format!("GRAPH g MATCH (x WHERE {inner}) RETURN *")
        },
    },
    Nesting {
        name: "resolved_graph_linear",
        depth: 42,
        guard: "graph::subquery::parse_exists_graph_subquery (resolved linear)",
        root: ParseRoot::Statement,
        nest: |n| {
            let mut inner = String::from("true");
            for i in 0..n {
                inner = format!("EXISTS {{ MATCH (a{i} WHERE {inner}) }}");
            }
            format!("GRAPH g MATCH (x WHERE {inner}) RETURN 1 AS value")
        },
    },
    Nesting {
        name: "resolved_graph_pattern",
        depth: 42,
        guard: "graph::subquery::parse_exists_graph_subquery (resolved pattern)",
        root: ParseRoot::Statement,
        nest: |n| {
            let mut inner = String::from("true");
            for i in 0..n {
                inner = format!("EXISTS {{ (a{i} WHERE {inner}) }}");
            }
            format!("GRAPH g MATCH (x WHERE {inner}) RETURN 1 AS value")
        },
    },
    Nesting {
        name: "resolved_graph_block",
        depth: 42,
        guard: "graph::subquery::parse_exists_graph_subquery (resolved block)",
        root: ParseRoot::Statement,
        nest: |n| {
            let mut inner = String::from("true");
            for i in 0..n {
                inner = format!(
                    "EXISTS {{ MATCH (a{i} WHERE {inner}) RETURN 1 AS v NEXT MATCH (b{i}) RETURN 1 AS v }}"
                );
            }
            format!("GRAPH g MATCH (x WHERE {inner}) RETURN 1 AS value")
        },
    },
    Nesting {
        name: "resolved_graph_pattern_where",
        depth: 63,
        guard: "graph::subquery::parse_exists_graph_subquery (resolved pattern_where)",
        root: ParseRoot::Statement,
        nest: |n| {
            let mut inner = String::from("true");
            for i in 0..n {
                inner = format!("EXISTS {{ MATCH (a{i}) WHERE {inner} }}");
            }
            format!("GRAPH g MATCH (x WHERE {inner}) RETURN 1 AS value")
        },
    },
    Nesting {
        name: "resolved_graph_path_where",
        depth: 41,
        guard: "graph::subquery::parse_exists_graph_subquery (resolved path_where)",
        root: ParseRoot::Statement,
        nest: |n| {
            let mut inner = String::from("true");
            for i in 0..n {
                inner = format!("EXISTS {{ ((a{i}) WHERE {inner}) }}");
            }
            format!("GRAPH g MATCH (x WHERE {inner}) RETURN 1 AS value")
        },
    },
    Nesting {
        name: "resolved_graph_array",
        depth: 42,
        guard: "graph::subquery::parse_braced_graph_subquery (active graph)",
        root: ParseRoot::Statement,
        nest: |n| {
            let mut inner = String::from("1");
            for i in 0..n {
                inner = format!("ARRAY_LENGTH(ARRAY {{ MATCH (a{i}) RETURN {inner} AS c }})");
            }
            format!("GRAPH g RETURN {inner} AS result")
        },
    },
    Nesting {
        name: "graph_array",
        depth: 42,
        guard: "graph::subquery::parse_braced_graph_subquery",
        root: ParseRoot::Statement,
        nest: |n| {
            let mut inner = String::from("1");
            for _ in 0..n {
                inner = format!("ARRAY_LENGTH(ARRAY {{ MATCH (a) RETURN {inner} AS c }})");
            }
            format!("SELECT {inner}")
        },
    },
    Nesting {
        name: "resolved_graph_call_array",
        depth: 31,
        guard: "expr::parse_expr",
        root: ParseRoot::Statement,
        nest: |n| {
            let mut inner = String::from("1");
            for i in 0..n {
                inner = format!("ABS(ARRAY_LENGTH(ARRAY {{ MATCH (a{i}) RETURN {inner} AS c }}))");
            }
            format!("GRAPH g RETURN {inner} AS result")
        },
    },
];

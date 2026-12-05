use crate::support::{
    assert_parse_error_messages_and_bigquery, assert_parse_errors, assert_parses,
};

const MEASURED_BY_DRY_RUN: &str = "Every accepted shape matches upstream's tree byte for byte through \
     `cargo run -p bigquerysql-compliance --example upstream_diff`";

#[test]
fn the_grammars_optional_clauses_all_parse_in_their_grammar_order() {
    assert_parses(&[
        "CREATE PUBLIC PROPERTY GRAPH g NODE TABLES (t)",
        "CREATE PRIVATE PROPERTY GRAPH g NODE TABLES (t)",
        "CREATE TEMPORARY PROPERTY GRAPH g NODE TABLES (t)",
        "CREATE PROPERTY GRAPH g NODE TABLES (t,)",
        "CREATE PROPERTY GRAPH g NODE TABLES (t1, t2, t3)",
        "CREATE PROPERTY GRAPH g NODE TABLES (a.b.c)",
        "CREATE PROPERTY GRAPH g NODE TABLES (t AS `x y`)",
        "CREATE PROPERTY GRAPH g NODE TABLES (t AS x KEY (a, b))",
        "CREATE PROPERTY GRAPH g NODE TABLES (t OPTIONS(a=1))",
        "CREATE PROPERTY GRAPH g NODE TABLES (t DEFAULT LABEL)",
        "CREATE PROPERTY GRAPH g NODE TABLES (t DEFAULT LABEL OPTIONS(a=1))",
        "CREATE PROPERTY GRAPH g NODE TABLES (t DEFAULT LABEL DEFAULT LABEL)",
        "CREATE PROPERTY GRAPH g NODE TABLES (t LABEL l1 LABEL l2)",
        "CREATE PROPERTY GRAPH g NODE TABLES (t LABEL `type`)",
        "CREATE PROPERTY GRAPH g NODE TABLES (t LABEL l PROPERTIES (a + 1 AS c))",
        "CREATE PROPERTY GRAPH g NODE TABLES (t LABEL l NO PROPERTIES)",
        "CREATE PROPERTY GRAPH g NODE TABLES (t LABEL l PROPERTIES ARE ALL COLUMNS)",
        "CREATE PROPERTY GRAPH g NODE TABLES (t LABEL l PROPERTIES ALL COLUMNS EXCEPT (a, b))",
        "CREATE PROPERTY GRAPH g NODE TABLES (t LABEL l1 PROPERTIES (a) DEFAULT LABEL LABEL \
         l2 NO PROPERTIES)",
        "CREATE PROPERTY GRAPH g NODE TABLES (t PROPERTIES (a))",
        "CREATE PROPERTY GRAPH g NODE TABLES (t NO PROPERTIES)",
        "CREATE PROPERTY GRAPH g NODE TABLES (t DYNAMIC PROPERTIES (d) DYNAMIC LABEL (c))",
        "CREATE PROPERTY GRAPH g NODE TABLES (t SOURCE KEY (a) REFERENCES u DYNAMIC LABEL (c))",
        "CREATE PROPERTY GRAPH g NODE TABLES (t KEY (a) DYNAMIC LABEL (c) EDGE AS f JOIN KEY \
         (b) REFERENCES v)",
        "CREATE PROPERTY GRAPH g NODE TABLES (t EDGE AS e JOIN KEY (a) REFERENCES u NO \
         PROPERTIES DYNAMIC PROPERTIES (p))",
        "CREATE PROPERTY GRAPH g NODE TABLES (t EDGE AS e JOIN KEY (a) REFERENCES u EDGE AS f \
         JOIN KEY (b) REFERENCES v)",
        "CREATE PROPERTY GRAPH g NODE TABLES (t) EDGE TABLES (e,)",
        "CREATE PROPERTY GRAPH g NODE TABLES (t) EDGE TABLES (e SOURCE KEY (a, b) REFERENCES \
         t (c, d) DESTINATION KEY (x) REFERENCES t (y))",
        "CREATE PROPERTY GRAPH g NODE TABLES (dynamic DYNAMIC LABEL (c))",
        "CREATE PROPERTY GRAPH g NODE TABLES (key KEY (key))",
        "CREATE PROPERTY GRAPH g NODE TABLES (label LABEL label)",
        "CREATE PROPERTY GRAPH node NODE TABLES (edge)",
    ]);
}

#[test]
fn a_static_clause_after_a_dynamic_one_or_a_duplicate_dynamic_is_refused() {
    assert_parse_errors(&["CREATE PROPERTY GRAPH g NODE TABLES (t DYNAMIC LABEL (c) LABEL l)"]);
    assert_parse_error_messages_and_bigquery(
        &[
            (
                "CREATE PROPERTY GRAPH g NODE TABLES (t DYNAMIC LABEL (c) DYNAMIC LABEL (d))",
                "ERROR: DYNAMIC LABEL cannot be used more than once in a single element table \
                 [at 1:58]",
                "DYNAMIC LABEL cannot be used more than once in a single element table at [1:58]",
            ),
            (
                "CREATE PROPERTY GRAPH g NODE TABLES (t DYNAMIC PROPERTIES (d) DYNAMIC \
                 PROPERTIES (e))",
                "ERROR: DYNAMIC PROPERTIES cannot be used more than once in a single element \
                 table [at 1:63]",
                "DYNAMIC PROPERTIES cannot be used more than once in a single element table at \
                 [1:63]",
            ),
        ],
        &format!(
            "the sentence is upstream's own (parser/tm_parser_util.h's \
                 MergeDynamicLabelProperties), and the service repeats it verbatim, without a \
                 `Syntax error:` prefix.\n{MEASURED_BY_DRY_RUN}",
        ),
    );
}

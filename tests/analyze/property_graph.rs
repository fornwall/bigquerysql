use super::{
    ACCEPTED_OUTRIGHT, assert_resolves, assert_service_replies, assert_unsupported,
    assert_upstream_replies, err,
};
use bigquerysql::AnalysisKind;

#[test]
fn graph_queries_resolve_bounded_patterns_and_path_modes() {
    assert_resolves(&[
        "GRAPH g MATCH (n) RETURN 1 AS x",
        "GRAPH g RETURN 1 AS x NEXT RETURN 2 AS y",
        "GRAPH g MATCH (a)-[e]->{1,3}(b) RETURN 1 AS x",
        "SELECT * FROM GRAPH_TABLE(g MATCH (n) COLUMNS(1 AS one))",
        "SELECT * FROM GRAPH_TABLE(g MATCH (n) RETURN 1 AS one) gt",
        "GRAPH g MATCH p = (a)-[e]->(b) RETURN PATH_LENGTH(p) AS n",
        "GRAPH g MATCH WALK (a)-[e]->(b) RETURN 1 AS x",
        "GRAPH g MATCH TRAIL (a)-[e]->(b) RETURN 1 AS x",
        "GRAPH g MATCH ACYCLIC (a)-[e]->(b) RETURN 1 AS x",
    ]);
}

#[test]
fn graph_query_refusals() {
    // SIMPLE is refused in every path pattern the statement holds, not only the outermost.
    assert_upstream_replies(&[
        (
            "GRAPH g MATCH (a)-[e]->{1,}(b) RETURN 1 AS x",
            "ERROR: Unbounded quantifier is not supported [at 1:24]",
        ),
        (
            "GRAPH g MATCH SIMPLE (a)-[e]->(b) RETURN 1 AS x",
            "ERROR: SIMPLE path mode not supported",
        ),
        (
            "GRAPH g MATCH TRAIL (SIMPLE (a)-[e]->(b)) RETURN 1 AS x",
            "ERROR: SIMPLE path mode not supported",
        ),
        (
            "GRAPH g INSERT (n:Person {id: 1})",
            "ERROR: Graph INSERT is not supported [at 1:9]",
        ),
        (
            "GRAPH absent INSERT (n:Person {id: 1})",
            "ERROR: Not found: Property graph absent",
        ),
    ]);
    assert_eq!(
        err("GRAPH g INSERT (n:Person {id: 1})").analysis_kind(),
        Some(AnalysisKind::FeatureNotEnabled)
    );
    assert_eq!(
        err("GRAPH absent INSERT (n:Person {id: 1})").analysis_kind(),
        Some(AnalysisKind::PropertyGraphNotFound)
    );
}

#[test]
fn element_table_keys_and_labels_are_checked() {
    #[rustfmt::skip]
    assert_service_replies(
        &[
            (
                "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id, name))",
                ACCEPTED_OUTRIGHT,
            ),
            ("CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id))", ACCEPTED_OUTRIGHT),
            ("CREATE PROPERTY GRAPH sq.g NODE TABLES (`sq_scratch.pk_one`)", ACCEPTED_OUTRIGHT),
            (
                "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person)",
                "The node table 'gt_person' does not have primary key defined; graph element \
                 table keys must be explicitly defined at [1:41]",
            ),
            (
                "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (nope) LABEL P PROPERTIES (id))",
                "Column 'nope' not found in table 'gt_person' at [1:56]",
            ),
            (
                "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id, id) LABEL P PROPERTIES (id))",
                "Duplicate column 'id' in the referenced column list at [1:60]",
            ),
            (
                "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id) LABEL P PROPERTIES (id))",
                "Duplicate label name 'P' in the same element table 'gt_person' at [1:41]",
            ),
            (
                "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) DEFAULT LABEL PROPERTIES (id))",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P NO PROPERTIES)",
                ACCEPTED_OUTRIGHT,
            ),
        ],
    );
}

#[test]
fn property_definitions_are_checked() {
    assert_service_replies(&[
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id AS n1, name AS N1))",
            "Duplicate property name 'N1' in the same label 'P' at [1:60]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id, name AS id))",
            "Duplicate property name 'id' in the same label 'P' at [1:60]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id) LABEL Q PROPERTIES (name AS id))",
            "Property 'id' has more than one definition in the element table; use the same \
                 property definition or assign different property names at [1:104]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id) LABEL Q PROPERTIES (id))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id + 1))",
            "Without `AS` alias, the property expression must be a simple reference to a \
                 column name at [1:80]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id + 1 AS x))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (RAND() AS x))",
            "Property value expression cannot use volatile or non-deterministic functions at [1:80]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES ((SELECT 1) AS x))",
            "Property value expression cannot contain a subquery at [1:80]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (nope AS x))",
            "Unrecognized name: nope; Did you mean name? at [1:80]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES ALL COLUMNS EXCEPT (name))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES ALL COLUMNS EXCEPT (nope))",
            "Column 'nope' in the EXCEPT list is not found in the input table at [1:99]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES ALL COLUMNS EXCEPT (name, name))",
            "Duplicate column 'name' is used in the property definition EXCEPT list. at [1:105]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES \
                 (SUM(id) AS x))",
            "Aggregate function SUM not allowed in PROPERTIES clause at [1:80]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES \
                 (COUNT(*) AS x))",
            "Aggregate function COUNT(*) not allowed in PROPERTIES clause at [1:80]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES \
                 (ROW_NUMBER() OVER () AS x))",
            "Analytic function not allowed in PROPERTIES clause at [1:80]",
        ),
    ]);
}

#[test]
fn graph_wide_definitions_must_agree() {
    assert_service_replies(&[
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id), gt_person KEY (id) LABEL Q PROPERTIES (id))",
            "The node table 'gt_person' is defined more than once; use a unique name at [1:85]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id)) EDGE TABLES (gt_person KEY (id) SOURCE KEY (id) REFERENCES gt_person DESTINATION KEY (id) REFERENCES gt_person LABEL K PROPERTIES (id))",
            "The edge table 'gt_person' is defined more than once; use a unique name at [1:98]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id), `sq_scratch.pk_one` KEY (k) LABEL P PROPERTIES (k, x))",
            "The label 'P' is defined with different properties. One definition of the label \
                 has 2 property declarations: '[k, x]'. Another definition has  1 property \
                 declarations: '[id]'. You need to use the same set of property declarations \
                 under the same label at [1:113]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id), `sq_scratch.pk_one` KEY (k) LABEL P PROPERTIES (k))",
            "The label 'P' is defined with different property declarations. There is one \
                 instance of this label defined with properties of '[k]'. Another instance is \
                 defined with properties of '[id]'. You need to use the same set of property \
                 names under the same label at [1:113]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (name AS id), `sq_scratch.pk_one` KEY (k) LABEL Q PROPERTIES (k AS id))",
            "The property declaration of 'id' has type conflicts. There is an existing \
                 declaration of type INT64. There is a conflicting one of type STRING at [1:141]",
        ),
        (
            "CREATE OR REPLACE PROPERTY GRAPH IF NOT EXISTS sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id))",
            "CREATE PROPERTY GRAPH cannot have both OR REPLACE and IF NOT EXISTS at [1:1]",
        ),
    ]);
}

#[test]
fn edge_node_references_are_checked() {
    assert_service_replies(&[
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id)) EDGE TABLES (`sq_scratch.pk_two` KEY (a, b) SOURCE KEY (a) REFERENCES gt_person DESTINATION KEY (b) REFERENCES gt_person LABEL K PROPERTIES (c))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id)) EDGE TABLES (`sq_scratch.pk_two` KEY (a, b) SOURCE KEY (a) REFERENCES nope DESTINATION KEY (b) REFERENCES gt_person LABEL K PROPERTIES (c))",
            "The referenced node table 'nope' is not defined in the property graph at [1:155]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id)) EDGE TABLES (`sq_scratch.pk_two` KEY (a, b) SOURCE KEY (a) REFERENCES gt_person LABEL K PROPERTIES (c))",
            "Edge table must have its destination node reference defined at [1:98]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id)) EDGE TABLES (`sq_scratch.pk_two` KEY (a, b) LABEL K PROPERTIES (c))",
            "Edge table must have its source node reference defined at [1:98]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id)) EDGE TABLES (`sq_scratch.pk_two` KEY (a, b) SOURCE KEY (a, b) REFERENCES gt_person(id) DESTINATION KEY (b) REFERENCES gt_person LABEL K PROPERTIES (c))",
            "The number of referencing columns in the edge table does not match that of \
                 referenced columns in the node table; the former has a size of 2 but the latter \
                 has a size of 1 at [1:129]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id)) EDGE TABLES (`sq_scratch.pk_two` KEY (a, b) SOURCE KEY (a) REFERENCES gt_person(name) DESTINATION KEY (b) REFERENCES gt_person LABEL K PROPERTIES (c))",
            "Data types and/or annotations of the referencing columns in the edge table do \
                 not match those of the referenced columns in the node table at [1:129]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id)) EDGE TABLES (`sq_scratch.pk_two` KEY (a, b) SOURCE KEY (a) REFERENCES gt_person(id, id) DESTINATION KEY (b) REFERENCES gt_person LABEL K PROPERTIES (c))",
            "Duplicate column 'id' in the referenced column list at [1:169]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id), `sq_scratch.pk_one` KEY (k) SOURCE KEY (k) REFERENCES gt_person LABEL Q PROPERTIES (k))",
            "Node table cannot have source or destination references at [1:85]",
        ),
        // A lone DESTINATION reference is reported as the missing one.
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id)) EDGE TABLES (`sq_scratch.pk_two` KEY (a, b) DESTINATION KEY (b) REFERENCES gt_person LABEL K PROPERTIES (c))",
            "Edge table must have its destination node reference defined at [1:98]",
        ),
        // A referenced column is looked up by the node table's path, not its alias.
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person AS p KEY (id) LABEL P PROPERTIES (id)) EDGE TABLES (`sq_scratch.pk_two` KEY (a, b) SOURCE KEY (a) REFERENCES p(nope) DESTINATION KEY (b) REFERENCES p LABEL K PROPERTIES (c))",
            "Column 'nope' not found in table 'gt_person' at [1:162]",
        ),
    ]);
}

#[test]
fn dynamic_labels_and_properties_are_refused() {
    assert_service_replies(&[
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) DYNAMIC LABEL (name))",
            "Dynamic label is not supported at [1:75]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) DYNAMIC PROPERTIES (name))",
            "Dynamic properties are not supported at [1:80]",
        ),
    ]);
}

#[test]
fn a_derived_measure_property_is_unsupported() {
    assert_unsupported(&["CREATE PROPERTY GRAPH sq.g NODE TABLES \
         (gt_person KEY (id) LABEL P PROPERTIES (id, MEASURE(SUM(id)) AS total, \
          MEASURE(AGG(total)) AS derived))"]);
}

// The graph's name collides with an element table only when their written paths match, segment
// for segment and case for case.
#[test]
fn a_bare_create_may_not_name_one_of_its_own_element_tables() {
    assert_service_replies(&[
        (
            "CREATE PROPERTY GRAPH gt_person NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id))",
            "The property graph's name is used by a table under the same name. Please use a \
                 different name at [1:23]",
        ),
        (
            "CREATE PROPERTY GRAPH gt_person NODE TABLES (gt_person AS other KEY (id) LABEL P PROPERTIES (id))",
            "The property graph's name is used by a table under the same name. Please use a \
                 different name at [1:23]",
        ),
        (
            "CREATE PROPERTY GRAPH gt_person NODE TABLES (`sq_scratch.pk_one` KEY (k) LABEL A PROPERTIES (k), gt_person KEY (id) LABEL B PROPERTIES (id))",
            "The property graph's name is used by a table under the same name. Please use a \
                 different name at [1:23]",
        ),
        (
            "CREATE PROPERTY GRAPH `sq_scratch.pk_two` NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id)) EDGE TABLES (`sq_scratch.pk_two` KEY (a, b) SOURCE KEY (a) REFERENCES gt_person DESTINATION KEY (b) REFERENCES gt_person LABEL K PROPERTIES (c))",
            "The property graph's name is used by a table under the same name. Please use a \
                 different name at [1:23]",
        ),
    ]);
}

#[test]
fn a_create_naming_a_table_it_does_not_read_is_accepted() {
    assert_service_replies(&[
        (
            "CREATE PROPERTY GRAPH `sq_scratch.pk_one` NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE PROPERTY GRAPH sq.gt_person NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE PROPERTY GRAPH GT_PERSON NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE OR REPLACE PROPERTY GRAPH gt_person NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id))",
            ACCEPTED_OUTRIGHT,
        ),
        (
            "CREATE PROPERTY GRAPH IF NOT EXISTS gt_person NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id))",
            ACCEPTED_OUTRIGHT,
        ),
    ]);
}

#[test]
fn a_name_collision_is_checked_after_the_definitions() {
    assert_service_replies(&[
        (
            "CREATE PROPERTY GRAPH gt_person NODE TABLES (gt_person KEY (nosuch) LABEL P PROPERTIES (id))",
            "Column 'nosuch' not found in table 'gt_person' at [1:61]",
        ),
        (
            "CREATE PROPERTY GRAPH gt_person NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id), gt_person KEY (id) LABEL Q PROPERTIES (id))",
            "The node table 'gt_person' is defined more than once; use a unique name at [1:90]",
        ),
        (
            "CREATE PROPERTY GRAPH gt_person NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id, id))",
            "Duplicate property name 'id' in the same label 'P' at [1:65]",
        ),
    ]);
}

#[test]
fn a_label_written_in_two_cases_is_one_label() {
    assert_service_replies(&[(
        "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL X PROPERTIES (id), \
             gt_person AS p2 KEY (id) LABEL x PROPERTIES (id))",
        ACCEPTED_OUTRIGHT,
    )]);
}

// A missing table anywhere in the statement answers first; then each element table in turn
// answers its DYNAMIC LABEL, its DYNAMIC PROPERTIES, its KEY, labels and properties, and last its
// inlined edge.
#[test]
fn graph_ddl_refusals_follow_the_element_tables_in_order() {
    assert_service_replies(&[
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (nosuch), no_such_table)",
            "Table not found: no_such_table at [1:65]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) DYNAMIC LABEL (name), \
                 no_such_table)",
            "Table not found: no_such_table at [1:82]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (no_such_table AS p EDGE AS owns JOIN KEY \
                 (id) REFERENCES q (id), gt_person AS q KEY (id))",
            "Table not found: no_such_table at [1:41]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (nosuch) DYNAMIC LABEL (name))",
            "Dynamic label is not supported at [1:79]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL L PROPERTIES \
                 (nosuch) DYNAMIC LABEL (name))",
            "Dynamic label is not supported at [1:103]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) DYNAMIC LABEL (nosuch))",
            "Dynamic label is not supported at [1:75]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) DYNAMIC PROPERTIES \
                 (nosuch))",
            "Dynamic properties are not supported at [1:80]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (nosuch), gt_person AS p2 \
                 KEY (id) DYNAMIC LABEL (name))",
            "Column 'nosuch' not found in table 'gt_person' at [1:56]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person AS p KEY (nosuch) EDGE AS owns \
                 JOIN KEY (id) REFERENCES q (id), gt_person AS q KEY (id))",
            "Column 'nosuch' not found in table 'gt_person' at [1:61]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person AS p KEY (id) LABEL L \
                 PROPERTIES (nosuch) EDGE AS owns JOIN KEY (id) REFERENCES q (id), gt_person AS \
                 q KEY (id))",
            "Unrecognized name: nosuch at [1:85]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person AS p KEY (id) DYNAMIC LABEL \
                 (name) EDGE AS owns JOIN KEY (id) REFERENCES q (id), gt_person AS q KEY (id))",
            "Dynamic label is not supported at [1:80]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person AS p KEY (id) EDGE AS owns \
                 JOIN KEY (id) REFERENCES q (id), gt_person AS q KEY (nosuch))",
            "Inlined edge definition is not supported at [1:65]",
        ),
        (
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person AS p KEY (id) EDGE AS owns \
                 JOIN KEY (nosuch) REFERENCES q (id), gt_person AS q KEY (id))",
            "Inlined edge definition is not supported at [1:65]",
        ),
    ]);
}

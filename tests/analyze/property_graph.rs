use super::{ACCEPTED_OUTRIGHT, assert_service_replies_with_evidence, assert_unsupported};

const EVIDENCE: &str = "measured against bigquerytest-503519 on 2026-08-13 through \
                        scripts/bq_oracle.py, over sq_scratch.g_person, sq_scratch.g_knows \
                        and sq_scratch.pk1_t; the graph and table names are this catalog's";

#[test]
fn the_element_table_gates_answer_as_the_service_does() {
    #[rustfmt::skip]
    assert_service_replies_with_evidence(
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
        EVIDENCE,
    );
}

#[test]
fn the_property_gates_answer_as_the_service_does() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        EVIDENCE,
    );
    assert_service_replies_with_evidence(
        &[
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
        ],
        "measured against bigquerytest-503519 on 2026-09-27 over sq_scratch.g_person",
    );
}

#[test]
fn the_graph_wide_gates_answer_as_the_service_does() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        EVIDENCE,
    );
}

#[test]
fn the_node_reference_gates_answer_as_the_service_does() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        EVIDENCE,
    );
    #[rustfmt::skip]
    assert_service_replies_with_evidence(
        &[
            (
                "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL P PROPERTIES (id)) EDGE TABLES (`sq_scratch.pk_two` KEY (a, b) DESTINATION KEY (b) REFERENCES gt_person LABEL K PROPERTIES (c))",
                "Edge table must have its destination node reference defined at [1:98]",
            ),
            (
                "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person AS p KEY (id) LABEL P PROPERTIES (id)) EDGE TABLES (`sq_scratch.pk_two` KEY (a, b) SOURCE KEY (a) REFERENCES p(nope) DESTINATION KEY (b) REFERENCES p LABEL K PROPERTIES (c))",
                "Column 'nope' not found in table 'gt_person' at [1:162]",
            ),
        ],
        "measured against bigquerytest-503519 on 2026-09-27 over sq_scratch.g_person and \
         sq_scratch.g_knows: a lone DESTINATION reference is reported as the missing one, and a \
         referenced column is looked up in the node table as its path was written, not under \
         its alias",
    );
}

#[test]
fn a_dynamically_labelled_element_table_is_refused_where_the_service_refuses_it() {
    assert_service_replies_with_evidence(
        &[
            (
                "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) DYNAMIC LABEL (name))",
                "Dynamic label is not supported at [1:75]",
            ),
            (
                "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) DYNAMIC PROPERTIES (name))",
                "Dynamic properties are not supported at [1:80]",
            ),
        ],
        EVIDENCE,
    );
}

#[test]
fn derived_measure_properties_stay_at_the_porting_frontier() {
    assert_unsupported(&["CREATE PROPERTY GRAPH sq.g NODE TABLES \
         (gt_person KEY (id) LABEL P PROPERTIES (id, MEASURE(SUM(id)) AS total, \
          MEASURE(AGG(total)) AS derived))"]);
}

const NAME_COLLISION_EVIDENCE: &str = "measured against bigquerytest-503519 on 2026-08-19 \
                                       through scripts/bq_oracle.py; the service matches the \
                                       written name path against the written path of each node \
                                       and edge table, segment for segment and case for case";

#[test]
fn a_bare_create_may_not_name_one_of_its_own_element_tables() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        NAME_COLLISION_EVIDENCE,
    );
}

#[test]
fn a_create_naming_a_table_it_does_not_read_is_accepted() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        NAME_COLLISION_EVIDENCE,
    );
}

#[test]
fn the_name_collision_is_the_last_thing_a_create_is_refused_for() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        NAME_COLLISION_EVIDENCE,
    );
}

const LABEL_CASE_EVIDENCE: &str = "measured against bigquerytest-503519 on 2026-11-07 through \
                                   scripts/bq_oracle.py over sq_run_graph_20261107, as `CREATE \
                                   PROPERTY GRAPH pgq_l1 NODE TABLES (Person KEY (id) LABEL X \
                                   PROPERTIES (id), Account KEY (id) LABEL x PROPERTIES (id))`; \
                                   the table names are this catalog's";

#[test]
fn a_label_written_in_two_cases_is_one_label() {
    assert_service_replies_with_evidence(
        &[(
            "CREATE PROPERTY GRAPH sq.g NODE TABLES (gt_person KEY (id) LABEL X PROPERTIES (id), \
             gt_person AS p2 KEY (id) LABEL x PROPERTIES (id))",
            ACCEPTED_OUTRIGHT,
        )],
        LABEL_CASE_EVIDENCE,
    );
}

const REFUSAL_ORDER_EVIDENCE: &str = "measured against bigquerytest-503519 on 2026-11-07 through \
     scripts/bq_oracle.py over sq_run_graph_20261107, with Person, Account and DynamicGraphNode \
     written where this catalog's gt_person and no_such_table stand: a missing table anywhere \
     in the statement answers `Not found: Table ...` first, unpositioned; then each element \
     table in turn answers its DYNAMIC LABEL, then its DYNAMIC PROPERTIES, then its KEY, \
     labels and properties, then its inlined edge";

#[test]
fn graph_ddl_refusals_come_in_the_services_order() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        REFUSAL_ORDER_EVIDENCE,
    );
}

use super::{
    ACCEPTED, analyzed_against, assert_divergences, assert_outcomes, assert_outcomes_against,
    assert_unsupported, rejected, rejected_against, resolved,
};
use bigquerysql::{
    Column, SimpleCatalog, SimpleTable, Type,
    types::{ParameterBound, StructField, TypeParameterTree, TypeParameters},
};
use std::sync::Arc;

fn tree(parameters: TypeParameters, children: Vec<TypeParameterTree>) -> TypeParameterTree {
    TypeParameterTree {
        parameters,
        children,
    }
}

fn leaf(parameters: TypeParameters) -> TypeParameterTree {
    tree(parameters, Vec::new())
}

fn strukt<const N: usize>(fields: [(&str, Type); N]) -> Type {
    Type::Struct(Arc::new(
        fields
            .into_iter()
            .map(|(name, ty)| StructField {
                name: Some(name.to_string()),
                ty,
            })
            .collect(),
    ))
}

#[test]
fn each_alter_table_column_action_renders_compactly() {
    for (sql, want) in [
        (
            "ALTER TABLE KeyValue DROP COLUMN IF EXISTS Key",
            "  DropColumnAction Key IF EXISTS\n",
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Key TO k2",
            "  RenameColumnAction Key TO k2\n",
        ),
        (
            "ALTER TABLE KeyValue RENAME TO foo.bar",
            "  RenameToAction foo.bar\n",
        ),
        (
            "ALTER TABLE KeyValue SET DEFAULT COLLATE 'und:ci'",
            "  SetCollateClause und:ci\n",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN IF EXISTS z SET OPTIONS(description='d')",
            "  AlterColumnOptionsAction z IF EXISTS\n    option_list:\n      \
             description := Literal(String(\"d\")) [STRING]\n",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN Key DROP NOT NULL",
            "  AlterColumnDropNotNullAction Key\n",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN Key DROP DEFAULT",
            "  AlterColumnDropDefaultAction Key\n",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN Value SET DATA TYPE STRING",
            "  AlterColumnSetDataTypeAction Value [STRING]\n",
        ),
    ] {
        assert_eq!(
            resolved(sql),
            format!("AlterTableStmt KeyValue\n{want}"),
            "for `{sql}`"
        );
    }
}

#[test]
fn alter_table_option_names_and_collations() {
    assert_outcomes(&[
        (
            "ALTER TABLE KeyValue ALTER COLUMN Value SET DATA TYPE STRING COLLATE 'zzz'",
            "Collation 'zzz' is unsupported.",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN c STRING OPTIONS(friendly_name='x')",
            "Unsupported option 'friendly_name' in OPTIONS for field c",
        ),
    ]);
    // No post-resolver rule raises these refusals yet.
    assert_divergences(&[
        (
            "ALTER TABLE KeyValue ALTER COLUMN Value SET OPTIONS(friendly_name='x')",
            ACCEPTED,
            "Unsupported option 'friendly_name' in ALTER COLUMN options",
        ),
        (
            "ALTER TABLE KeyValue SET DEFAULT COLLATE 'zzz'",
            ACCEPTED,
            "Collation 'zzz' is unsupported.",
        ),
    ]);
}

#[test]
fn invalid_alter_table_column_actions_are_rejected() {
    assert_outcomes(&[
        (
            "ALTER TABLE KeyValue ADD COLUMN Key STRING",
            "Column already exists: Key at [1:33]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN bar INT64, ADD COLUMN bar INT64",
            "Duplicate column name bar in ALTER TABLE ADD COLUMN at [1:55]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN bar STRING FILL USING Key",
            "ALTER TABLE ADD COLUMN with FILL USING is not supported yet at [1:55]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN bar STRING PRIMARY KEY",
            "ALTER TABLE ADD COLUMN does not support primary key attribute (column: bar) at [1:33]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN bar STRING REFERENCES t (x)",
            "ALTER TABLE ADD COLUMN does not support foreign key attribute (column: bar) at [1:33]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN bar STRING PRECEDING Key",
            "ALTER TABLE ADD COLUMN with column position is not supported (column: bar) at [1:44]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN bar STRING NOT NULL",
            "Cannot add required fields to an existing schema. (field: bar)",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN bar ARRAY<INT64> NOT NULL",
            "NOT NULL cannot be applied to ARRAY field 'bar'. NULL arrays are always \
             stored as an empty array.",
        ),
        (
            "ALTER TABLE KeyValue DROP COLUMN nope",
            "Column not found: nope at [1:34]",
        ),
        (
            "ALTER TABLE KeyValue DROP COLUMN Key, DROP COLUMN Key",
            "ALTER TABLE DROP COLUMN cannot drop column Key multiple times at [1:51]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN a STRING, DROP COLUMN a",
            "Column a cannot be added and dropped by the same ALTER TABLE statement at [1:55]",
        ),
        (
            "ALTER TABLE PassthroughTableWithPseudoColumn DROP COLUMN _PSEUDO",
            "ALTER TABLE DROP COLUMN cannot drop pseudo-column _PSEUDO at [1:58]",
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN nope TO k2",
            "ALTER TABLE RENAME COLUMN not found: nope at [1:36]",
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Key TO Value",
            "Column already exists: Value at [1:43]",
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Key TO a, RENAME COLUMN Key TO b",
            "Column Key has been renamed in a previous alter action at [1:60]",
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Key TO a, RENAME COLUMN Value TO a",
            "Another column was renamed to a in a previous command of the same ALTER \
             TABLE statement at [1:69]",
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Key TO a, ADD COLUMN b INT64",
            "ALTER TABLE does not support combining ADD COLUMN with RENAME COLUMN at [1:46]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN b INT64, RENAME COLUMN Key TO a",
            "ALTER TABLE does not support combining RENAME COLUMN with other alter \
             actions at [1:42]",
        ),
        (
            "ALTER TABLE KeyValue RENAME TO a, RENAME TO b",
            "Multiple RENAME TO actions are not supported at [1:35]",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN nope SET OPTIONS(description='d')",
            "Column not found: nope at [1:35]",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN nope SET DATA TYPE NUMERIC",
            "Column not found: nope at [1:22]",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN Key SET DATA TYPE STRING",
            "ALTER TABLE ALTER COLUMN SET DATA TYPE requires that the existing column \
             type (INT64) is assignable to the new type (STRING) at [1:22]",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN Key SET DATA TYPE INT64 NOT NULL",
            "For ALTER TABLE ALTER COLUMN SET DATA TYPE, the updated data type cannot \
             contain NOT NULL at [1:53]",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN Key SET DATA TYPE INT64 OPTIONS(description='d')",
            "For ALTER TABLE ALTER COLUMN SET DATA TYPE, the updated data type cannot \
             contain OPTIONS at [1:53]",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN nope DROP GENERATED",
            "Column not found: nope at [1:35]",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN Key SET GENERATED ALWAYS AS IDENTITY ()",
            "ALTER TABLE does not support ALTER COLUMN SET GENERATED at [1:22]",
        ),
    ]);
}

#[test]
fn set_data_type_checks_parameters_at_every_depth() {
    let length = |length| TypeParameters::StringLength(ParameterBound::Written(length));
    let source_type = strukt([("a", Type::Int64), ("b", Type::String)]);
    let source_parameters = tree(
        TypeParameters::Unwritten,
        vec![TypeParameterTree::default(), leaf(length(5))],
    );
    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "parameterized",
        vec![
            Column::new("s", source_type.clone())
                .with_type_parameter_tree(source_parameters.clone()),
            Column::new("a", Type::Array(Arc::new(Type::String)))
                .with_type_parameter_tree(tree(TypeParameters::Unwritten, vec![leaf(length(5))])),
            Column::new("u", source_type),
            Column::new("r", strukt([("x", Type::BigNumeric)])),
            Column::new("deep", strukt([("deep", strukt([("i", Type::Int64)]))])),
            Column::new("ar", Type::Array(Arc::new(strukt([("b", Type::String)]))))
                .with_type_parameter_tree(tree(
                    TypeParameters::Unwritten,
                    vec![tree(TypeParameters::Unwritten, vec![leaf(length(5))])],
                )),
        ],
    ));
    let statement = analyzed_against(
        &catalog,
        "ALTER TABLE parameterized ALTER COLUMN s SET DATA TYPE \
         STRUCT<a NUMERIC, b STRING(7)>",
    );
    let bigquerysql::resolved::Statement::AlterObject(alter) = statement else {
        unreachable!()
    };
    let bigquerysql::resolved::AlterAction::AlterColumnSetDataType(set) =
        &alter.alter_action_list[0]
    else {
        unreachable!()
    };
    assert_eq!(set.existing_type_parameters, source_parameters);
    assert_eq!(
        set.updated_type_parameter_tree.children[1].parameters,
        length(7)
    );
    const INCOMPATIBLE: &str = "Incompatible field change within RECORD column";
    assert_outcomes_against(
        &catalog,
        &[
            // An ARRAY element's parameters may widen though its type may not change.
            (
                "ALTER TABLE parameterized ALTER COLUMN a SET DATA TYPE ARRAY<STRING(7)>",
                ACCEPTED,
            ),
            (
                "ALTER TABLE parameterized ALTER COLUMN s SET DATA TYPE \
                 STRUCT<a NUMERIC, b STRING(4)>",
                INCOMPATIBLE,
            ),
            (
                "ALTER TABLE parameterized ALTER COLUMN u SET DATA TYPE \
                 STRUCT<a NUMERIC, b STRING(7)>",
                INCOMPATIBLE,
            ),
            (
                "ALTER TABLE parameterized ALTER COLUMN r SET DATA TYPE STRUCT<x FLOAT64>",
                INCOMPATIBLE,
            ),
            (
                "ALTER TABLE parameterized ALTER COLUMN ar SET DATA TYPE \
                 ARRAY<STRUCT<b STRING(4)>>",
                INCOMPATIBLE,
            ),
            (
                "ALTER TABLE parameterized ALTER COLUMN deep SET DATA TYPE \
                 STRUCT<deep STRUCT<x NUMERIC>>",
                INCOMPATIBLE,
            ),
            (
                "ALTER TABLE parameterized ALTER COLUMN s SET DATA TYPE \
                 STRUCT<a NUMERIC, b STRING(MAX)>",
                "Field 's.b' has unsupported type parameter MAX",
            ),
            (
                "ALTER TABLE parameterized ALTER COLUMN a SET DATA TYPE ARRAY<STRING(MAX)>",
                "Field 'a' has unsupported type parameter MAX",
            ),
        ],
    );
}

#[test]
fn set_data_type_admits_only_bigquerys_widenings_fieldwise() {
    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "widen",
        vec![
            Column::new("i", Type::Int64),
            Column::new("n", Type::Numeric),
            Column::new("bn", Type::BigNumeric),
            Column::new("d", Type::Date),
            Column::new("a", Type::Array(Arc::new(Type::Int64))),
            Column::new("s", strukt([("i", Type::Int64), ("n", Type::Numeric)])),
        ],
    ));
    assert_outcomes_against(
        &catalog,
        &[
            (
                "ALTER TABLE widen ALTER COLUMN i SET DATA TYPE NUMERIC",
                ACCEPTED,
            ),
            (
                "ALTER TABLE widen ALTER COLUMN i SET DATA TYPE BIGNUMERIC",
                ACCEPTED,
            ),
            (
                "ALTER TABLE widen ALTER COLUMN i SET DATA TYPE FLOAT64",
                ACCEPTED,
            ),
            (
                "ALTER TABLE widen ALTER COLUMN n SET DATA TYPE BIGNUMERIC",
                ACCEPTED,
            ),
            (
                "ALTER TABLE widen ALTER COLUMN n SET DATA TYPE FLOAT64",
                ACCEPTED,
            ),
            (
                "ALTER TABLE widen ALTER COLUMN s SET DATA TYPE STRUCT<i BIGNUMERIC, n FLOAT64>",
                ACCEPTED,
            ),
            (
                "ALTER TABLE widen ALTER COLUMN s SET DATA TYPE STRUCT<x BIGNUMERIC, n FLOAT64>",
                "Incompatible field change within RECORD column",
            ),
            (
                "ALTER TABLE widen ALTER COLUMN bn SET DATA TYPE FLOAT64",
                "Field bn has changed type from BIGNUMERIC to FLOAT",
            ),
            (
                "ALTER TABLE widen ALTER COLUMN d SET DATA TYPE DATETIME",
                "Field d has changed type from DATE to DATETIME",
            ),
        ],
    );
    // A widening pair does not apply to an ARRAY element.
    assert_outcomes_against(
        &catalog,
        &[(
            "ALTER TABLE widen ALTER COLUMN a SET DATA TYPE ARRAY<NUMERIC>",
            "ALTER TABLE ALTER COLUMN SET DATA TYPE requires that the existing column type \
             (ARRAY<INT64>) is assignable to the new type (ARRAY<NUMERIC>) at [1:19]",
        )],
    );
    // Field names keep the existing column's case.
    let statement = analyzed_against(
        &catalog,
        "ALTER TABLE widen ALTER COLUMN s SET DATA TYPE STRUCT<I BIGNUMERIC, N FLOAT64>",
    );
    let bigquerysql::resolved::Statement::AlterObject(alter) = statement else {
        unreachable!()
    };
    let bigquerysql::resolved::AlterAction::AlterColumnSetDataType(set) =
        &alter.alter_action_list[0]
    else {
        unreachable!()
    };
    let Type::Struct(fields) = &set.updated_type else {
        unreachable!()
    };
    assert_eq!(fields[0].name.as_deref(), Some("i"));
    assert_eq!(fields[1].name.as_deref(), Some("n"));
}

#[test]
fn set_data_type_parameters_may_only_become_less_restrictive() {
    let length = |length| TypeParameters::StringLength(ParameterBound::Written(length));
    let numeric = |precision, scale| TypeParameters::NumericDigits {
        precision: ParameterBound::Written(precision),
        scale,
    };
    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "params",
        vec![
            Column::new("s", Type::String).with_type_parameters(length(10)),
            Column::new("b", Type::Bytes).with_type_parameters(length(10)),
            Column::new("n", Type::Numeric).with_type_parameters(numeric(10, 6)),
            Column::new("un", Type::Numeric),
        ],
    ));
    const NARROWING: &str = "Narrowing type parameters is not compatible";
    assert_outcomes_against(
        &catalog,
        &[
            (
                "ALTER TABLE params ALTER COLUMN s SET DATA TYPE STRING(20)",
                ACCEPTED,
            ),
            (
                "ALTER TABLE params ALTER COLUMN s SET DATA TYPE STRING",
                ACCEPTED,
            ),
            (
                "ALTER TABLE params ALTER COLUMN b SET DATA TYPE BYTES(20)",
                ACCEPTED,
            ),
            (
                "ALTER TABLE params ALTER COLUMN b SET DATA TYPE BYTES",
                ACCEPTED,
            ),
            (
                "ALTER TABLE params ALTER COLUMN n SET DATA TYPE NUMERIC(12,8)",
                ACCEPTED,
            ),
            (
                "ALTER TABLE params ALTER COLUMN n SET DATA TYPE BIGNUMERIC(12,8)",
                ACCEPTED,
            ),
            (
                "ALTER TABLE params ALTER COLUMN n SET DATA TYPE BIGNUMERIC",
                ACCEPTED,
            ),
            (
                "ALTER TABLE params ALTER COLUMN s SET DATA TYPE STRING(9)",
                NARROWING,
            ),
            (
                "ALTER TABLE params ALTER COLUMN b SET DATA TYPE BYTES(9)",
                NARROWING,
            ),
            (
                "ALTER TABLE params ALTER COLUMN n SET DATA TYPE NUMERIC(10,8)",
                NARROWING,
            ),
            (
                "ALTER TABLE params ALTER COLUMN n SET DATA TYPE NUMERIC(12,4)",
                NARROWING,
            ),
            (
                "ALTER TABLE params ALTER COLUMN un SET DATA TYPE NUMERIC(12,8)",
                NARROWING,
            ),
        ],
    );
    let qualified = SimpleCatalog::new().with_table(SimpleTable::new(
        "params",
        vec![Column::new("n", Type::Numeric)],
    ));
    let error = rejected_against(
        &qualified,
        "ALTER TABLE project.dataset.params ALTER COLUMN n SET DATA TYPE NUMERIC(12,8)",
    );
    assert_eq!(error.message(), NARROWING);
    assert_eq!(
        error.object_path(),
        Some(["project", "dataset", "params"].map(Box::from).as_slice()),
    );
}

#[test]
fn a_rename_column_refusal_names_the_action_beside_it() {
    let agreeing = [
        ("SET OPTIONS(description='d')", "SET OPTIONS"),
        ("RENAME TO u", "RENAME TO"),
        ("ADD COLUMN b INT64", "ADD COLUMN"),
        ("DROP COLUMN Value", "DROP COLUMN"),
        ("ADD PRIMARY KEY (Key)", "ADD CONSTRAINT"),
        ("DROP CONSTRAINT c", "DROP CONSTRAINT"),
        ("DROP PRIMARY KEY", "DROP PRIMARY KEY"),
        ("SET DEFAULT COLLATE 'und:ci'", "SET DEFAULT COLLATE"),
        (
            "ALTER COLUMN Value SET OPTIONS(description='d')",
            "ALTER COLUMN SET OPTIONS",
        ),
        (
            "ALTER COLUMN Value DROP NOT NULL",
            "ALTER COLUMN DROP NOT NULL",
        ),
        (
            "ALTER COLUMN Value DROP DEFAULT",
            "ALTER COLUMN DROP DEFAULT",
        ),
        (
            "ALTER COLUMN Value SET DATA TYPE STRING",
            "ALTER COLUMN SET DATA TYPE",
        ),
        (
            "ALTER COLUMN Value SET DEFAULT 'x'",
            "ALTER COLUMN SET DEFAULT",
        ),
        (
            "ALTER COLUMN Value DROP GENERATED",
            "ALTER COLUMN DROP GENERATED",
        ),
        (
            "ALTER COLUMN Value SET GENERATED ALWAYS AS IDENTITY ()",
            "ALTER COLUMN SET GENERATED",
        ),
        ("ADD REPLICA r", "ADD REPLICA"),
        ("add replica r", "ADD replica"),
        ("DROP REPLICA r", "DROP REPLICA"),
        ("ALTER REPLICA r SET OPTIONS(a=1)", "ALTER REPLICA"),
    ]
    .map(|(action, written)| {
        (
            format!("ALTER TABLE KeyValue RENAME COLUMN Key TO a, {action}"),
            format!(
                "ALTER TABLE does not support combining {written} with RENAME COLUMN at [1:46]"
            ),
        )
    });
    assert_outcomes(
        &agreeing
            .each_ref()
            .map(|(sql, reply)| (sql, reply.as_str())),
    );
    // Upstream raises the combining gate first; BigQuery answers the action's own refusal.
    let diverging = [
        (
            "ALTER CONSTRAINT c SET OPTIONS(a=1)",
            "ALTER CONSTRAINT SET OPTIONS",
            "ALTER TABLE ALTER CONSTRAINT SET OPTIONS is not supported at [1:60]",
        ),
        (
            "ALTER CONSTRAINT c NOT ENFORCED",
            "ALTER CONSTRAINT [NOT] ENFORCED",
            "ALTER TABLE ALTER CONSTRAINT [NOT] ENFORCED is not supported at [1:60]",
        ),
        (
            "REBUILD",
            "REBUILD",
            "REBUILD not supported in ALTER TABLE at [1:60]",
        ),
        (
            "SET AS JSON '{}'",
            "SET AS",
            "ALTER TABLE SET AS is not supported at [1:60]",
        ),
    ]
    .map(|(action, written, service)| {
        (
            format!("ALTER TABLE KeyValue RENAME COLUMN Key TO a, {action}"),
            format!(
                "ALTER TABLE does not support combining {written} with RENAME COLUMN at [1:46]"
            ),
            service,
        )
    });
    assert_divergences(
        &diverging
            .each_ref()
            .map(|(sql, ours, service)| (sql.as_str(), ours.as_str(), *service)),
    );
}

#[test]
fn an_added_or_renamed_column_name_is_checked_after_other_rules() {
    use super::column_definitions::{CHANGE_HISTORY, INVALID_TAIL, RESERVED};
    let change = |name: &str| format!("Invalid field name \"{name}\". {CHANGE_HISTORY}");
    let system = |name: &str| format!("Invalid field name \"{name}\". {RESERVED}");
    let over_long = "a".repeat(301);
    let over_long_reserved = format!("_CHANGE_TYPE{}", "a".repeat(289));
    let invalid_and_over_long = format!("a.{}", "a".repeat(300));
    let cases: Vec<(String, String)> = vec![
        ("ALTER TABLE KeyValue ADD COLUMN `_CHANGE_TYPE` STRING".into(), change("_CHANGE_TYPE")),
        (
            "ALTER TABLE KeyValue ADD COLUMN t STRUCT<a INT64, `_change_type` INT64>".into(),
            change("_change_type"),
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN `_CHANGE_TYPE` STRING COLLATE 'und:ci'".into(),
            change("_CHANGE_TYPE"),
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN IF NOT EXISTS `_CHANGE_TYPE` STRING".into(),
            change("_CHANGE_TYPE"),
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN `__DREMEL_PK_MERGED_STRUCT_1` STRING".into(),
            system("__DREMEL_PK_MERGED_STRUCT_1"),
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN t STRUCT<`_FILE_x` INT64>".into(),
            system("_FILE_x"),
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN `_CHANGE_TYPE` STRING, ADD COLUMN `_FILE_x` INT64"
                .into(),
            change("_CHANGE_TYPE"),
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN `_FILE_x` INT64, ADD COLUMN `_CHANGE_TYPE` STRING"
                .into(),
            system("_FILE_x"),
        ),
        (
            "ALTER TABLE KeyValue DROP COLUMN Key, ADD COLUMN `_CHANGE_TYPE` STRING".into(),
            change("_CHANGE_TYPE"),
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN `_CHANGE_TYPE` STRING, \
             ALTER COLUMN Key SET DATA TYPE NUMERIC"
                .into(),
            change("_CHANGE_TYPE"),
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN IF NOT EXISTS Key STRUCT<`_CHANGE_TYPE` INT64>, \
             ADD COLUMN `_CHANGE_TYPE` STRING"
                .into(),
            change("_CHANGE_TYPE"),
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN `_CHANGE_TYPE` STRING, ADD COLUMN b INT64 NOT NULL"
                .into(),
            "Cannot add required fields to an existing schema. (field: b)".into(),
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN `_CHANGE_TYPE` STRING NOT NULL".into(),
            "Cannot add required fields to an existing schema. (field: _CHANGE_TYPE)".into(),
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN `_CHANGE_TYPE` STRING, \
             ADD COLUMN c ARRAY<INT64> NOT NULL"
                .into(),
            "NOT NULL cannot be applied to ARRAY field 'c'. NULL arrays are always stored as an \
             empty array."
                .into(),
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN `_CHANGE_TYPE` STRING, \
             ADD COLUMN c INT64 OPTIONS(labels = [('a', 'b')])"
                .into(),
            "Unsupported option 'labels' in OPTIONS for field c".into(),
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN `_CHANGE_TYPE` STRING, ADD COLUMN a INT64 DEFAULT 1"
                .into(),
            "Add field with default value to an existing table schema is not supported; Field: \
             a. You can achieve the same result by executing the following 3 statements: \n1. \
             ALTER TABLE my_table ADD COLUMN a; \n2. ALTER TABLE my_table ALTER COLUMN a SET \
             DEFAULT 1; \n3. UPDATE my_table SET a = 1 WHERE TRUE; \n"
                .into(),
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN `_CHANGE_TYPE` STRING, ADD COLUMN Key STRING".into(),
            "Column already exists: Key at [1:67]".into(),
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN `_CHANGE_TYPE` STRING, ADD COLUMN `_CHANGE_TYPE` INT64"
                .into(),
            "Duplicate column name _CHANGE_TYPE in ALTER TABLE ADD COLUMN at [1:67]".into(),
        ),
        ("ALTER TABLE KeyValue RENAME COLUMN Key TO `_CHANGE_TYPE`".into(), change("_CHANGE_TYPE")),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Key TO `_change_TYPEs`".into(),
            change("_change_TYPEs"),
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Key TO `_PARTITIONTIME`".into(),
            system("_PARTITIONTIME"),
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN IF EXISTS nope TO `_CHANGE_TYPE`".into(),
            change("_CHANGE_TYPE"),
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Key TO j, RENAME COLUMN j TO `_CHANGE_TYPE`".into(),
            change("_CHANGE_TYPE"),
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Key TO `_FILE_x`, \
             RENAME COLUMN Value TO `_CHANGE_TYPE`"
                .into(),
            system("_FILE_x"),
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Value TO `_CHANGE_TYPE`, \
             RENAME COLUMN Key TO `_FILE_x`"
                .into(),
            change("_CHANGE_TYPE"),
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Key TO `a.b`, RENAME COLUMN Value TO `_CHANGE_TYPE`"
                .into(),
            format!("Invalid field name \"a.b\". {INVALID_TAIL}"),
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Value TO `_CHANGE_TYPE`, RENAME COLUMN Key TO `a.b`"
                .into(),
            change("_CHANGE_TYPE"),
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Key TO `a😀b`".into(),
            format!("Invalid field name \"a😀b\". {INVALID_TAIL}"),
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN IF EXISTS nope TO `a.b`".into(),
            format!("Invalid field name \"a.b\". {INVALID_TAIL}"),
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Key TO `_CHANGE_TYPE.x`".into(),
            format!("Invalid field name \"_CHANGE_TYPE.x\". {INVALID_TAIL}"),
        ),
        (
            format!("ALTER TABLE KeyValue RENAME COLUMN Key TO `{invalid_and_over_long}`"),
            format!("Invalid field name \"{invalid_and_over_long}\". {INVALID_TAIL}"),
        ),
        (
            format!("ALTER TABLE KeyValue RENAME COLUMN Key TO `{over_long}`"),
            format!(
                "Invalid field name \"{over_long}\". Fields must contain only letters, numbers, \
                 and underscores, start with a letter or underscore, and be at most 300 \
                 characters long."
            ),
        ),
        (
            format!("ALTER TABLE KeyValue RENAME COLUMN Key TO `{over_long_reserved}`"),
            format!(
                "Invalid field name \"{over_long_reserved}\". Fields must contain only letters, \
                 numbers, and underscores, start with a letter or underscore, and be at most 300 \
                 characters long."
            ),
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN nope TO `_CHANGE_TYPE`".into(),
            "ALTER TABLE RENAME COLUMN not found: nope at [1:36]".into(),
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Key TO `_CHANGE_TYPE`, RENAME COLUMN nope TO j"
                .into(),
            "ALTER TABLE RENAME COLUMN not found: nope at [1:73]".into(),
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN IF NOT EXISTS Key STRUCT<`_CHANGE_TYPE` INT64>".into(),
            ACCEPTED.into(),
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN IF NOT EXISTS key STRUCT<`_FILE_x` INT64>".into(),
            ACCEPTED.into(),
        ),
        (
            "ALTER TABLE KeyValue DROP COLUMN Key, \
             ADD COLUMN IF NOT EXISTS Key STRUCT<`_CHANGE_TYPE` INT64>"
                .into(),
            ACCEPTED.into(),
        ),
        ("ALTER TABLE KeyValue RENAME COLUMN Key TO `_CHANGE`".into(), ACCEPTED.into()),
        (
            format!("ALTER TABLE KeyValue RENAME COLUMN Key TO `{}`", "é".repeat(300)),
            ACCEPTED.into(),
        ),
    ];
    let cases: Vec<(&str, &str)> = cases
        .iter()
        .map(|(sql, reply)| (sql.as_str(), reply.as_str()))
        .collect();
    // An ADD COLUMN IF NOT EXISTS naming a column the table held before the statement is exempt
    // from the reserved prefixes, a DROP COLUMN beside it notwithstanding; a RENAME COLUMN IF
    // EXISTS naming a missing column is not.
    assert_outcomes(&cases);
}

#[test]
fn a_computed_rounding_mode_leaves_later_refusals_unsupported() {
    // BigQuery evaluates the mode first in either order; a catalog without a DDL option
    // evaluator leaves it unknown.
    const UNEVALUATED: &str = "unsupported: a rejection that depends on an option value computed \
                               by an expression the catalog did not evaluate";
    const REPEATED: &str = "Field X already exists in schema";
    assert_divergences(&[
        (
            "ALTER TABLE KeyValue ADD COLUMN zq_r NUMERIC \
             OPTIONS(rounding_mode = CONCAT('ROUND_HALF_', 'EVEN')), \
             ADD COLUMN zq_s STRUCT<x INT64, X INT64>",
            UNEVALUATED,
            REPEATED,
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN zq_s STRUCT<x INT64, X INT64>, \
             ADD COLUMN zq_r NUMERIC OPTIONS(rounding_mode = CONCAT('ROUND_HALF_', 'EVEN'))",
            UNEVALUATED,
            REPEATED,
        ),
    ]);
}

#[test]
fn alter_table_if_exists_refuses_schema_and_constraint_changes() {
    // The first schema or constraint change picks the sentence; it answers before a missing
    // table, a missing column, or mixed action classes.
    const SCHEMA: &str =
        "ALTER TABLE with schema changes does not support IF EXISTS clause at [1:1]";
    const CONSTRAINT: &str =
        "ALTER TABLE with constraint changes does not support IF EXISTS clause at [1:1]";
    assert_outcomes(&[
        ("ALTER TABLE IF EXISTS KeyValue DROP COLUMN Key", SCHEMA),
        (
            "ALTER TABLE IF EXISTS KeyValue ALTER COLUMN Key SET DATA TYPE NUMERIC",
            SCHEMA,
        ),
        (
            "ALTER TABLE IF EXISTS KeyValue DROP PRIMARY KEY, ADD COLUMN bar STRING",
            CONSTRAINT,
        ),
        (
            "ALTER TABLE IF EXISTS nope ADD PRIMARY KEY (x) NOT ENFORCED",
            CONSTRAINT,
        ),
        (
            "ALTER TABLE IF EXISTS nope ADD FOREIGN KEY (x) REFERENCES KeyValue(nosuch) NOT \
             ENFORCED",
            CONSTRAINT,
        ),
        (
            "ALTER TABLE IF EXISTS KeyValue DROP PRIMARY KEY, SET OPTIONS(description=\"a\")",
            CONSTRAINT,
        ),
    ]);
}

#[test]
fn alter_table_mixing_names_each_action_class_in_order() {
    assert_outcomes(&[
        (
            "ALTER TABLE KeyValue ADD COLUMN bar STRING, RENAME TO foo",
            "ALTER TABLE does not support mixing \
             {{ADD | DROP | RENAME} COLUMN | ALTER COLUMN SET DATA TYPE} and RENAME TO actions",
        ),
        (
            "ALTER TABLE KeyValue SET DEFAULT COLLATE 'und:ci', ADD COLUMN bar STRING",
            "ALTER TABLE does not support mixing SET DEFAULT COLLATE and \
             {{ADD | DROP | RENAME} COLUMN | ALTER COLUMN SET DATA TYPE} actions",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN Key SET OPTIONS(description='d'), RENAME TO foo",
            "ALTER TABLE does not support mixing ALTER COLUMN {OPTIONS | DROP NOT NULL | \
             SET DEFAULT | DROP DEFAULT | DROP GENERATED | SET GENERATED} and RENAME TO actions",
        ),
        (
            "ALTER TABLE KeyValue SET OPTIONS(description='d'), RENAME TO foo, \
             ADD COLUMN bar STRING",
            "ALTER TABLE does not support mixing SET OPTIONS and RENAME TO and \
             {{ADD | DROP | RENAME} COLUMN | ALTER COLUMN SET DATA TYPE} actions",
        ),
    ]);
    assert_outcomes(&[(
        "ALTER TABLE KeyValue DROP PRIMARY KEY, SET OPTIONS(description=\"a\")",
        "ALTER TABLE does not support mixing {ADD | DROP} {CONSTRAINT | PRIMARY KEY} and SET \
         OPTIONS actions",
    )]);
}

#[test]
fn each_alter_object_resolves_into_its_own_node() {
    // Only a TABLE's SET OPTIONS list collapses into AlterTableSetOptionsStmt, merging the
    // option lists; a connection name carries its location.
    for (sql, node) in [
        (
            "ALTER EXTERNAL SCHEMA es SET OPTIONS(description = 'd')",
            "AlterExternalSchemaStmt es",
        ),
        (
            "ALTER CONNECTION `us.c` SET OPTIONS(description = 'd')",
            "AlterConnectionStmt us.c",
        ),
        (
            "ALTER MODEL IF EXISTS m SET OPTIONS(description = 'd')",
            "AlterModelStmt m IF EXISTS",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(description = 'd')",
            "AlterSchemaStmt s",
        ),
        (
            "ALTER TABLE KeyValue SET OPTIONS(description = 'a', labels = [('a', 'b')])",
            "AlterTableSetOptionsStmt KeyValue",
        ),
    ] {
        assert_eq!(resolved(sql).lines().next(), Some(node), "for `{sql}`");
    }
}

#[test]
fn a_table_only_action_is_refused_on_other_objects() {
    // Measured 2026-12-05: each refusal is positioned at its action.
    assert_outcomes(&[
        (
            "ALTER MODEL m DROP CONSTRAINT c",
            "ALTER MODEL does not support DROP CONSTRAINT at [1:15]",
        ),
        (
            "ALTER MODEL m DROP PRIMARY KEY",
            "ALTER MODEL does not support DROP PRIMARY KEY at [1:15]",
        ),
        (
            "ALTER MODEL m ADD CONSTRAINT c FOREIGN KEY (a) REFERENCES KeyValue(Key) NOT ENFORCED",
            "ALTER MODEL does not support ADD CONSTRAINT at [1:15]",
        ),
        (
            "ALTER MODEL m ADD REPLICA r OPTIONS(a = 1)",
            "ALTER MODEL does not support ADD REPLICA at [1:15]",
        ),
        (
            "ALTER MODEL m SET OPTIONS(description = 'd'), DROP CONSTRAINT c",
            "ALTER MODEL does not support DROP CONSTRAINT at [1:47]",
        ),
        (
            "ALTER MATERIALIZED VIEW KeyValue ALTER COLUMN Key SET OPTIONS(description = 'd')",
            "ALTER MATERIALIZED VIEW does not support ALTER COLUMN SET OPTIONS at [1:34]",
        ),
        (
            "ALTER MATERIALIZED VIEW IF EXISTS nope ALTER COLUMN Key SET OPTIONS(description='d')",
            "ALTER MATERIALIZED VIEW does not support ALTER COLUMN SET OPTIONS at [1:40]",
        ),
    ]);
}

#[test]
fn alter_view_refuses_column_and_rename_actions_first() {
    assert_outcomes(&[
        (
            "ALTER VIEW v ADD COLUMN c INT64",
            "ADD COLUMN not supported in ALTER VIEW at [1:14]",
        ),
        (
            "ALTER VIEW v DROP COLUMN c",
            "DROP COLUMN not supported in ALTER VIEW at [1:14]",
        ),
        (
            "ALTER VIEW v RENAME COLUMN c TO d",
            "ALTER COLUMN RENAME COLUMN not supported in ALTER VIEW at [1:14]",
        ),
        (
            "ALTER VIEW v ALTER COLUMN c SET DATA TYPE INT64",
            "ALTER COLUMN SET DATA TYPE not supported in ALTER VIEW at [1:14]",
        ),
        (
            "ALTER VIEW v ALTER COLUMN c DROP NOT NULL",
            "ALTER COLUMN DROP NOT NULL not supported in ALTER VIEW at [1:14]",
        ),
        (
            "ALTER VIEW v ALTER COLUMN c SET DEFAULT 1",
            "ALTER COLUMN SET DEFAULT not supported in ALTER VIEW at [1:14]",
        ),
        (
            "ALTER VIEW v ALTER COLUMN c DROP DEFAULT",
            "ALTER COLUMN DROP DEFAULT not supported in ALTER VIEW at [1:14]",
        ),
        (
            "ALTER VIEW v SET DEFAULT COLLATE 'unicode:ci'",
            "SET DEFAULT COLLATE not supported in ALTER VIEW at [1:14]",
        ),
        (
            "ALTER VIEW v RENAME TO w",
            "RENAME TO not supported in ALTER VIEW at [1:14]",
        ),
        (
            "ALTER VIEW v ALTER COLUMN c DROP GENERATED",
            "ALTER COLUMN DROP GENERATED not supported in ALTER VIEW at [1:14]",
        ),
        (
            "ALTER VIEW v SET OPTIONS(description = 'a'), RENAME COLUMN c TO d",
            "ALTER COLUMN RENAME COLUMN not supported in ALTER VIEW at [1:46]",
        ),
        (
            "ALTER VIEW KeyValue DROP PRIMARY KEY, ADD COLUMN b INT64",
            "ADD COLUMN not supported in ALTER VIEW at [1:39]",
        ),
        (
            "ALTER VIEW KeyValue SET OPTIONS(nosuch = 1), ADD COLUMN b INT64",
            "ADD COLUMN not supported in ALTER VIEW at [1:46]",
        ),
    ]);
}

#[test]
fn the_service_returns_the_alter_errors_analysis_reports_before_names() {
    for (sql, if_exists, view_action) in [
        (
            "ALTER TABLE IF EXISTS nope DROP COLUMN c",
            Some("ALTER TABLE with schema changes does not support IF EXISTS clause at [1:1]"),
            None,
        ),
        (
            "ALTER VIEW nope ADD COLUMN c INT64",
            None,
            Some("ADD COLUMN not supported in ALTER VIEW at [1:17]"),
        ),
        (
            "ALTER TABLE IF EXISTS nope SET OPTIONS(description = 'd')",
            None,
            None,
        ),
        ("SELECT 1", None, None),
    ] {
        let statement = bigquerysql::parse(sql).expect("parses");
        let render = |error: Option<bigquerysql::Error>| error.map(|error| error.to_string());
        let if_exists_error = bigquerysql::service::alter_table_if_exists_error(&statement, sql);
        let view_action_error = bigquerysql::service::alter_view_action_error(&statement, sql);
        assert_eq!(
            render(if_exists_error),
            if_exists.map(str::to_owned),
            "for `{sql}`"
        );
        assert_eq!(
            render(view_action_error),
            view_action.map(str::to_owned),
            "for `{sql}`"
        );
        if let Some(expected) = if_exists.or(view_action) {
            assert_eq!(rejected(sql).to_string(), expected, "for `{sql}`");
        }
    }
}

fn unported_gate(object: &str, action: &str) -> String {
    format!(
        "unsupported: `ALTER {object} ... {action}` (GoogleSQL rejects it as `ALTER {object} does \
         not support {action}`, while BigQuery rejects it with a different message)"
    )
}

#[test]
fn alter_actions_with_unknown_bigquery_wording_are_unsupported() {
    assert_unsupported(&[
        "ALTER VIEW v REBUILD",
        "ALTER SCHEMA s ADD COLUMN c INT64",
        "ALTER SCHEMA s RENAME TO s2",
        "ALTER SCHEMA s SET AS JSON '{}'",
        "ALTER EXTERNAL SCHEMA es SET DEFAULT COLLATE 'unicode:ci'",
        "ALTER EXTERNAL SCHEMA es RENAME TO es2",
        "ALTER CONNECTION c ALTER COLUMN x SET OPTIONS(description = 'd')",
        "ALTER MODEL m ADD COLUMN c INT64",
        "ALTER MODEL m RENAME TO m2",
        "ALTER MODEL m SET DEFAULT COLLATE 'unicode:ci'",
        "ALTER VIEW v ALTER COLUMN c SET GENERATED ALWAYS AS IDENTITY ()",
        "ALTER MATERIALIZED VIEW KeyValue ALTER COLUMN Key DROP GENERATED",
        "ALTER SCHEMA s ALTER COLUMN c DROP GENERATED",
        "ALTER EXTERNAL SCHEMA es ALTER COLUMN c DROP GENERATED",
        "ALTER MODEL m ALTER COLUMN c DROP GENERATED",
        "ALTER MODEL m SET OPTIONS(description = 'a'), RENAME COLUMN c TO d",
        "ALTER SCHEMA s SET OPTIONS(description = 'a'), RENAME COLUMN c TO d",
    ]);
    // BigQuery's positions are for the statements asked with qualified names.
    let gates = [
        (
            "ALTER VIEW v SET AS JSON '{}'",
            unported_gate("VIEW", "SET AS"),
            "ALTER VIEW SET AS is not supported at [1:36]",
        ),
        (
            "ALTER SCHEMA s ALTER COLUMN c SET OPTIONS(description = 'd')",
            unported_gate("SCHEMA", "ALTER COLUMN SET OPTIONS"),
            "ALTER COLUMN SET OPTIONS not supported in ALTER SCHEMA at [1:25]",
        ),
        (
            "ALTER MODEL m REBUILD",
            unported_gate("MODEL", "REBUILD"),
            "REBUILD not supported in ALTER MODEL at [1:48]",
        ),
        (
            "ALTER TABLE t REBUILD",
            unported_gate("TABLE", "REBUILD"),
            "REBUILD not supported in ALTER TABLE at [1:48]",
        ),
        (
            "ALTER TABLE t SET AS JSON '{}'",
            unported_gate("TABLE", "SET AS"),
            "ALTER TABLE SET AS is not supported at [1:48]",
        ),
        (
            "ALTER MODEL m ALTER COLUMN c SET GENERATED ALWAYS AS IDENTITY ()",
            unported_gate("MODEL", "ALTER COLUMN SET GENERATED"),
            "ALTER COLUMN SET GENERATED not supported in ALTER MODEL at [1:48]",
        ),
    ];
    assert_divergences(
        &gates
            .each_ref()
            .map(|(sql, ours, service)| (*sql, ours.as_str(), *service)),
    );
}

#[test]
fn a_set_options_before_another_action_is_refused() {
    // CONNECTION is stricter, refusing every list that is not exactly one SET OPTIONS.
    let connection = "ALTER CONNECTION supports only one SET OPTIONS() clause, which can \
                      contain multiple option assignments";
    let schema = "ALTER SCHEMA supports only one SET OPTIONS or SET DEFAULT COLLATE action";
    let external_schema = "ALTER EXTERNAL SCHEMA supports only one SET OPTIONS action";
    assert_outcomes(&[
        (
            "ALTER MATERIALIZED VIEW KeyValue SET OPTIONS(description = 'a'), \
             SET OPTIONS(description = 'b')",
            "ALTER MATERIALIZED_VIEW supports only one SET OPTIONS action",
        ),
        (
            "ALTER SCHEMA s SET OPTIONS(description = 'a'), SET DEFAULT COLLATE 'unicode:ci'",
            schema,
        ),
        (
            "ALTER EXTERNAL SCHEMA es SET OPTIONS(description = 'a'), \
             SET OPTIONS(description = 'b')",
            external_schema,
        ),
        (
            "ALTER MODEL m SET OPTIONS(description = 'a'), SET OPTIONS(description = 'b')",
            "ALTER MODEL supports only one SET OPTIONS action",
        ),
        (
            "ALTER CONNECTION c SET OPTIONS(description = 'a'), SET OPTIONS(description = 'b')",
            connection,
        ),
        (
            "ALTER SCHEMA KeyValue SET OPTIONS(description = 'a'), DROP PRIMARY KEY",
            schema,
        ),
        (
            "ALTER EXTERNAL SCHEMA KeyValue SET OPTIONS(description = 'a'), DROP CONSTRAINT c",
            external_schema,
        ),
        ("ALTER CONNECTION KeyValue DROP CONSTRAINT c", connection),
        ("ALTER CONNECTION KeyValue DROP PRIMARY KEY", connection),
        (
            "ALTER CONNECTION KeyValue DROP CONSTRAINT c, SET OPTIONS(description = 'a')",
            connection,
        ),
    ]);
    // A SCHEMA's rule is ordered, not a count.
    for sql in [
        "ALTER SCHEMA s SET DEFAULT COLLATE 'und:ci', SET OPTIONS(description = 'd')",
        "ALTER SCHEMA s SET DEFAULT COLLATE 'und:ci', SET DEFAULT COLLATE 'und:ci'",
    ] {
        assert_eq!(
            resolved(sql).lines().next(),
            Some("AlterSchemaStmt s"),
            "for `{sql}`"
        );
    }
    const INTERNAL: &str = "An internal error occurred and the request could not be completed. \
                            ... Error: 80038528";
    assert_divergences(&[
        ("ALTER SCHEMA KeyValue DROP PRIMARY KEY", ACCEPTED, INTERNAL),
        (
            "ALTER SCHEMA KeyValue DROP CONSTRAINT c, SET OPTIONS(description = 'a')",
            ACCEPTED,
            INTERNAL,
        ),
        (
            "ALTER EXTERNAL SCHEMA KeyValue DROP CONSTRAINT c",
            ACCEPTED,
            INTERNAL,
        ),
    ]);
}

#[test]
fn a_view_mixing_two_action_classes_is_refused() {
    // The sentence names the object. A constraint action beside SET OPTIONS is the only
    // two-class list a MATERIALIZED VIEW carries; IF EXISTS keeps the constraint action's table
    // lookup from answering first.
    assert_outcomes(&[
        (
            "ALTER VIEW KeyValue SET OPTIONS(description = 'a'), \
             ALTER COLUMN Key SET OPTIONS(description = 'b')",
            "ALTER VIEW does not support mixing SET OPTIONS and ALTER COLUMN {OPTIONS | \
             DROP NOT NULL | SET DEFAULT | DROP DEFAULT | DROP GENERATED | SET GENERATED} actions",
        ),
        (
            "ALTER MATERIALIZED VIEW IF EXISTS KeyValue SET OPTIONS(description = 'a'), DROP \
                 CONSTRAINT c",
            "ALTER MATERIALIZED VIEW does not support mixing SET OPTIONS and \
                 {ADD | DROP} {CONSTRAINT | PRIMARY KEY} actions",
        ),
        (
            "ALTER MATERIALIZED VIEW IF EXISTS KeyValue DROP CONSTRAINT c, SET \
                 OPTIONS(description = 'a')",
            "ALTER MATERIALIZED VIEW does not support mixing \
                 {ADD | DROP} {CONSTRAINT | PRIMARY KEY} and SET OPTIONS actions",
        ),
        (
            "ALTER MATERIALIZED VIEW IF EXISTS KeyValue SET OPTIONS(description = 'a'), \
                 SET OPTIONS(description = 'b'), DROP CONSTRAINT c",
            "ALTER MATERIALIZED VIEW does not support mixing SET OPTIONS and \
                 {ADD | DROP} {CONSTRAINT | PRIMARY KEY} actions",
        ),
        (
            "ALTER VIEW IF EXISTS KeyValue SET OPTIONS(description = 'a'), DROP CONSTRAINT c",
            "ALTER VIEW does not support mixing SET OPTIONS and \
                 {ADD | DROP} {CONSTRAINT | PRIMARY KEY} actions",
        ),
    ]);
    assert_eq!(
        resolved(
            "ALTER VIEW KeyValue ALTER COLUMN Key SET OPTIONS(description = 'a'), \
             ALTER COLUMN Value SET OPTIONS(description = 'b')"
        )
        .lines()
        .next(),
        Some("AlterViewStmt KeyValue"),
    );
}

#[test]
fn a_view_constraint_action_finds_no_table() {
    // Whatever the path names, unless an ALTER COLUMN action in the list found the view first.
    assert_outcomes(&[
        (
            "ALTER VIEW KeyValue DROP PRIMARY KEY",
            "Table not found: KeyValue at [1:12]",
        ),
        (
            "ALTER VIEW KeyValue DROP CONSTRAINT c, SET OPTIONS(nosuch = 1)",
            "Table not found: KeyValue at [1:12]",
        ),
        (
            "ALTER VIEW KeyValue SET OPTIONS(description = 'a'), DROP CONSTRAINT c",
            "Table not found: KeyValue at [1:12]",
        ),
        (
            "ALTER VIEW KeyValue ADD PRIMARY KEY (Key) NOT ENFORCED OPTIONS(nosuch = 1)",
            "Table not found: KeyValue at [1:12]",
        ),
        (
            "ALTER VIEW KeyValue ADD FOREIGN KEY (Key, Value) REFERENCES KeyValue(Key) NOT \
                 ENFORCED",
            "Table not found: KeyValue at [1:12]",
        ),
        (
            "ALTER VIEW IF EXISTS KeyValue ADD FOREIGN KEY (Key) REFERENCES KeyValue(Key) NOT \
                 ENFORCED",
            "Table not found: KeyValue at [1:64]",
        ),
        (
            "ALTER VIEW IF EXISTS KeyValue ADD PRIMARY KEY (Key) NOT ENFORCED",
            "A path_expression is required for ADD PRIMARY KEY actions at [1:31]",
        ),
        (
            "ALTER VIEW KeyValue SET OPTIONS(nosuch = 1), DROP PRIMARY KEY",
            "Unknown option: nosuch at [1:33]",
        ),
        (
            "ALTER VIEW KeyValue DROP PRIMARY KEY, ALTER COLUMN nosuch SET \
                 OPTIONS(description = 'a')",
            "Column not found: nosuch at [1:52]",
        ),
        (
            "ALTER VIEW KeyValue ALTER COLUMN Key SET OPTIONS(description = 'a'), ADD PRIMARY \
                 KEY (nosuch) NOT ENFORCED",
            "Unsupported primary key column nosuch either does not exist or is a pseudocolumn \
                 at [1:87]",
        ),
        (
            "ALTER VIEW KeyValue ALTER COLUMN Key SET OPTIONS(description = 'a'), ADD FOREIGN \
                 KEY (Key) REFERENCES KeyValue(Key) NOT ENFORCED",
            "Table not found: KeyValue at [1:103]",
        ),
        (
            "ALTER VIEW KeyValue DROP PRIMARY KEY, ALTER CONSTRAINT c SET \
                 OPTIONS(description = 'a')",
            "ALTER VIEW ALTER CONSTRAINT SET OPTIONS is not supported at [1:39]",
        ),
        (
            "ALTER VIEW KeyValue ALTER CONSTRAINT c NOT ENFORCED",
            "ALTER VIEW ALTER CONSTRAINT [NOT] ENFORCED is not supported at [1:21]",
        ),
    ]);
    // So does a MATERIALIZED VIEW's, and every object but a table finds no referenced table.
    assert_outcomes(&[
        (
            "ALTER MATERIALIZED VIEW KeyValue DROP CONSTRAINT c",
            "Table not found: KeyValue at [1:25]",
        ),
        (
            "ALTER MATERIALIZED VIEW IF EXISTS KeyValue ADD FOREIGN KEY (a, b) REFERENCES \
                 KeyValue(Key) NOT ENFORCED",
            "Table not found: KeyValue at [1:78]",
        ),
        (
            "ALTER CONNECTION IF EXISTS c ADD FOREIGN KEY (a) REFERENCES KeyValue(Key) NOT \
                 ENFORCED",
            "Table not found: KeyValue at [1:61]",
        ),
    ]);
    assert_unsupported(&[
        "ALTER MATERIALIZED VIEW IF EXISTS KeyValue DROP CONSTRAINT c",
        "ALTER VIEW IF EXISTS KeyValue DROP PRIMARY KEY",
        "ALTER VIEW IF EXISTS KeyValue DROP CONSTRAINT c, DROP PRIMARY KEY",
    ]);
}

#[test]
fn other_invalid_alter_actions_are_rejected() {
    assert_outcomes(&[
        (
            "CREATE VIEW v AS SELECT 1",
            "CREATE VIEW columns must be named, but column 1 has no name at [1:18]",
        ),
        (
            "CREATE VIEW v (a, b) AS SELECT Key FROM KeyValue",
            "The number of view column names (2) must be equal to the number of columns \
             from the view query (1) at [1:15]",
        ),
        (
            "CREATE VIEW v AS SELECT Key, Key FROM KeyValue",
            "CREATE VIEW has columns with duplicate name Key at [1:18]",
        ),
        (
            "CREATE VIEW v (`$x`) AS SELECT Key FROM KeyValue",
            "Illegal column name: $x at [1:16]",
        ),
        (
            "CREATE OR REPLACE VIEW IF NOT EXISTS v AS SELECT 1 AS a",
            "CREATE VIEW cannot have both OR REPLACE and IF NOT EXISTS at [1:1]",
        ),
        (
            "ALTER TABLE nosuchtable DROP PRIMARY KEY",
            "Table not found: nosuchtable at [1:13]",
        ),
        (
            "ALTER TABLE KeyValue ADD PRIMARY KEY (nosuch) NOT ENFORCED",
            "Unsupported primary key column nosuch either does not exist or is a \
             pseudocolumn at [1:39]",
        ),
        (
            "ALTER TABLE KeyValue ADD PRIMARY KEY (Key) NOT ENFORCED, ADD PRIMARY KEY (Value) NOT \
             ENFORCED",
            "ALTER TABLE only supports one ADD PRIMARY KEY action at [1:58]",
        ),
        (
            "ALTER TABLE KeyValue ADD FOREIGN KEY (Key) REFERENCES KeyValue(nosuch) NOT ENFORCED",
            "Column name nosuch not found in KeyValue at [1:64]",
        ),
        (
            "CREATE TABLE t (a ARRAY<ARRAY<INT64>>)",
            "Arrays of arrays are not supported at [1:19]",
        ),
        (
            "CREATE TABLE t (a STRUCT<x ARRAY<ARRAY<INT64>>>)",
            "Arrays of arrays are not supported at [1:28]",
        ),
    ]);
}

#[test]
fn the_if_exists_refusal_skips_an_unresolved_alter_kind() {
    for sql in [
        "ALTER DATABASE d SET OPTIONS(description = 'x')",
        "ALTER DATABASE IF EXISTS d DROP COLUMN c",
        "ALTER SEQUENCE IF EXISTS s SET OPTIONS(description = 'x')",
        "ALTER APPROX VIEW IF EXISTS v SET OPTIONS(description = 'x')",
    ] {
        let statement = bigquerysql::parse(sql).expect("parses");
        assert!(
            bigquerysql::service::alter_table_if_exists_error(&statement, sql).is_none(),
            "for `{sql}`"
        );
        assert_eq!(
            rejected(sql).message(),
            format!(
                "Statement not supported: {}",
                match &statement.kind {
                    bigquerysql::ast::StatementKind::Alter(alter) => alter.kind.node_name(),
                    _ => unreachable!("an ALTER statement parses as one"),
                }
            ),
            "for `{sql}`",
        );
    }
}

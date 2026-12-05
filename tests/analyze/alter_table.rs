use super::reply;
use super::{
    ACCEPTED_OUTRIGHT, assert_messages_with_evidence, assert_replies_against,
    assert_service_replies_with_evidence, assert_unsupported, assert_upstream_replies, catalog,
    err, resolved,
};
use bigquerysql::{
    Column, ParameterBound, SimpleCatalog, SimpleTable, StructField, Type, TypeParameterTree,
    TypeParameters, analyze,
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
fn each_alter_table_column_action_has_a_compact_rendering_of_its_own() {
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
            "{sql}",
        );
    }
}

#[test]
fn an_alter_column_option_name_and_a_default_collation_are_not_refused_yet() {
    assert_eq!(
        analyze(
            "ALTER TABLE KeyValue ALTER COLUMN Value SET DATA TYPE STRING COLLATE 'zzz'",
            &catalog()
        )
        .unwrap_err()
        .bigquery_string(),
        "Collation 'zzz' is unsupported.",
    );
    for (sql, reply) in [
        (
            "ALTER TABLE KeyValue ALTER COLUMN Value SET OPTIONS(friendly_name='x')",
            "Unsupported option 'friendly_name' in ALTER COLUMN options",
        ),
        (
            "ALTER TABLE KeyValue SET DEFAULT COLLATE 'zzz'",
            "Collation 'zzz' is unsupported.",
        ),
    ] {
        assert!(
            analyze(sql, &catalog()).is_ok(),
            "{sql}\nupstream and this port resolve it; the service answers `{reply}` \
             (dry run 2026-08-01 against sq_scratch.sweep), a refusal no post-resolver rule \
             raises yet",
        );
    }
    assert_eq!(
        analyze(
            "ALTER TABLE KeyValue ADD COLUMN c STRING OPTIONS(friendly_name='x')",
            &catalog(),
        )
        .unwrap_err()
        .bigquery_string(),
        "Unsupported option 'friendly_name' in OPTIONS for field c",
        "the option-value traversal now reaches the measured ADD COLUMN option-name rule"
    );
}

#[test]
fn the_alter_table_column_rejections_are_upstreams_own() {
    assert_upstream_replies(&[
        (
            "ALTER TABLE KeyValue ADD COLUMN Key STRING",
            "ERROR: Column already exists: Key [at 1:33]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN bar INT64, ADD COLUMN bar INT64",
            "ERROR: Duplicate column name bar in ALTER TABLE ADD COLUMN [at 1:55]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN bar STRING FILL USING Key",
            "ERROR: ALTER TABLE ADD COLUMN with FILL USING is not supported yet [at 1:55]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN bar STRING PRIMARY KEY",
            "ERROR: ALTER TABLE ADD COLUMN does not support primary key attribute (column: bar) \
             [at 1:33]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN bar STRING REFERENCES t (x)",
            "ERROR: ALTER TABLE ADD COLUMN does not support foreign key attribute (column: bar) \
             [at 1:33]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN bar STRING PRECEDING Key",
            "ERROR: ALTER TABLE ADD COLUMN with column position is not supported (column: bar) \
             [at 1:44]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN bar STRING NOT NULL",
            "ERROR: Cannot add required fields to an existing schema. (field: bar)",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN bar ARRAY<INT64> NOT NULL",
            "ERROR: NOT NULL cannot be applied to ARRAY field 'bar'. NULL arrays are always \
             stored as an empty array.",
        ),
        (
            "ALTER TABLE KeyValue DROP COLUMN nope",
            "ERROR: Column not found: nope [at 1:34]",
        ),
        (
            "ALTER TABLE KeyValue DROP COLUMN Key, DROP COLUMN Key",
            "ERROR: ALTER TABLE DROP COLUMN cannot drop column Key multiple times [at 1:51]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN a STRING, DROP COLUMN a",
            "ERROR: Column a cannot be added and dropped by the same ALTER TABLE statement \
             [at 1:55]",
        ),
        (
            "ALTER TABLE PassthroughTableWithPseudoColumn DROP COLUMN _PSEUDO",
            "ERROR: ALTER TABLE DROP COLUMN cannot drop pseudo-column _PSEUDO [at 1:58]",
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN nope TO k2",
            "ERROR: ALTER TABLE RENAME COLUMN not found: nope [at 1:36]",
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Key TO Value",
            "ERROR: Column already exists: Value [at 1:43]",
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Key TO a, RENAME COLUMN Key TO b",
            "ERROR: Column Key has been renamed in a previous alter action [at 1:60]",
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Key TO a, RENAME COLUMN Value TO a",
            "ERROR: Another column was renamed to a in a previous command of the same ALTER \
             TABLE statement [at 1:69]",
        ),
        (
            "ALTER TABLE KeyValue RENAME COLUMN Key TO a, ADD COLUMN b INT64",
            "ERROR: ALTER TABLE does not support combining ADD COLUMN with RENAME COLUMN \
             [at 1:46]",
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN b INT64, RENAME COLUMN Key TO a",
            "ERROR: ALTER TABLE does not support combining RENAME COLUMN with other alter \
             actions [at 1:42]",
        ),
        (
            "ALTER TABLE KeyValue RENAME TO a, RENAME TO b",
            "ERROR: Multiple RENAME TO actions are not supported [at 1:35]",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN nope SET OPTIONS(description='d')",
            "ERROR: Column not found: nope [at 1:35]",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN nope SET DATA TYPE NUMERIC",
            "ERROR: Column not found: nope [at 1:22]",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN Key SET DATA TYPE STRING",
            "ERROR: ALTER TABLE ALTER COLUMN SET DATA TYPE requires that the existing column \
             type (INT64) is assignable to the new type (STRING) [at 1:22]",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN Key SET DATA TYPE INT64 NOT NULL",
            "ERROR: For ALTER TABLE ALTER COLUMN SET DATA TYPE, the updated data type cannot \
             contain NOT NULL [at 1:53]",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN Key SET DATA TYPE INT64 OPTIONS(description='d')",
            "ERROR: For ALTER TABLE ALTER COLUMN SET DATA TYPE, the updated data type cannot \
             contain OPTIONS [at 1:53]",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN nope DROP GENERATED",
            "ERROR: Column not found: nope [at 1:35]",
        ),
        (
            "ALTER TABLE KeyValue ALTER COLUMN Key SET GENERATED ALWAYS AS IDENTITY ()",
            "ERROR: ALTER TABLE does not support ALTER COLUMN SET GENERATED [at 1:22]",
        ),
    ]);
}

#[test]
fn set_data_type_carries_and_validates_parameters_at_every_type_depth() {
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
    let statement = analyze(
        "ALTER TABLE parameterized ALTER COLUMN s SET DATA TYPE \
         STRUCT<a NUMERIC, b STRING(7)>",
        &catalog,
    )
    .unwrap()
    .into_statement();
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
    analyze(
        "ALTER TABLE parameterized ALTER COLUMN a SET DATA TYPE ARRAY<STRING(7)>",
        &catalog,
    )
    .expect("ARRAY element parameters may widen even though its element type may not change");
    for sql in [
        "ALTER TABLE parameterized ALTER COLUMN s SET DATA TYPE \
         STRUCT<a NUMERIC, b STRING(4)>",
        "ALTER TABLE parameterized ALTER COLUMN u SET DATA TYPE \
         STRUCT<a NUMERIC, b STRING(7)>",
        "ALTER TABLE parameterized ALTER COLUMN r SET DATA TYPE STRUCT<x FLOAT64>",
        "ALTER TABLE parameterized ALTER COLUMN ar SET DATA TYPE \
         ARRAY<STRUCT<b STRING(4)>>",
    ] {
        assert_eq!(
            analyze(sql, &catalog).unwrap_err().message(),
            "Incompatible field change within RECORD column",
            "{sql}",
        );
    }
    assert_eq!(
        analyze(
            "ALTER TABLE parameterized ALTER COLUMN deep SET DATA TYPE \
             STRUCT<deep STRUCT<x NUMERIC>>",
            &catalog,
        )
        .unwrap_err()
        .message(),
        "Incompatible field change within RECORD column",
    );
    for (sql, field) in [
        (
            "ALTER TABLE parameterized ALTER COLUMN s SET DATA TYPE \
             STRUCT<a NUMERIC, b STRING(MAX)>",
            "s.b",
        ),
        (
            "ALTER TABLE parameterized ALTER COLUMN a SET DATA TYPE ARRAY<STRING(MAX)>",
            "a",
        ),
    ] {
        assert_eq!(
            analyze(sql, &catalog).unwrap_err().message(),
            format!("Field '{field}' has unsupported type parameter MAX"),
            "{sql}",
        );
    }
}

#[test]
fn set_data_type_admits_only_bigquerys_widening_pairs_and_applies_them_fieldwise() {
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
    for sql in [
        "ALTER TABLE widen ALTER COLUMN i SET DATA TYPE NUMERIC",
        "ALTER TABLE widen ALTER COLUMN i SET DATA TYPE BIGNUMERIC",
        "ALTER TABLE widen ALTER COLUMN i SET DATA TYPE FLOAT64",
        "ALTER TABLE widen ALTER COLUMN n SET DATA TYPE BIGNUMERIC",
        "ALTER TABLE widen ALTER COLUMN n SET DATA TYPE FLOAT64",
        "ALTER TABLE widen ALTER COLUMN s SET DATA TYPE STRUCT<i BIGNUMERIC, n FLOAT64>",
    ] {
        analyze(sql, &catalog).unwrap_or_else(|error| panic!("{sql}: {error}"));
    }
    assert_eq!(
        analyze(
            "ALTER TABLE widen ALTER COLUMN s SET DATA TYPE STRUCT<x BIGNUMERIC, n FLOAT64>",
            &catalog,
        )
        .unwrap_err()
        .message(),
        "Incompatible field change within RECORD column",
    );
    let case_only = analyze(
        "ALTER TABLE widen ALTER COLUMN s SET DATA TYPE STRUCT<I BIGNUMERIC, N FLOAT64>",
        &catalog,
    )
    .unwrap()
    .into_statement();
    let bigquerysql::resolved::Statement::AlterObject(alter) = case_only else {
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
    assert_replies_against(
        &catalog,
        &[
            (
                "ALTER TABLE widen ALTER COLUMN bn SET DATA TYPE FLOAT64",
                "Field bn has changed type from BIGNUMERIC to FLOAT",
            ),
            (
                "ALTER TABLE widen ALTER COLUMN d SET DATA TYPE DATETIME",
                "Field d has changed type from DATE to DATETIME",
            ),
        ],
        "",
        reply::message,
    );
    assert_eq!(
        analyze(
            "ALTER TABLE widen ALTER COLUMN a SET DATA TYPE ARRAY<NUMERIC>",
            &catalog,
        )
        .unwrap_err()
        .upstream_string(),
        "ERROR: ALTER TABLE ALTER COLUMN SET DATA TYPE requires that the existing column type \
         (ARRAY<INT64>) is assignable to the new type (ARRAY<NUMERIC>) [at 1:19]",
        "BigQuery permits the scalar pair but does not apply it to an ARRAY element",
    );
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
    for sql in [
        "ALTER TABLE params ALTER COLUMN s SET DATA TYPE STRING(20)",
        "ALTER TABLE params ALTER COLUMN s SET DATA TYPE STRING",
        "ALTER TABLE params ALTER COLUMN b SET DATA TYPE BYTES(20)",
        "ALTER TABLE params ALTER COLUMN b SET DATA TYPE BYTES",
        "ALTER TABLE params ALTER COLUMN n SET DATA TYPE NUMERIC(12,8)",
        "ALTER TABLE params ALTER COLUMN n SET DATA TYPE BIGNUMERIC(12,8)",
        "ALTER TABLE params ALTER COLUMN n SET DATA TYPE BIGNUMERIC",
    ] {
        analyze(sql, &catalog).unwrap_or_else(|error| panic!("{sql}: {error}"));
    }
    for sql in [
        "ALTER TABLE params ALTER COLUMN s SET DATA TYPE STRING(9)",
        "ALTER TABLE params ALTER COLUMN b SET DATA TYPE BYTES(9)",
        "ALTER TABLE params ALTER COLUMN n SET DATA TYPE NUMERIC(10,8)",
        "ALTER TABLE params ALTER COLUMN n SET DATA TYPE NUMERIC(12,4)",
        "ALTER TABLE params ALTER COLUMN un SET DATA TYPE NUMERIC(12,8)",
    ] {
        assert_eq!(
            analyze(sql, &catalog).unwrap_err().message(),
            "Narrowing type parameters is not compatible",
            "{sql}",
        );
    }
    let qualified = SimpleCatalog::new().with_table(SimpleTable::new(
        "params",
        vec![Column::new("n", Type::Numeric)],
    ));
    let error = analyze(
        "ALTER TABLE project.dataset.params ALTER COLUMN n SET DATA TYPE NUMERIC(12,8)",
        &qualified,
    )
    .unwrap_err();
    assert_eq!(
        error.message(),
        "Narrowing type parameters is not compatible"
    );
    assert_eq!(
        error.schema_mismatch_table_path(),
        Some(["project", "dataset", "params"].map(Box::from).as_slice()),
    );
}

#[test]
fn the_action_beside_a_rename_column_is_spelled_as_get_sql_for_alter_action_spells_it() {
    for (action, written) in [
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
    ] {
        let sql = format!("ALTER TABLE KeyValue RENAME COLUMN Key TO a, {action}");
        assert_eq!(
            err(&sql).upstream_string(),
            format!(
                "ERROR: ALTER TABLE does not support combining {written} with RENAME COLUMN \
                 [at 1:46]"
            ),
            "{sql}\nthe service repeats every one of these word for word, dry run \
             2026-08-01 against sq_scratch.sweep",
        );
    }
    for (action, written, service) in [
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
    ] {
        let sql = format!("ALTER TABLE KeyValue RENAME COLUMN Key TO a, {action}");
        assert_eq!(
            err(&sql).upstream_string(),
            format!(
                "ERROR: ALTER TABLE does not support combining {written} with RENAME COLUMN \
                 [at 1:46]"
            ),
            "{sql}\nupstream raises the combining gate first; the service answers \
             `{service}` instead, dry run 2026-08-01 against sq_scratch.sweep",
        );
    }
}

#[test]
fn an_added_or_renamed_column_name_is_refused_after_every_per_action_rule() {
    use super::post_resolver_schema::{CHANGE_HISTORY, INVALID_TAIL, RESERVED};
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
            ACCEPTED_OUTRIGHT.into(),
        ),
        (
            "ALTER TABLE KeyValue ADD COLUMN IF NOT EXISTS key STRUCT<`_FILE_x` INT64>".into(),
            ACCEPTED_OUTRIGHT.into(),
        ),
        (
            "ALTER TABLE KeyValue DROP COLUMN Key, \
             ADD COLUMN IF NOT EXISTS Key STRUCT<`_CHANGE_TYPE` INT64>"
                .into(),
            ACCEPTED_OUTRIGHT.into(),
        ),
        ("ALTER TABLE KeyValue RENAME COLUMN Key TO `_CHANGE`".into(), ACCEPTED_OUTRIGHT.into()),
        (
            format!("ALTER TABLE KeyValue RENAME COLUMN Key TO `{}`", "é".repeat(300)),
            ACCEPTED_OUTRIGHT.into(),
        ),
    ];
    let cases: Vec<(&str, &str)> = cases
        .iter()
        .map(|(sql, reply)| (sql.as_str(), reply.as_str()))
        .collect();
    assert_service_replies_with_evidence(
        &cases,
        "dry runs against bigquerytest-503519:sq_scratch.chf_base (i INT64, s STRUCT<a INT64>), \
         2026-09-24, with Key and Value standing in for i and s. An ADD COLUMN IF NOT EXISTS \
         naming a column the table held before the statement is exempt from the reserved \
         prefixes alone, a DROP COLUMN beside it notwithstanding; a RENAME COLUMN IF EXISTS naming a missing column is not",
    );
}

#[test]
fn a_computed_rounding_mode_leaves_a_refusal_after_it_unported_without_a_ddl_option_evaluator() {
    const COMPUTED: &str =
        "ADD COLUMN zq_r NUMERIC OPTIONS(rounding_mode = CONCAT('ROUND_HALF_', 'EVEN'))";
    const REPEATED: &str = "ADD COLUMN zq_s STRUCT<x INT64, X INT64>";
    for sql in [
        format!("ALTER TABLE KeyValue {COMPUTED}, {REPEATED}"),
        format!("ALTER TABLE KeyValue {REPEATED}, {COMPUTED}"),
    ] {
        assert_eq!(
            err(&sql).to_string(),
            "unsupported: a refusal behind an option value computed by an expression the catalog \
             did not evaluate",
            "`{sql}`: dry runs 2026-10-20 against bigquerytest-503519:sq_scratch.chf_base \
             evaluate the computed rounding_mode first in either order, answering `Field X \
             already exists in schema` for a valid mode and the mode's invalid-value sentence \
             for CONCAT('NO','PE'), as alter-table-add-column.yml records; a catalog without a \
             DDL option evaluator leaves the mode unknown, so the repeated field is unported",
        );
    }
}

#[test]
fn the_alter_table_refusals_bigquery_adds_to_upstreams_are_measured() {
    assert_messages_with_evidence(
        &[
            (
                "ALTER TABLE IF EXISTS KeyValue DROP COLUMN Key",
                "ALTER TABLE with schema changes does not support IF EXISTS clause",
            ),
            (
                "ALTER TABLE IF EXISTS KeyValue ALTER COLUMN Key SET DATA TYPE NUMERIC",
                "ALTER TABLE with schema changes does not support IF EXISTS clause",
            ),
            (
                "ALTER TABLE IF EXISTS KeyValue DROP PRIMARY KEY, ADD COLUMN bar STRING",
                "ALTER TABLE with constraint changes does not support IF EXISTS clause",
            ),
        ],
        "the sentence is the service's own, dry-run 2026-08-01 against \
         sq_scratch.sweep, decided by the FIRST schema or constraint change action",
    );
    assert_messages_with_evidence(
        &[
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
        ],
        "the sentence is the service's own, a 13-by-13 ordered sweep run \
         2026-08-01; it names every distinct class in order of first appearance",
    );
}

#[test]
fn the_alter_objects_beside_a_table_resolve_into_a_node_of_their_own() {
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
    ] {
        assert_eq!(
            resolved(sql).lines().next(),
            Some(node),
            "{sql}\neach dry-ran past the analyzer against bigquerytest-503519 -- the first \
             and the third on 2026-08-02, the connection on 2026-09-16, where the name has to \
             carry a location because `ALTER CONNECTION c` answers `connection name \"c\" \
             cannot be resolved: cannot determine project name or location.`",
        );
    }
    assert_eq!(
        resolved("ALTER SCHEMA s SET OPTIONS(description = 'd')")
            .lines()
            .next(),
        Some("AlterSchemaStmt s"),
        "an only-SET-OPTIONS action list collapses into AlterTableSetOptionsStmt for a TABLE \
         and for no other object",
    );
}

#[test]
fn an_action_no_object_but_a_table_takes_is_refused_where_upstream_and_real_bigquery_agree() {
    assert_messages_with_evidence(
        &[
            (
                "ALTER MODEL m DROP CONSTRAINT c",
                "ALTER MODEL does not support DROP CONSTRAINT",
            ),
            (
                "ALTER MODEL m DROP PRIMARY KEY",
                "ALTER MODEL does not support DROP PRIMARY KEY",
            ),
            (
                "ALTER MODEL m ADD CONSTRAINT c FOREIGN KEY (a) REFERENCES KeyValue(Key) NOT ENFORCED",
                "ALTER MODEL does not support ADD CONSTRAINT",
            ),
            (
                "ALTER MODEL m ADD REPLICA r OPTIONS(a = 1)",
                "ALTER MODEL does not support ADD REPLICA",
            ),
            (
                "ALTER MODEL m SET OPTIONS(description = 'd'), DROP CONSTRAINT c",
                "ALTER MODEL does not support DROP CONSTRAINT",
            ),
            (
                "ALTER MATERIALIZED VIEW KeyValue ALTER COLUMN Key SET OPTIONS(description = 'd')",
                "ALTER MATERIALIZED VIEW does not support ALTER COLUMN SET OPTIONS",
            ),
            (
                "ALTER MATERIALIZED VIEW IF EXISTS nope ALTER COLUMN Key SET OPTIONS(description='d')",
                "ALTER MATERIALIZED VIEW does not support ALTER COLUMN SET OPTIONS",
            ),
        ],
        "the (object, action) pairs where the service keeps upstream's own \
         sentence, measured against bigquerytest-503519 on 2026-08-02",
    );
}

#[test]
fn alter_view_column_gates_use_the_measured_service_refusal_before_other_actions() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        "exact statements dry-ran with bq_oracle.py on 2026-10-14 against bigquerytest-503519",
    );
}

#[test]
fn an_action_gate_upstream_and_real_bigquery_word_differently_stays_unsupported() {
    assert_unsupported(&[
        "ALTER VIEW v SET AS JSON '{}'",
        "ALTER VIEW v REBUILD",
        "ALTER SCHEMA s ADD COLUMN c INT64",
        "ALTER SCHEMA s RENAME TO s2",
        "ALTER SCHEMA s SET AS JSON '{}'",
        "ALTER SCHEMA s ALTER COLUMN c SET OPTIONS(description = 'd')",
        "ALTER EXTERNAL SCHEMA es SET DEFAULT COLLATE 'unicode:ci'",
        "ALTER EXTERNAL SCHEMA es RENAME TO es2",
        "ALTER CONNECTION c ALTER COLUMN x SET OPTIONS(description = 'd')",
        "ALTER MODEL m ADD COLUMN c INT64",
        "ALTER MODEL m RENAME TO m2",
        "ALTER MODEL m SET DEFAULT COLLATE 'unicode:ci'",
        "ALTER MODEL m REBUILD",
        "ALTER VIEW v ALTER COLUMN c SET GENERATED ALWAYS AS IDENTITY ()",
        "ALTER MATERIALIZED VIEW KeyValue ALTER COLUMN Key DROP GENERATED",
        "ALTER SCHEMA s ALTER COLUMN c DROP GENERATED",
        "ALTER EXTERNAL SCHEMA es ALTER COLUMN c DROP GENERATED",
        "ALTER MODEL m ALTER COLUMN c DROP GENERATED",
        "ALTER MODEL m ALTER COLUMN c SET GENERATED ALWAYS AS IDENTITY ()",
    ]);

    for (sql, upstream, service) in [
        (
            "ALTER VIEW v SET AS JSON '{}'",
            "ALTER VIEW does not support SET AS",
            "ALTER VIEW SET AS is not supported at [1:36]",
        ),
        (
            "ALTER SCHEMA s ALTER COLUMN c SET OPTIONS(description = 'd')",
            "ALTER SCHEMA does not support ALTER COLUMN SET OPTIONS",
            "ALTER COLUMN SET OPTIONS not supported in ALTER SCHEMA at [1:25]",
        ),
        (
            "ALTER MODEL m REBUILD",
            "ALTER MODEL does not support REBUILD",
            "REBUILD not supported in ALTER MODEL at [1:48]",
        ),
        (
            "ALTER TABLE t REBUILD",
            "ALTER TABLE does not support REBUILD",
            "REBUILD not supported in ALTER TABLE at [1:48]",
        ),
        (
            "ALTER TABLE t SET AS JSON '{}'",
            "ALTER TABLE does not support SET AS",
            "ALTER TABLE SET AS is not supported at [1:48]",
        ),
        (
            "ALTER MODEL m ALTER COLUMN c SET GENERATED ALWAYS AS IDENTITY ()",
            "ALTER MODEL does not support ALTER COLUMN SET GENERATED",
            "ALTER COLUMN SET GENERATED not supported in ALTER MODEL at [1:48]",
        ),
    ] {
        assert_eq!(
            err(sql).to_string(),
            format!(
                "unsupported: `{}` (upstream refuses it as `{upstream}`, where \
                 the service refuses it in a sentence of its own, so neither sentence can be \
                 raised without contradicting the other)",
                written_gate(upstream),
            ),
            "{sql}\nupstream says `{upstream}`, the service says `{service}` (dry run \
             against bigquerytest-503519 on 2026-08-02); raising either would contradict the \
             other",
        );
    }
}

#[test]
fn the_generated_column_gates_keep_upstreams_sentence_for_a_table_alone() {
    assert_eq!(
        err("ALTER TABLE KeyValue ALTER COLUMN Key SET GENERATED ALWAYS AS IDENTITY ()").message(),
        "ALTER TABLE does not support ALTER COLUMN SET GENERATED",
        "only a TABLE reaches upstream's sentence; every other object is reworded by the \
         service (`ALTER COLUMN DROP GENERATED not supported in ALTER VIEW at [1:46]`, dry run \
         2026-08-02)",
    );
}

#[test]
fn a_rename_column_beside_another_action_is_a_refusal_only_a_table_carries() {
    assert_unsupported(&[
        "ALTER MODEL m SET OPTIONS(description = 'a'), RENAME COLUMN c TO d",
        "ALTER SCHEMA s SET OPTIONS(description = 'a'), RENAME COLUMN c TO d",
    ]);
}

fn written_gate(upstream: &str) -> String {
    let (object, action) = upstream
        .strip_prefix("ALTER ")
        .and_then(|rest| rest.split_once(" does not support "))
        .expect("every upstream gate sentence is `ALTER <object> does not support <action>`");
    format!("ALTER {object} ... {action}")
}

#[test]
fn a_set_options_action_that_is_not_the_last_is_the_refusal_bigquery_adds_per_object() {
    let connection = "ALTER CONNECTION supports only one SET OPTIONS() clause, which can \
                      contain multiple option assignments";
    let schema = "ALTER SCHEMA supports only one SET OPTIONS or SET DEFAULT COLLATE action";
    let external_schema = "ALTER EXTERNAL SCHEMA supports only one SET OPTIONS action";
    for (sql, reply) in [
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
    ] {
        let e = err(sql);
        assert_eq!(
            e.message(),
            reply,
            "{sql}\nthe sentence is the service's own, dry-run 2026-08-02 under IF EXISTS. \
             The rule is `a SET OPTIONS that is not the last action`, not `two SET OPTIONS`; \
             CONNECTION is stricter, refusing every list that is not exactly one SET OPTIONS",
        );
        assert!(
            e.upstream_string().find(" [at ").is_none(),
            "{sql}: {} carries a position, so this would be a resolver gate, not a \
             post_resolver rule",
            e.upstream_string(),
        );
    }
    assert_eq!(
        resolved("ALTER SCHEMA s SET DEFAULT COLLATE 'und:ci', SET OPTIONS(description = 'd')")
            .lines()
            .next(),
        Some("AlterSchemaStmt s"),
        "the SCHEMA rule is ordered rather than a count: eight orderings measured 2026-08-02",
    );
    assert_eq!(
        resolved("ALTER SCHEMA s SET DEFAULT COLLATE 'und:ci', SET DEFAULT COLLATE 'und:ci'")
            .lines()
            .next(),
        Some("AlterSchemaStmt s"),
    );
    for sql in [
        "ALTER SCHEMA KeyValue DROP PRIMARY KEY",
        "ALTER SCHEMA KeyValue DROP CONSTRAINT c, SET OPTIONS(description = 'a')",
        "ALTER EXTERNAL SCHEMA KeyValue DROP CONSTRAINT c",
    ] {
        assert!(
            !resolved(sql).is_empty(),
            "{sql}\neach dry-ran on 2026-08-02 into `An internal error occurred ... Error: \
             80038528`, evidence of neither acceptance nor refusal, so the port stays permissive",
        );
    }
    assert_eq!(
        resolved("ALTER TABLE KeyValue SET OPTIONS(description = 'a', labels = [('a', 'b')])")
            .lines()
            .next(),
        Some("AlterTableSetOptionsStmt KeyValue"),
        "a TABLE is the one object whose only-SET-OPTIONS list collapses into \
         AlterTableSetOptionsStmt with the option lists merged",
    );
}

#[test]
fn an_alter_view_mixing_two_action_classes_is_refused_as_an_alter_table_is() {
    assert_eq!(
        err("ALTER VIEW KeyValue SET OPTIONS(description = 'a'), \
             ALTER COLUMN Key SET OPTIONS(description = 'b')")
        .message(),
        "ALTER VIEW does not support mixing SET OPTIONS and ALTER COLUMN {OPTIONS | \
         DROP NOT NULL | SET DEFAULT | DROP DEFAULT | DROP GENERATED | SET GENERATED} actions",
        "the mixing sentence names the object rather than always saying TABLE, both orders \
         dry-run 2026-08-02",
    );
    assert_eq!(
        resolved(
            "ALTER VIEW KeyValue ALTER COLUMN Key SET OPTIONS(description = 'a'), \
                  ALTER COLUMN Value SET OPTIONS(description = 'b')"
        )
        .lines()
        .next(),
        Some("AlterViewStmt KeyValue"),
        "one class twice is accepted, dry-run 2026-08-02",
    );
    assert_messages_with_evidence(
        &[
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
        ],
        "a constraint action beside SET OPTIONS is the only two-class list a \
         MATERIALIZED VIEW can carry; both orders dry-ran as these sentences on 2026-08-02 \
         over a missing view under IF EXISTS, since without it the constraint action's lookup \
         answers `Table not found` first",
    );
}

#[test]
fn an_alter_view_constraint_action_finds_no_table_unless_an_alter_column_found_the_view() {
    assert_service_replies_with_evidence(
        &[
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
        ],
        "the same shapes dry-ran as these sentences on 2026-09-27 over the view \
         sq_scratch.zzq_rev_v and the table sq_scratch.t alike: the lookup a constraint action \
         makes finds no table, whatever the path names, unless an ALTER COLUMN action in the \
         list found the view first",
    );
    assert_service_replies_with_evidence(
        &[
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
        ],
        "a MATERIALIZED VIEW's constraint action finds no table as a view's does, and every \
         object but a table finds no referenced table (dry runs on 2026-08-02 and 2026-09-27 over \
         sq_scratch.no_such_mv, sq_scratch.zzq_rev_v and sq_scratch.t)",
    );
    assert_unsupported(&[
        "ALTER MATERIALIZED VIEW IF EXISTS KeyValue DROP CONSTRAINT c",
        "ALTER VIEW IF EXISTS KeyValue DROP PRIMARY KEY",
        "ALTER VIEW IF EXISTS KeyValue DROP CONSTRAINT c, DROP PRIMARY KEY",
    ]);
}

#[test]
fn the_other_ddl_rejections_are_upstreams_own() {
    assert_upstream_replies(&[
        (
            "CREATE VIEW v AS SELECT 1",
            "ERROR: CREATE VIEW columns must be named, but column 1 has no name [at 1:18]",
        ),
        (
            "CREATE VIEW v (a, b) AS SELECT Key FROM KeyValue",
            "ERROR: The number of view column names (2) must be equal to the number of columns \
             from the view query (1) [at 1:15]",
        ),
        (
            "CREATE VIEW v AS SELECT Key, Key FROM KeyValue",
            "ERROR: CREATE VIEW has columns with duplicate name Key [at 1:18]",
        ),
        (
            "CREATE VIEW v (`$x`) AS SELECT Key FROM KeyValue",
            "ERROR: Illegal column name: $x [at 1:16]",
        ),
        (
            "CREATE OR REPLACE VIEW IF NOT EXISTS v AS SELECT 1 AS a",
            "ERROR: CREATE VIEW cannot have both OR REPLACE and IF NOT EXISTS [at 1:1]",
        ),
        (
            "ALTER TABLE nosuchtable DROP PRIMARY KEY",
            "ERROR: Table not found: nosuchtable [at 1:13]",
        ),
        (
            "ALTER TABLE KeyValue ADD PRIMARY KEY (nosuch) NOT ENFORCED",
            "ERROR: Unsupported primary key column nosuch either does not exist or is a \
             pseudocolumn [at 1:39]",
        ),
        (
            "ALTER TABLE KeyValue ADD PRIMARY KEY (Key) NOT ENFORCED, ADD PRIMARY KEY (Value) NOT \
             ENFORCED",
            "ERROR: ALTER TABLE only supports one ADD PRIMARY KEY action [at 1:58]",
        ),
        (
            "ALTER TABLE KeyValue ADD FOREIGN KEY (Key) REFERENCES KeyValue(nosuch) NOT ENFORCED",
            "ERROR: Column name nosuch not found in KeyValue [at 1:64]",
        ),
        (
            "ALTER TABLE KeyValue ALTER CONSTRAINT c ENFORCED",
            "ERROR: ALTER CONSTRAINT ENFORCED/NOT ENFORCED is not supported [at 1:22]",
        ),
        (
            "ALTER TABLE KeyValue ALTER CONSTRAINT c SET OPTIONS(a=1)",
            "ERROR: ALTER CONSTRAINT SET OPTIONS is not supported [at 1:22]",
        ),
        (
            "CREATE TABLE t (a ARRAY<ARRAY<INT64>>)",
            "ERROR: Arrays of arrays are not supported [at 1:19]",
        ),
        (
            "CREATE TABLE t (a STRUCT<x ARRAY<ARRAY<INT64>>>)",
            "ERROR: Arrays of arrays are not supported [at 1:28]",
        ),
    ]);

    for sql in [
        "ALTER TABLE IF EXISTS nope ADD PRIMARY KEY (x) NOT ENFORCED",
        "ALTER TABLE IF EXISTS nope ADD FOREIGN KEY (x) REFERENCES KeyValue(nosuch) NOT ENFORCED",
    ] {
        assert_eq!(
            err(sql).message(),
            "ALTER TABLE with constraint changes does not support IF EXISTS clause",
            "a missing table needs IF EXISTS, which BigQuery refuses alongside a constraint \
             change: `{sql}`",
        );
    }
}

#[test]
fn a_constraint_action_beside_set_options_is_refused_for_the_pair_and_for_if_exists() {
    assert_eq!(
        err("ALTER TABLE IF EXISTS KeyValue DROP PRIMARY KEY, SET OPTIONS(description=\"a\")")
            .message(),
        "ALTER TABLE with constraint changes does not support IF EXISTS clause",
        "BigQuery answers the IF EXISTS clause before the mixing",
    );
    assert_eq!(
        err("ALTER TABLE KeyValue DROP PRIMARY KEY, SET OPTIONS(description=\"a\")").message(),
        "ALTER TABLE does not support mixing {ADD | DROP} {CONSTRAINT | PRIMARY KEY} and \
         SET OPTIONS actions",
        "upstream resolves the mixed action list; BigQuery is what refuses it",
    );
    assert_eq!(
        err("ALTER TABLE IF EXISTS nope ADD FOREIGN KEY (x) REFERENCES KeyValue(Key) NOT ENFORCED")
            .message(),
        "ALTER TABLE with constraint changes does not support IF EXISTS clause",
        "the IF EXISTS refusal wins, so the missing table is never reported at all",
    );
}

#[test]
fn the_pre_analysis_if_exists_refusal_passes_over_an_alter_kind_the_analyzer_never_resolves() {
    for sql in [
        "ALTER DATABASE d SET OPTIONS(description = 'x')",
        "ALTER DATABASE IF EXISTS d DROP COLUMN c",
        "ALTER SEQUENCE IF EXISTS s SET OPTIONS(description = 'x')",
        "ALTER APPROX VIEW IF EXISTS v SET OPTIONS(description = 'x')",
    ] {
        let statement = bigquerysql::parse(sql).expect("the ALTER statement parses");
        assert!(
            bigquerysql::alter_table_if_exists_refusal(&statement).is_none(),
            "only ALTER TABLE carries the IF EXISTS refusal: `{sql}`",
        );
        assert_eq!(
            err(sql).message(),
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

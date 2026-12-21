use super::{
    ACCEPTED, analyzed_against, assert_outcomes_against, rejected, rejected_against, resolved,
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

#[test]
fn a_set_options_before_another_action_is_refused() {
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
}

#[test]
fn a_view_mixing_two_action_classes_is_refused() {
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

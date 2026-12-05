use super::upstream;

#[test]
fn the_alter_table_column_actions_resolve_as_upstream_records_them() {
    assert_eq!(
        upstream("ALTER TABLE KeyValue ADD COLUMN bar STRING, ADD COLUMN IF NOT EXISTS baz INT64"),
        "\
AlterTableStmt
+-name_path=KeyValue
+-alter_action_list=
  +-AddColumnAction
  | +-is_if_not_exists=FALSE
  | +-column_definition=
  |   +-ColumnDefinition(name=\"bar\", type=STRING, column=KeyValue.bar#1)
  +-AddColumnAction
    +-is_if_not_exists=TRUE
    +-column_definition=
      +-ColumnDefinition(name=\"baz\", type=INT64, column=KeyValue.baz#2)
",
    );
    assert_eq!(
        upstream("ALTER TABLE KeyValue DROP COLUMN Key, ADD COLUMN Key STRING"),
        "\
AlterTableStmt
+-name_path=KeyValue
+-alter_action_list=
  +-DropColumnAction(is_if_exists=FALSE, name=\"Key\")
  +-AddColumnAction
    +-is_if_not_exists=FALSE
    +-column_definition=
      +-ColumnDefinition(name=\"Key\", type=STRING, column=KeyValue.Key#1)
",
    );
    assert_eq!(
        upstream("ALTER TABLE KeyValue RENAME COLUMN Key TO k2, RENAME COLUMN IF EXISTS z TO z2"),
        "\
AlterTableStmt
+-name_path=KeyValue
+-alter_action_list=
  +-RenameColumnAction(name=\"Key\", new_name=\"k2\")
  +-RenameColumnAction(is_if_exists=TRUE, name=\"z\", new_name=\"z2\")
",
    );
    assert_eq!(
        upstream("ALTER TABLE KeyValue RENAME TO foo.bar"),
        "\
AlterTableStmt
+-name_path=KeyValue
+-alter_action_list=
  +-RenameToAction(new_path=foo.bar)
",
    );
    assert_eq!(
        upstream(
            "ALTER TABLE KeyValue ALTER COLUMN Key SET OPTIONS(description='d'), \
             ALTER COLUMN IF EXISTS z DROP NOT NULL, ALTER COLUMN Value DROP DEFAULT"
        ),
        "\
AlterTableStmt
+-name_path=KeyValue
+-alter_action_list=
  +-AlterColumnOptionsAction
  | +-column=\"Key\"
  | +-option_list=
  |   +-description := Literal(type=STRING, value=\"d\")
  +-AlterColumnDropNotNullAction(is_if_exists=TRUE, column=\"z\")
  +-AlterColumnDropDefaultAction(column=\"Value\")
",
    );
    assert_eq!(
        upstream("ALTER TABLE KeyValue ALTER COLUMN Key SET DATA TYPE NUMERIC"),
        "\
AlterTableStmt
+-name_path=KeyValue
+-alter_action_list=
  +-AlterColumnSetDataTypeAction(column=\"Key\", updated_type=NUMERIC)
",
        "upstream's own `alter_table_alter_column_set_data_type.test` records this tree; the \
         comparison this harness runs cannot reach it: options.proto marks \
         ALTER_COLUMN_SET_DATA_TYPE in_development, so it is absent from \
         `LANGUAGE_FEATURES_MAXIMUM`, which `tests/upstream_analyze/cases.txt` runs under. \
         `googlesql-frontend` resolves it under `LANGUAGE_FEATURES_DEVELOPMENT`, a \
         different question from the one the corpus asks. A dry run of `ALTER TABLE <real table> ALTER \
         COLUMN c_int64 SET DATA TYPE NUMERIC` is clean",
    );
    assert_eq!(
        upstream("ALTER TABLE ParameterizedValue ALTER COLUMN Value SET DATA TYPE STRING(42)"),
        "\
AlterTableStmt
+-name_path=ParameterizedValue
+-alter_action_list=
  +-AlterColumnSetDataTypeAction
    +-column=\"Value\"
    +-updated_type=STRING
    +-updated_type_parameters=(max_length=42)
    +-updated_annotations=
      +-ColumnAnnotations(type_parameters=(max_length=42))
",
    );
    assert_eq!(
        upstream("ALTER TABLE KeyValue SET DEFAULT COLLATE 'und:ci'"),
        "\
AlterTableStmt
+-name_path=KeyValue
+-alter_action_list=
  +-SetCollateClause
    +-collation_name=
      +-Literal(type=STRING, value=\"und:ci\")
",
    );
}

#[test]
fn the_alter_objects_beside_a_table_render_their_own_action_nodes() {
    assert_eq!(
        upstream("ALTER VIEW IF EXISTS KeyValue ALTER COLUMN Key SET OPTIONS(description = 'd')"),
        "\
AlterViewStmt
+-name_path=KeyValue
+-alter_action_list=
| +-AlterColumnOptionsAction
|   +-column=\"Key\"
|   +-option_list=
|     +-description := Literal(type=STRING, value=\"d\")
+-is_if_exists=TRUE
",
        "ALTER VIEW ... ALTER COLUMN ... SET OPTIONS is the one non-table object action beyond \
         SET OPTIONS that BigQuery keeps: `ALTER VIEW IF EXISTS <absent view> ALTER COLUMN c SET \
         OPTIONS(description = 'x')` dry-ran clean on 2026-08-02 where the MATERIALIZED VIEW \
         spelling of the same statement raised the feature-off refusal",
    );
    assert_eq!(
        upstream("ALTER MATERIALIZED VIEW KeyValue SET OPTIONS(description = 'd')"),
        "\
AlterMaterializedViewStmt
+-name_path=KeyValue
+-alter_action_list=
  +-SetOptionsAction
    +-option_list=
      +-description := Literal(type=STRING, value=\"d\")
",
    );
    assert_eq!(
        upstream("ALTER SCHEMA IF EXISTS entity SET DEFAULT COLLATE 'und:ci'"),
        "\
AlterSchemaStmt
+-name_path=entity
+-alter_action_list=
| +-SetCollateClause
|   +-collation_name=
|     +-Literal(type=STRING, value=\"und:ci\")
+-is_if_exists=TRUE
",
        "SCHEMA is the one object besides TABLE that takes SET DEFAULT COLLATE, and the name is \
         never looked up for that action: `ALTER SCHEMA sq_scratch SET DEFAULT COLLATE 'und:ci'` \
         dry-ran clean on 2026-08-02",
    );
}

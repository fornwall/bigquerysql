use super::{IdSet, Named, Validator, ViolationKind};
use crate::ascii::NameSet;
use crate::catalog::{TableValuedFunctionArgumentKind, TableValuedFunctionResult};
use crate::resolved::*;
use crate::types::Type;

fn defined_columns<'a>(
    definitions: impl IntoIterator<Item = &'a ColumnDefinition>,
) -> impl Iterator<Item = &'a ResolvedColumn> {
    definitions.into_iter().map(|definition| &definition.column)
}

impl Validator<'_> {
    pub(super) fn check_create_view(&mut self, node: &'static str, base: &CreateViewBase) -> IdSet {
        let (query, outputs) = (base.query.as_ref(), &base.output_column_list);
        report! { self, node,
            UnrecordedWrittenSql if query.is_some() && base.sql.is_empty() =>
                "the SQL of the view body was not recorded";
            ContradictoryStatementModifiers if query.is_none() && !base.sql.is_empty() =>
                "a view with no query carries the SQL of one";
        }
        let produced = self.check_query_output(node, query, outputs, base.is_value_table);
        check_len! { self, node, "output_column_list": outputs,
        "column_definition_list": base.column_definition_list }
        for (output, definition) in outputs.iter().zip(&base.column_definition_list) {
            report! { self, node,
                TypeMismatch if output.column.ty != definition.ty =>
                    "column definition {} is {} where the output column it matches is {}",
                    definition.name, definition.ty, output.column.ty;
            }
            if let Some(annotations) = &definition.annotations {
                self.check_annotations(&definition.ty, annotations);
            }
        }
        produced
    }

    pub(super) fn check_create_materialized_view(
        &mut self,
        c: &CreateMaterializedViewStmt,
    ) -> IdSet {
        let is_replica = c.replica_source.is_some();
        report! { self, "CreateMaterializedViewStmt",
            ContradictoryStatementModifiers if is_replica && c.base.query.is_some() =>
                "a query and a replica source cannot both be present";
            ContradictoryStatementModifiers if is_replica
                && c.base.sql_security != SqlSecurity::Unspecified =>
                "SQL SECURITY cannot be specified with AS REPLICA OF";
        }
        self.check_create_view("CreateMaterializedViewStmt", &c.base)
            .with(defined_columns(&c.base.column_definition_list))
    }

    pub(super) fn check_derived_table_sources(&mut self, c: &CreateTableStmt) {
        let like = c.base.like_table.is_some();
        let (clone, copy) = (c.clone_from.as_ref(), c.copy_from.as_ref());
        report! { self, "CreateTableStmt",
            ContradictoryStatementModifiers if clone.is_some() && like =>
                "CLONE and LIKE cannot both be used for CREATE TABLE";
            ContradictoryStatementModifiers if copy.is_some() && like =>
                "COPY and LIKE cannot both be used for CREATE TABLE";
            ContradictoryStatementModifiers if copy.is_some() && clone.is_some() =>
                "COPY and CLONE cannot both be used for CREATE TABLE";
        }
        for source in clone.into_iter().chain(copy) {
            self.check_clone_source("CreateTableStmt", source);
        }
    }

    pub(super) fn check_clone_source(&mut self, node: &'static str, source: &Scan) {
        let table = match source {
            Scan::Filter(filter) => &filter.input,
            _ => source,
        };
        report! { self, node,
            MalformedCloneSource if !matches!(table, Scan::Table(_)) =>
                "a CLONE or COPY source is a table scan, or a filter over one";
        }
    }

    pub(super) fn check_create_table_base(
        &mut self,
        node: &'static str,
        base: &CreateTableBase,
    ) -> IdSet {
        self.check_collation_name(node, &Type::String, &base.collation_name);
        let columns = base.column_definition_list.len();
        if let Some(key) = &base.primary_key {
            check_len! { self, node, "primary_key.column_offset_list": key.column_offset_list,
            "primary_key.column_name_list": key.column_name_list }
            self.check_column_offsets(node, "PRIMARY KEY", &key.column_offset_list, columns);
        }
        for key in &base.foreign_key_list {
            let referencing = &key.referencing_column_offset_list;
            let referenced = &key.referenced_column_offset_list;
            check_len! { self, node, "foreign_key.referencing_column_offset_list": referencing,
            "foreign_key.referenced_column_offset_list": referenced }
            self.check_column_offsets(node, "FOREIGN KEY", referencing, columns);
            let columns = key.referenced_table.columns().len();
            self.check_column_offsets(node, "FOREIGN KEY reference", referenced, columns);
        }
        IdSet::of(&base.pseudo_column_list).with(defined_columns(&base.column_definition_list))
    }

    fn check_column_offsets(
        &mut self,
        node: &'static str,
        what: &str,
        offsets: &[usize],
        columns: usize,
    ) {
        for &offset in offsets {
            report! { self, node,
                LengthMismatch if offset >= columns =>
                    "{what} names column offset {offset}, past the end of the {columns} column(s)";
            }
        }
    }

    pub(super) fn check_create_external_table(&mut self, c: &CreateExternalTableStmt) -> IdSet {
        const NODE: &str = "CreateExternalTableStmt";
        report! { self, NODE,
            ContradictoryStatementModifiers if c.base.is_value_table =>
                "is a value table, which only a statement with a query can be";
        }
        let partitions = c.with_partition_columns.iter();
        let partitions = partitions.flat_map(|with| &with.column_definition_list);
        let definitions = c
            .base
            .column_definition_list
            .iter()
            .chain(partitions.clone());
        self.check_distinct_column_names(NODE, definitions);
        self.check_create_table_base(NODE, &c.base)
            .with(defined_columns(partitions))
    }

    pub(super) fn check_load_data(&mut self, load: &LoadDataStmt) -> IdSet {
        let base = &load.base;
        report! { self, "LoadDataStmt",
            ContradictoryStatementModifiers if base.like_table.is_some() =>
                "copies a table it has no LIKE clause to name";
            ContradictoryStatementModifiers if base.is_value_table =>
                "writes a value table from a file list";
            ContradictoryStatementModifiers if !base.pseudo_column_list.is_empty()
                && load.partition_by_list.is_empty()
                && load.cluster_by_list.is_empty() =>
                "carries pseudo columns without a partitioning clause";
        }
        self.check_create_table_base("LoadDataStmt", base)
    }

    pub(super) fn check_column_definition(&mut self, definition: &ColumnDefinition) {
        if let Some(annotations) = &definition.annotations {
            self.check_annotations(&definition.ty, annotations);
        }
        if let Some(default_value) = &definition.default_value {
            let ty = default_value.expression.ty();
            report! { self, "ColumnDefaultValue",
                TypeMismatch if *ty != definition.ty =>
                    "default value of column {} has type {ty}, not the column's {}",
                    definition.name, definition.ty;
            }
        }
    }

    pub(super) fn check_create_index(&mut self, c: &CreateIndexStmt) -> IdSet {
        report! { self, "CreateIndexStmt",
            ContradictoryStatementModifiers if c.index_all_columns
                && !c.index_item_list.is_empty() =>
                "indexes every column and yet names some";
            ContradictoryStatementModifiers if c.index_all_columns
                && c.index_type != IndexType::Search =>
                "indexes every column outside a search index";
            ContradictoryStatementModifiers if !c.index_all_columns
                && c.index_item_list.is_empty() =>
                "names no column and does not index every column";
        }
        let mut indexed = IdSet::default();
        for item in &c.index_item_list {
            match &item.column_ref {
                Expr::ColumnRef { column, .. } => report! { self, "IndexItem",
                    DuplicateColumnId if !indexed.insert(column.id) =>
                        "column indexed twice: {}", Named(column);
                },
                _ => report! { self, "IndexItem",
                    MalformedFieldPath => "an index item that is not a column reference";
                },
            }
        }
        IdSet::of(&c.table_scan.column_list)
    }

    fn check_distinct_column_names<'a>(
        &mut self,
        node: &'static str,
        definitions: impl IntoIterator<Item = &'a ColumnDefinition>,
    ) {
        let mut seen = NameSet::default();
        for definition in definitions {
            report! { self, node,
                DuplicateColumnName if !seen.insert(&definition.name) =>
                    "column {} is defined twice", definition.name;
            }
        }
    }

    pub(super) fn check_create_model(&mut self, c: &CreateModelStmt) -> IdSet {
        const NODE: &str = "CreateModelStmt";
        let (inputs, outputs) = (
            &c.input_column_definition_list,
            &c.output_column_definition_list,
        );
        let has_query = c.query.is_some() || !c.aliased_query_list.is_empty();
        report! { self, NODE,
            ContradictoryStatementModifiers if c.query.is_some()
                && !c.aliased_query_list.is_empty() =>
                "carries both a query and an aliased query list, and at most one may be set";
            ContradictoryStatementModifiers if has_query
                && !(inputs.is_empty() && outputs.is_empty()) =>
                "declares INPUT/OUTPUT columns beside a query, and the two are alternatives";
            ContradictoryStatementModifiers if c.query.is_none()
                && !c.output_column_list.is_empty() =>
                "has output columns with no query for them to come from";
            ContradictoryStatementModifiers if !c.is_remote && c.connection.is_some() =>
                "names a connection without being remote";
        }
        self.check_distinct_column_names(NODE, inputs);
        self.check_distinct_column_names(NODE, outputs);
        self.check_query_output(NODE, c.query.as_ref(), &c.output_column_list, false)
            .with(defined_columns(inputs.iter().chain(outputs)))
    }

    pub(super) fn check_create_function(&mut self, c: &CreateFunctionStmt) -> IdSet {
        use ScalarFunctionSignatureType::{AnyType, Concrete};
        let body = c.function_expression.as_ref();
        let mut arguments = c.signature.arguments.iter();
        let is_templated = arguments.any(|argument| matches!(argument.ty, AnyType));
        report! { self, "CreateFunctionStmt",
            TypeMismatch if matches!(&c.signature.result, Concrete(ty) if *ty != c.return_type) =>
                "return_type is {}, which the signature does not return", c.return_type;
            LengthMismatch if body.is_some() != (c.language == "SQL" && !is_templated) =>
                "only a non-templated SQL function has a resolved body";
            TypeMismatch if body.is_some_and(|body| *body.ty() != c.return_type) =>
                "the body does not produce the return type {}", c.return_type;
            MisplacedAggregate if !c.aggregate_expression_list.is_empty() && !c.is_aggregate =>
                "only CREATE AGGREGATE FUNCTION computes aggregates before the final expression";
        }
        IdSet::of(c.aggregate_expression_list.iter().map(|cc| &cc.column))
    }

    pub(super) fn check_create_table_function(&mut self, c: &CreateTableFunctionStmt) -> IdSet {
        use TableValuedFunctionArgumentKind::{AnyRelation, AnyScalar};
        const NODE: &str = "CreateTableFunctionStmt";
        check_len! { self, NODE, "argument_name_list": c.argument_name_list,
        "signature arguments": c.signature.arguments }
        let mut arguments = c.signature.arguments.iter();
        let is_templated =
            arguments.any(|argument| matches!(argument.kind, AnyScalar | AnyRelation));
        let returns_schema = matches!(
            c.signature.result,
            TableValuedFunctionResult::RelationWithSchema(_)
        );
        report! { self, NODE,
            LengthMismatch if c.query.is_some() != (c.language == "SQL" && !is_templated) =>
                "only a non-templated SQL table function has a resolved body";
            TypeMismatch if c.has_explicit_return_schema && !returns_schema =>
                "the signature does not return the columns RETURNS TABLE<...> names";
        }
        let (query, outputs) = (c.query.as_ref(), &c.output_column_list);
        self.check_query_output(NODE, query, outputs, c.is_value_table)
    }

    pub(super) fn check_create_procedure(&mut self, c: &CreateProcedureStmt) {
        const NODE: &str = "CreateProcedureStmt";
        check_len! { self, NODE, "argument_name_list": c.argument_name_list,
        "signature arguments": c.signature.arguments }
        for (name, argument) in c.argument_name_list.iter().zip(&c.signature.arguments) {
            use ProcedureArgumentKind::{AnyTable, Relation};
            use ProcedureArgumentMode::{InOut, Out};
            report! { self, NODE,
                UnrecordedWrittenSql if *name != argument.name =>
                    "argument_name_list names {name:?} where the signature names {:?}",
                    argument.name;
                ContradictoryStatementModifiers if matches!(argument.kind, AnyTable | Relation(_))
                    && matches!(argument.mode, Out | InOut) =>
                    "table argument {name:?} carries mode {:?}, which only a scalar argument can have",
                    argument.mode.label();
            }
        }
        let (has_body, has_language) = (!c.procedure_body.is_empty(), !c.language.is_empty());
        let presence = if has_body { "present" } else { "absent" };
        report! { self, NODE,
            ContradictoryStatementModifiers if has_body == has_language =>
                "procedure_body is {presence} and language is {presence}; exactly one is required";
            ContradictoryStatementModifiers if !c.code.is_empty() && !has_language =>
                "code is present where language is absent";
            ContradictoryStatementModifiers if has_body
                && c.external_security != SqlSecurity::Unspecified =>
                "external_security is set on a procedure with a BEGIN...END body";
        }
    }

    pub(super) fn check_alter_actions(
        &mut self,
        node: &'static str,
        actions: &[AlterAction],
        target: &str,
        is_supported: impl Fn(&AlterAction) -> bool,
    ) {
        report! { self, node,
            MalformedAlterAction if actions.is_empty() => "an alter action list with no actions";
        }
        for action in actions {
            report! { self, node,
                MalformedAlterAction if !is_supported(action) =>
                    "the action {} on {target}", action.written();
            }
        }
    }

    pub(super) fn check_alter_object(&mut self, alter: &AlterObjectStmt) {
        let node = alter.object.node_name();
        let actions = &alter.alter_action_list;
        let mut added = NameSet::default();
        let mut dropped = NameSet::default();
        for action in actions {
            report! { self, node,
                MalformedAlterAction if !alter.object.admits(action) =>
                    "ALTER {} does not support the action {}",
                    alter.object.written(), action.written();
            }
            match action {
                AlterAction::AddColumn(add) => {
                    let name = &add.column_definition.name;
                    report! { self, node,
                        MalformedAlterAction if !added.insert(name) => "column added twice: {name}";
                    }
                }
                AlterAction::DropColumn { name, .. } => report! { self, node,
                    MalformedAlterAction if !dropped.insert(name) =>
                        "column dropped twice: {name}";
                    MalformedAlterAction if added.contains(name) =>
                        "newly added column is being dropped: {name}";
                },
                _ => {}
            }
        }
        let is_rename = |action: &&AlterAction| matches!(action, AlterAction::RenameColumn { .. });
        let renames = actions.iter().filter(is_rename).count();
        report! { self, node,
            MalformedAlterAction if renames > 0 && renames < actions.len() =>
                "RENAME COLUMN cannot be used with another alter action";
        }
    }

    pub(super) fn check_alter_action(&mut self, action: &AlterAction) {
        let (node, column) = match action {
            AlterAction::AddColumn(add) => ("AddColumnAction", &add.column_definition.name),
            AlterAction::DropColumn { name, .. } => ("DropColumnAction", name),
            AlterAction::RenameColumn { name, .. } => ("RenameColumnAction", name),
            AlterAction::AlterColumnOptions { column, .. } => ("AlterColumnOptionsAction", column),
            AlterAction::AlterColumnDropNotNull { column, .. } => {
                ("AlterColumnDropNotNullAction", column)
            }
            AlterAction::AlterColumnDropDefault { column, .. } => {
                ("AlterColumnDropDefaultAction", column)
            }
            AlterAction::AlterColumnDropGenerated { column, .. } => {
                ("AlterColumnDropGeneratedAction", column)
            }
            AlterAction::AlterColumnSetDefault(set) => ("AlterColumnSetDefaultAction", &set.column),
            AlterAction::AlterColumnSetDataType(set) => {
                self.check_set_data_type(set);
                ("AlterColumnSetDataTypeAction", &set.column)
            }
            AlterAction::RenameTo { new_path } => {
                report! { self, "RenameToAction",
                    MalformedAlterAction if new_path.is_empty() => "new_path is empty";
                }
                return;
            }
            AlterAction::SetOptions { .. }
            | AlterAction::AddConstraint(_)
            | AlterAction::DropConstraint { .. }
            | AlterAction::DropPrimaryKey { .. }
            | AlterAction::SetCollate { .. }
            | AlterAction::Rebuild => return,
        };
        report! { self, node, MalformedAlterAction if column.is_empty() => "names an empty column" }
    }

    fn check_set_data_type(&mut self, set: &AlterColumnSetDataTypeAction) {
        const NODE: &str = "AlterColumnSetDataTypeAction";
        if let Some(ty) = &set.existing_type {
            let parameters = &set.existing_type_parameters;
            report! { self, NODE,
                TypeMismatch if !set.existing_collation_names.is_compatible_with(ty) =>
                    "existing collation names cannot annotate the existing type";
                TypeMismatch if !parameters.is_compatible_with(ty) =>
                    "existing type parameters {parameters:?} cannot annotate type {ty}";
            }
        }
        let ty = &set.updated_type;
        let parameters = &set.updated_type_parameters;
        let tree = &set.updated_type_parameter_tree;
        self.check_collation(NODE, ty, &set.updated_collation);
        report! { self, NODE,
            TypeMismatch if !parameters.is_compatible_with(ty) =>
                "type parameters {parameters:?} cannot annotate type {ty}";
            TypeMismatch if tree.parameters != *parameters =>
                "updated parameter tree root differs from updated_type_parameters";
            TypeMismatch if !tree.is_compatible_with(ty) =>
                "updated type parameter tree {tree:?} cannot annotate type {ty}";
        }
        if let Some(annotations) = &set.updated_annotations {
            self.check_annotations(ty, annotations);
        }
    }

    fn check_annotations(&mut self, ty: &Type, annotations: &ColumnAnnotations) {
        const NODE: &str = "ColumnAnnotations";
        self.check_collation_name(NODE, ty, &annotations.collation_name);
        let (parameters, children) = (&annotations.type_parameters, &annotations.child_list);
        let child_types: Vec<&Type> = match ty {
            Type::Array(element) => vec![element],
            Type::Struct(fields) => fields.iter().map(|field| &field.ty).collect(),
            _ => Vec::new(),
        };
        report! { self, NODE,
            TypeMismatch if !parameters.is_compatible_with(ty) =>
                "type parameters {parameters:?} cannot annotate type {ty}";
            LengthMismatch if children.len() > child_types.len() =>
                "child_list has {} entries, which type {ty} cannot describe", children.len();
        }
        for (ty, child) in child_types.into_iter().zip(children) {
            self.check_annotations(ty, child);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::resolved::validate::test_support::*;
    use crate::resolved::validate::{ViolationKind, validate};
    use crate::resolved::visit::NodeMut;
    use crate::resolved::{AlterAction, AlterObject, ColumnAnnotations, Statement};
    use crate::types::{ParameterBound, Type, TypeParameters};

    #[test]
    fn a_view_body_whose_written_sql_is_not_recorded_is_reported() {
        for sql in VIEW_FIXTURES {
            let mut stmt = analyzed(sql);
            view_base(&mut stmt).sql.clear();
            assert_eq!(
                kinds(&stmt),
                vec![ViolationKind::UnrecordedWrittenSql],
                "{sql}: ResolveCreateViewStatementBaseProperties fills `sql` whenever the query \
                 is there, so an empty one beside a query is a clip that never happened",
            );
        }
    }

    #[test]
    fn a_value_table_view_produces_exactly_one_anonymous_column() {
        for sql in VIEW_FIXTURES {
            let mut stmt = analyzed(sql);
            let base = view_base(&mut stmt);
            base.is_value_table = true;
            base.output_column_list[0].name = "$value_column".into();
            assert_eq!(validate(&stmt), Vec::new(), "{sql}");

            view_base(&mut stmt).output_column_list[0].name = "named".into();
            assert_eq!(kinds(&stmt), vec![ViolationKind::ValueTableShape], "{sql}");

            let base = view_base(&mut stmt);
            base.output_column_list.clear();
            base.column_definition_list.clear();
            assert_eq!(kinds(&stmt), vec![ViolationKind::ValueTableShape], "{sql}");
        }

        let mut stmt = analyzed(REPLICA_FIXTURE);
        view_base(&mut stmt).is_value_table = true;
        assert_eq!(
            validate(&stmt),
            Vec::new(),
            "a replica has no value table output to check"
        );
    }

    #[test]
    fn a_materialized_view_column_definition_disagreeing_with_its_output_column_is_reported() {
        let mut stmt = analyzed(VIEW_FIXTURES[1]);
        materialized_view(&mut stmt).base.column_definition_list[0].ty = Type::String;
        assert_eq!(kinds(&stmt), vec![ViolationKind::TypeMismatch]);

        let mut stmt = analyzed(VIEW_FIXTURES[1]);
        materialized_view(&mut stmt)
            .base
            .column_definition_list
            .clear();
        assert_eq!(kinds(&stmt), vec![ViolationKind::LengthMismatch]);

        for sql in VIEW_FIXTURES {
            let mut stmt = analyzed(sql);
            view_base(&mut stmt).output_column_list[0].column = fabricated(NOWHERE, Type::Int64);
            assert!(
                kinds(&stmt).contains(&ViolationKind::ColumnNotVisible),
                "{sql}"
            );
        }
    }

    #[test]
    fn an_alter_table_that_touches_one_column_twice_is_reported() {
        const ADDS: &str = "ALTER TABLE t ADD COLUMN a INT64, ADD COLUMN b INT64";
        let dropped = |name: &str| AlterAction::DropColumn {
            is_if_exists: false,
            name: name.to_string(),
        };

        let mut stmt = analyzed(ADDS);
        let AlterAction::AddColumn(second) = &mut alter(&mut stmt).alter_action_list[1] else {
            unreachable!("the second action is an ADD COLUMN")
        };
        second.column_definition.name = "a".to_string();
        assert_eq!(kinds(&stmt), vec![ViolationKind::MalformedAlterAction]);

        for (sql, second) in [
            (
                "ALTER TABLE t DROP COLUMN x, DROP COLUMN label",
                dropped("x"),
            ),
            (ADDS, dropped("a")),
        ] {
            let mut stmt = analyzed(sql);
            alter(&mut stmt).alter_action_list[1] = second;
            assert_eq!(
                kinds(&stmt),
                vec![ViolationKind::MalformedAlterAction],
                "{sql}"
            );
        }

        let mut stmt = analyzed("ALTER TABLE t RENAME COLUMN x TO y");
        alter(&mut stmt)
            .alter_action_list
            .push(AlterAction::DropPrimaryKey { is_if_exists: true });
        assert_eq!(
            kinds(&stmt),
            vec![ViolationKind::MalformedAlterAction],
            "RENAME COLUMN goes alone",
        );
    }

    #[test]
    fn an_action_the_altered_object_does_not_admit_is_reported() {
        #[rustfmt::skip]
        let cases = [
            ("ALTER TABLE t ADD COLUMN a INT64", AlterObject::View),
            ("ALTER TABLE t RENAME TO u", AlterObject::Schema),
            ("ALTER TABLE t ALTER COLUMN x SET OPTIONS(description = 'd')", AlterObject::Model),
            ("ALTER TABLE t SET DEFAULT COLLATE 'und:ci'", AlterObject::View),
            ("ALTER TABLE t DROP PRIMARY KEY", AlterObject::Model),
        ];
        for (sql, object) in cases {
            let mut stmt = analyzed(sql);
            alter(&mut stmt).object = object;
            assert_eq!(
                kinds(&stmt),
                vec![ViolationKind::MalformedAlterAction],
                "`{sql}` re-labelled as an ALTER {} carries an action the resolver would have \
                 rejected for that object",
                object.written(),
            );
        }
        for (sql, object, why) in [
            (
                "ALTER TABLE t DROP PRIMARY KEY, DROP CONSTRAINT c",
                AlterObject::View,
                "a constraint action goes with every object but a MODEL",
            ),
            (
                "ALTER TABLE t ALTER COLUMN x SET OPTIONS(description = 'd')",
                AlterObject::MaterializedView,
                "IsAlterColumnOptionsAllowed names TABLE, VIEW and MATERIALIZED VIEW, so the \
                 MATERIALIZED VIEW tree this port never builds is still a legal shape",
            ),
        ] {
            let mut stmt = analyzed(sql);
            alter(&mut stmt).object = object;
            assert_eq!(kinds(&stmt), Vec::new(), "{why}");
        }
    }

    #[test]
    fn an_alter_column_action_naming_no_column_is_reported() {
        for (sql, blank) in [
            (
                "ALTER TABLE t ALTER COLUMN x SET OPTIONS(description = 'd')",
                AlterAction::AlterColumnOptions {
                    is_if_exists: false,
                    column: String::new(),
                    option_list: Vec::new(),
                },
            ),
            (
                "ALTER TABLE t ALTER COLUMN x DROP NOT NULL",
                AlterAction::AlterColumnDropNotNull {
                    is_if_exists: false,
                    column: String::new(),
                },
            ),
            (
                "ALTER TABLE t ALTER COLUMN x DROP DEFAULT",
                AlterAction::AlterColumnDropDefault {
                    is_if_exists: false,
                    column: String::new(),
                },
            ),
        ] {
            let mut stmt = analyzed(sql);
            alter(&mut stmt).alter_action_list[0] = blank;
            assert_eq!(
                kinds(&stmt),
                vec![ViolationKind::MalformedAlterAction],
                "{sql}"
            );
        }
    }

    #[test]
    fn set_data_type_parameters_the_new_type_cannot_carry_are_reported() {
        let mut stmt = analyzed("ALTER TABLE t ALTER COLUMN x SET DATA TYPE NUMERIC");
        let AlterAction::AlterColumnSetDataType(set) = &mut alter(&mut stmt).alter_action_list[0]
        else {
            unreachable!("the only action is a SET DATA TYPE")
        };
        let parameters = TypeParameters::NumericDigits {
            precision: ParameterBound::Integer(5),
            scale: 1,
        };
        set.updated_type_parameters = parameters;
        set.updated_type_parameter_tree.parameters = parameters;
        set.updated_annotations = Some(ColumnAnnotations {
            type_parameters: parameters,
            ..ColumnAnnotations::default()
        });
        set.updated_type = Type::Int64;
        assert_eq!(
            kinds(&stmt),
            vec![ViolationKind::TypeMismatch; 3],
            "one report each for the action's scalar parameters, its recursive parameter tree, \
             and the annotations carrying the same pair"
        );
    }

    #[test]
    fn type_parameters_must_fit_the_annotated_type() {
        for parameters in [
            TypeParameters::StringLength(ParameterBound::Integer(5)),
            TypeParameters::NumericDigits {
                precision: ParameterBound::Integer(5),
                scale: 2,
            },
        ] {
            let stmt = perturbed!(
                "CREATE TABLE ct (x INT64 NOT NULL)",
                NodeMut::ColumnAnnotations(annotations) => {
                    annotations.type_parameters = parameters;
                }
            );
            assert!(
                kinds(&stmt).contains(&ViolationKind::TypeMismatch),
                "INT64 takes no type parameters at all, so {parameters:?} is a malformed tree"
            );
        }
        let stmt = perturbed!(
            "CREATE TABLE ct (x STRING(5))",
            NodeMut::ColumnAnnotations(annotations) => {
                annotations.type_parameters =
                    TypeParameters::StringLength(ParameterBound::Integer(0));
            }
        );
        assert!(
            kinds(&stmt).contains(&ViolationKind::TypeMismatch),
            "a length of zero is out of the domain a STRING length accepts"
        );
    }

    #[test]
    fn a_primary_key_offset_past_the_column_definitions_is_reported() {
        let mut stmt = analyzed("CREATE TABLE d.s (a INT64, PRIMARY KEY (a) NOT ENFORCED)");
        let Statement::CreateTable(c) = &mut stmt else {
            panic!("expected a create table");
        };
        c.base
            .primary_key
            .as_mut()
            .expect("has a key")
            .column_offset_list = vec![7];
        assert!(kinds(&stmt).contains(&ViolationKind::LengthMismatch));
    }
}

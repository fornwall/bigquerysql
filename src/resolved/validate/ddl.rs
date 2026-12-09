use super::{IdSet, Validator, ViolationKind};
use crate::ascii::NameSet;
use crate::resolved::{
    AlterAction, AlterObjectStmt, ColumnAnnotations, ColumnDefinition, CreateModelStmt,
    CreateTableBase, CreateViewBase, Scan,
};
use crate::types::Type;

impl Validator<'_> {
    pub(super) fn check_create_view_base(
        &mut self,
        node: &'static str,
        base: &CreateViewBase,
    ) -> IdSet {
        let produced = match &base.query {
            Some(query) => {
                self.report_if(
                    base.sql.is_empty(),
                    ViolationKind::UnrecordedWrittenSql,
                    node,
                    || "the written SQL of the view body was not recorded",
                );
                IdSet::from_columns(query.column_list())
            }
            None => {
                self.report_if(
                    !base.sql.is_empty(),
                    ViolationKind::ContradictoryStatementModifiers,
                    node,
                    || "a view with no query carries the written SQL of one",
                );
                IdSet::default()
            }
        };
        self.check_output_columns(node, &base.output_column_list, &produced);
        if base.is_value_table && base.query.is_some() {
            self.check_value_table_output(node, &base.output_column_list);
        }
        self.check_len(
            node,
            "output_column_list",
            base.output_column_list.len(),
            "column_definition_list",
            base.column_definition_list.len(),
        );
        for (oc, cd) in base
            .output_column_list
            .iter()
            .zip(&base.column_definition_list)
        {
            if oc.column.ty != cd.ty {
                self.report(
                    ViolationKind::TypeMismatch,
                    node,
                    format!(
                        "column definition {} is {} where the output column it matches is {}",
                        cd.name,
                        cd.ty.debug_string(),
                        oc.column.ty.debug_string(),
                    ),
                );
            }
            if let Some(a) = &cd.annotations {
                self.check_annotation_shape(&cd.ty, a);
            }
        }
        produced
    }

    pub(super) fn check_derived_table_sources(&mut self, c: &crate::resolved::CreateTableStmt) {
        const NODE: &str = "CreateTableStmt";
        for (message, held) in [
            (
                "CLONE and LIKE cannot both be used for CREATE TABLE",
                c.base.like_table.is_some() && c.clone_from.is_some(),
            ),
            (
                "COPY and LIKE cannot both be used for CREATE TABLE",
                c.base.like_table.is_some() && c.copy_from.is_some(),
            ),
            (
                "COPY and CLONE cannot both be used for CREATE TABLE",
                c.clone_from.is_some() && c.copy_from.is_some(),
            ),
        ] {
            self.report_if(
                held,
                ViolationKind::ContradictoryStatementModifiers,
                NODE,
                || message,
            );
        }
        for source in [c.clone_from.as_ref(), c.copy_from.as_ref()]
            .into_iter()
            .flatten()
        {
            self.check_clone_source_shape(NODE, source);
        }
    }

    pub(super) fn check_clone_source_shape(&mut self, node: &'static str, source: &Scan) {
        let shaped = match source {
            Scan::Table(_) => true,
            Scan::Filter(f) => matches!(&*f.input, Scan::Table(_)),
            _ => false,
        };
        self.report_if(
            !shaped,
            ViolationKind::MalformedCloneSource,
            node,
            || "a CLONE or COPY source is a table scan, or a filter over one",
        );
    }

    pub(super) fn check_create_table_base(&mut self, node: &'static str, base: &CreateTableBase) {
        self.check_collation(node, &Type::String, &base.collation_name);
        let columns = base.column_definition_list.len();
        let offsets = base
            .primary_key
            .iter()
            .flat_map(|pk| pk.column_offset_list.iter().map(|at| ("PRIMARY KEY", *at)))
            .chain(base.foreign_key_list.iter().flat_map(|fk| {
                fk.referencing_column_offset_list
                    .iter()
                    .map(|at| ("FOREIGN KEY", *at))
            }));
        for (which, at) in offsets.filter(|&(_, at)| at >= columns) {
            self.report(
                ViolationKind::LengthMismatch,
                node,
                format!(
                    "{which} names column offset {at}, past the end of the {columns} column \
                     definition(s)",
                ),
            );
        }
        if let Some(pk) = &base.primary_key {
            self.check_len(
                node,
                "primary_key.column_offset_list",
                pk.column_offset_list.len(),
                "primary_key.column_name_list",
                pk.column_name_list.len(),
            );
        }
        for fk in &base.foreign_key_list {
            self.check_len(
                node,
                "foreign_key.referencing_column_offset_list",
                fk.referencing_column_offset_list.len(),
                "foreign_key.referenced_column_offset_list",
                fk.referenced_column_offset_list.len(),
            );
            let referenced = fk.referenced_table.columns().len();
            for &at in &fk.referenced_column_offset_list {
                if at >= referenced {
                    self.report(
                        ViolationKind::LengthMismatch,
                        node,
                        format!(
                            "FOREIGN KEY references column offset {at} of {}, which has \
                             {referenced} column(s)",
                            fk.referenced_table.name(),
                        ),
                    );
                }
            }
        }
    }

    pub(super) fn check_distinct_column_names<'a>(
        &mut self,
        node: &'static str,
        definitions: impl Iterator<Item = &'a ColumnDefinition>,
    ) {
        let mut seen = NameSet::default();
        for definition in definitions {
            self.report_if(
                !seen.insert(&definition.name),
                ViolationKind::DuplicateColumnName,
                node,
                || format!("column {} is defined twice", definition.name),
            );
        }
    }

    pub(super) fn check_create_model(&mut self, c: &CreateModelStmt) {
        if c.query.is_some() && !c.aliased_query_list.is_empty() {
            self.report(
                ViolationKind::ContradictoryStatementModifiers,
                "CreateModelStmt",
                "carries both a query and an aliased query list, and at most one may be set",
            );
        }
        let has_query = c.query.is_some() || !c.aliased_query_list.is_empty();
        if has_query
            && !(c.input_column_definition_list.is_empty()
                && c.output_column_definition_list.is_empty())
        {
            self.report(
                ViolationKind::ContradictoryStatementModifiers,
                "CreateModelStmt",
                "declares INPUT/OUTPUT columns beside a query, and the two are alternatives",
            );
        }
        self.report_if(
            c.query.is_none() && !c.output_column_list.is_empty(),
            ViolationKind::ContradictoryStatementModifiers,
            "CreateModelStmt",
            || "has output columns with no query for them to come from",
        );
        self.report_if(
            !c.is_remote && c.connection.is_some(),
            ViolationKind::ContradictoryStatementModifiers,
            "CreateModelStmt",
            || "names a connection without being remote",
        );
        self.check_distinct_column_names("CreateModelStmt", c.input_column_definition_list.iter());
        self.check_distinct_column_names("CreateModelStmt", c.output_column_definition_list.iter());
    }

    pub(super) fn check_alter_object_column_actions(&mut self, alter: &AlterObjectStmt) {
        let node = alter.object.node_name();
        let actions = &alter.alter_action_list;
        let mut added = NameSet::default();
        let mut dropped = NameSet::default();
        let mut renames = 0;
        for action in actions {
            if !alter.object.admits(action) {
                self.report(
                    ViolationKind::MalformedAlterAction,
                    node,
                    format!(
                        "{} is an action ALTER {} does not admit",
                        action.written(),
                        alter.object.written(),
                    ),
                );
            }
            match action {
                AlterAction::AddColumn(add) => {
                    let name = &add.column_definition.name;
                    self.report_if(
                        !added.insert(name),
                        ViolationKind::MalformedAlterAction,
                        node,
                        || format!("column added twice: {name}"),
                    );
                }
                AlterAction::DropColumn { name, .. } => {
                    self.report_if(
                        !dropped.insert(name),
                        ViolationKind::MalformedAlterAction,
                        node,
                        || format!("column dropped twice: {name}"),
                    );
                    self.report_if(
                        added.contains(name),
                        ViolationKind::MalformedAlterAction,
                        node,
                        || format!("newly added column is being dropped: {name}"),
                    );
                }
                AlterAction::RenameColumn { .. } => renames += 1,
                AlterAction::SetOptions { .. }
                | AlterAction::AddConstraint(_)
                | AlterAction::DropConstraint { .. }
                | AlterAction::DropPrimaryKey { .. }
                | AlterAction::RenameTo { .. }
                | AlterAction::SetCollate { .. }
                | AlterAction::AlterColumnOptions { .. }
                | AlterAction::AlterColumnDropNotNull { .. }
                | AlterAction::AlterColumnDropDefault { .. }
                | AlterAction::AlterColumnDropGenerated { .. }
                | AlterAction::AlterColumnSetDefault(_)
                | AlterAction::AlterColumnSetDataType(_)
                | AlterAction::Rebuild => {}
            }
        }
        self.report_if(
            renames > 0 && renames != actions.len(),
            ViolationKind::MalformedAlterAction,
            node,
            || "RENAME COLUMN cannot be used with another alter action",
        );
    }

    pub(super) fn check_alter_action(&mut self, action: &AlterAction) {
        let named = match action {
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
                if set
                    .existing_type
                    .as_ref()
                    .is_some_and(|ty| !set.existing_collation_names.is_compatible_with(ty))
                {
                    self.report(
                        ViolationKind::TypeMismatch,
                        "AlterColumnSetDataTypeAction",
                        "existing collation names cannot annotate the existing type",
                    );
                }
                if !set.updated_collation.is_compatible_with(&set.updated_type) {
                    self.report(
                        ViolationKind::TypeMismatch,
                        "AlterColumnSetDataTypeAction",
                        "updated collation cannot annotate the updated type",
                    );
                }
                if let Some(existing_type) = &set.existing_type
                    && !set
                        .existing_type_parameters
                        .is_compatible_with(existing_type)
                {
                    self.report(
                        ViolationKind::TypeMismatch,
                        "AlterColumnSetDataTypeAction",
                        format!(
                            "existing type parameters {:?} cannot annotate type {}",
                            set.existing_type_parameters,
                            existing_type.debug_string()
                        ),
                    );
                }
                if !set
                    .updated_type_parameters
                    .is_compatible_with(&set.updated_type)
                {
                    self.report(
                        ViolationKind::TypeMismatch,
                        "AlterColumnSetDataTypeAction",
                        format!(
                            "type parameters {:?} cannot annotate type {}",
                            set.updated_type_parameters,
                            set.updated_type.debug_string()
                        ),
                    );
                }
                if set.updated_type_parameter_tree.parameters != set.updated_type_parameters {
                    self.report(
                        ViolationKind::TypeMismatch,
                        "AlterColumnSetDataTypeAction",
                        "updated parameter tree root differs from updated_type_parameters",
                    );
                }
                if !set
                    .updated_type_parameter_tree
                    .is_compatible_with(&set.updated_type)
                {
                    self.report(
                        ViolationKind::TypeMismatch,
                        "AlterColumnSetDataTypeAction",
                        format!(
                            "updated type parameter tree {:?} cannot annotate type {}",
                            set.updated_type_parameter_tree,
                            set.updated_type.debug_string()
                        ),
                    );
                }
                if let Some(annotations) = &set.updated_annotations {
                    self.check_annotation_shape(&set.updated_type, annotations);
                }
                ("AlterColumnSetDataTypeAction", &set.column)
            }
            AlterAction::RenameTo { new_path } => {
                self.report_if(
                    new_path.is_empty(),
                    ViolationKind::MalformedAlterAction,
                    "RenameToAction",
                    || "new_path is empty",
                );
                return;
            }
            AlterAction::SetOptions { .. }
            | AlterAction::AddConstraint(_)
            | AlterAction::DropConstraint { .. }
            | AlterAction::DropPrimaryKey { .. }
            | AlterAction::SetCollate { .. }
            | AlterAction::Rebuild => return,
        };
        let (kind, name) = named;
        self.report_if(
            name.is_empty(),
            ViolationKind::MalformedAlterAction,
            kind,
            || "names an empty column",
        );
    }

    pub(super) fn check_annotation_shape(&mut self, ty: &Type, annotations: &ColumnAnnotations) {
        self.check_collation("ColumnAnnotations", ty, &annotations.collation_name);
        if !annotations.type_parameters.is_compatible_with(ty) {
            self.report(
                ViolationKind::TypeMismatch,
                "ColumnAnnotations",
                format!(
                    "type parameters {:?} cannot annotate type {}",
                    annotations.type_parameters,
                    ty.debug_string()
                ),
            );
        }
        let children = annotations.child_list.len();
        match ty {
            Type::Array(element) if children <= 1 => {
                if let Some(child) = annotations.child_list.first() {
                    self.check_annotation_shape(element, child);
                }
            }
            Type::Struct(fields) if children <= fields.len() => {
                for (field, child) in fields.iter().zip(&annotations.child_list) {
                    self.check_annotation_shape(&field.ty, child);
                }
            }
            _ if children == 0 => {}
            _ => {
                self.report(
                    ViolationKind::LengthMismatch,
                    "ColumnAnnotations",
                    format!(
                        "child_list has {children} entries, which type {} cannot describe",
                        ty.debug_string(),
                    ),
                );
            }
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
            precision: ParameterBound::Written(5),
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
            TypeParameters::StringLength(ParameterBound::Written(5)),
            TypeParameters::NumericDigits {
                precision: ParameterBound::Written(5),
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
                    TypeParameters::StringLength(ParameterBound::Written(0));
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

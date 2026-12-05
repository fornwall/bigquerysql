use super::*;
use crate::catalog::{
    TableValuedFunctionArgumentKind, TableValuedFunctionResult, TableValuedFunctionSignature,
};

macro_rules! create_header_of {
    ($out:expr, $depth:expr, $node:expr) => {
        create_header_of!($out, $depth, $node, &$node.option_list)
    };
    ($out:expr, $depth:expr, $node:expr, $options:expr) => {
        create_header(
            $out,
            $depth,
            &$node.name_path,
            $node.create_scope,
            $node.create_mode,
            $options,
        )
    };
}

impl QueryStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "QueryStmt")?;
        output_columns_block(out, depth + 1, &self.output_columns)?;
        if self.is_value_table {
            write_line!(out, depth + 1, "is_value_table")?;
        }
        self.query.dump(out, depth + 1)
    }
}

impl DmlValue {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        match self {
            DmlValue::Value(e) => e.dump(out, depth),
            DmlValue::Default(ty) => write!(out, "DMLDefault [{ty}]"),
        }
    }
}

impl InsertStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "InsertStmt")?;
        if self.insert_mode != InsertMode::OrError {
            write_line!(out, depth + 1, "insert_mode: {}", self.insert_mode.label())?;
        }
        write_line!(
            out,
            depth + 1,
            "insert_column_list: {}",
            Columns(&self.insert_column_list)
        )?;
        access_line(out, depth + 1, &self.column_access_list)?;
        if let Some(a) = &self.assert_rows_modified {
            nested_line(out, depth + 1, "assert_rows_modified", &a.rows)?;
        }
        table_block(out, depth + 1, "table_scan", &self.table_scan)?;
        match &self.source {
            InsertSource::Rows(row_list) => {
                for row in row_list {
                    write_line!(out, depth + 1, "InsertRow")?;
                    for value in &row.value_list {
                        nested_line(out, depth + 2, "value", value)?;
                    }
                }
            }
            InsertSource::Query {
                query,
                output_column_list,
            } => {
                write_line!(
                    out,
                    depth + 1,
                    "query_output_column_list: {}",
                    Columns(output_column_list)
                )?;
                scan_block(out, depth + 1, "query", query)?;
            }
        }
        Ok(())
    }
}

impl DeleteStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "DeleteStmt")?;
        access_line(out, depth + 1, &self.column_access_list)?;
        if let Some(a) = &self.assert_rows_modified {
            nested_line(out, depth + 1, "assert_rows_modified", &a.rows)?;
        }
        nested_line(out, depth + 1, "where_expr", &self.where_expr)?;
        table_block(out, depth + 1, "table_scan", &self.table_scan)
    }
}

impl UpdateStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "UpdateStmt")?;
        access_line(out, depth + 1, &self.column_access_list)?;
        if let Some(a) = &self.assert_rows_modified {
            nested_line(out, depth + 1, "assert_rows_modified", &a.rows)?;
        }
        nested_line(out, depth + 1, "where_expr", &self.where_expr)?;
        update_items_block(out, depth + 1, &self.update_item_list)?;
        table_block(out, depth + 1, "table_scan", &self.table_scan)?;
        if let Some(from) = &self.from_scan {
            scan_block(out, depth + 1, "from_scan", from)?;
        }
        Ok(())
    }
}

impl TruncateStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "TruncateStmt")?;
        table_block(out, depth + 1, "table_scan", &self.table_scan)
    }
}

impl MergeStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "MergeStmt")?;
        access_line(out, depth + 1, &self.column_access_list)?;
        nested_line(out, depth + 1, "merge_expr", &self.merge_expr)?;
        table_block(out, depth + 1, "table_scan", &self.table_scan)?;
        scan_block(out, depth + 1, "from_scan", &self.from_scan)?;
        for when in &self.when_clause_list {
            write_line!(
                out,
                depth + 1,
                "MergeWhen {} {}",
                when.match_type.label(),
                when.action_type.label()
            )?;
            if let Some(condition) = &when.match_expr {
                nested_line(out, depth + 2, "match_expr", condition)?;
            }
            if when.action_type == MergeActionType::Insert {
                write_line!(
                    out,
                    depth + 2,
                    "insert_column_list: {}",
                    Columns(&when.insert_column_list)
                )?;
                if let Some(row) = &when.insert_row {
                    for value in &row.value_list {
                        nested_line(out, depth + 2, "value", value)?;
                    }
                }
            }
            update_items_block(out, depth + 2, &when.update_item_list)?;
        }
        Ok(())
    }
}

impl CreateTableBase {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        create_header_of!(out, depth, self)?;
        for cd in &self.column_definition_list {
            column_definition_line(out, depth, cd)?;
        }
        if !self.pseudo_column_list.is_empty() {
            write_line!(
                out,
                depth,
                "pseudo_column_list: {}",
                Columns(&self.pseudo_column_list)
            )?;
        }
        if let Some(pk) = &self.primary_key {
            primary_key_line(out, depth, pk)?;
        }
        for fk in &self.foreign_key_list {
            foreign_key_line(out, depth, fk)?;
        }
        if let Some(like) = &self.like_table {
            write_line!(out, depth, "like_table: {}", like.table.name())?;
        }
        connection_line(out, depth, self.connection.as_ref())
    }
}

fn column_definition_line(
    out: &mut dyn fmt::Write,
    depth: usize,
    cd: &ColumnDefinition,
) -> fmt::Result {
    write_line!(
        out,
        depth,
        "ColumnDefinition {} [{}] := {}",
        cd.name,
        cd.ty,
        Col(&cd.column)
    )?;
    if let Some(a) = &cd.annotations {
        a.dump(out, depth + 1)?;
    }
    match &cd.default_value {
        Some(default_value) => default_value.dump(out, depth + 1),
        None => Ok(()),
    }
}

fn primary_key_line(out: &mut dyn fmt::Write, depth: usize, pk: &PrimaryKey) -> fmt::Result {
    indent(out, depth)?;
    write!(out, "primary_key: [{}]", pk.column_name_list.join(", "))?;
    if pk.unenforced {
        out.write_str(" NOT ENFORCED")?;
    }
    if !pk.constraint_name.is_empty() {
        write!(out, " CONSTRAINT {}", pk.constraint_name)?;
    }
    out.write_char('\n')?;
    options_block(out, depth + 1, "option_list", &pk.option_list)
}

fn foreign_key_line(out: &mut dyn fmt::Write, depth: usize, fk: &ForeignKey) -> fmt::Result {
    indent(out, depth)?;
    write!(
        out,
        "foreign_key: [{}] REFERENCES {} {:?} MATCH {} ON UPDATE {} ON DELETE {}{}",
        fk.referencing_column_list.join(", "),
        fk.referenced_table.name(),
        fk.referenced_column_offset_list,
        fk.match_mode.label(),
        fk.update_action.label(),
        fk.delete_action.label(),
        if fk.enforced {
            " ENFORCED"
        } else {
            " NOT ENFORCED"
        },
    )?;
    if !fk.constraint_name.is_empty() {
        write!(out, " CONSTRAINT {}", fk.constraint_name)?;
    }
    out.write_char('\n')?;
    options_block(out, depth + 1, "option_list", &fk.option_list)
}

impl ColumnAnnotations {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        if self.not_null {
            write_line!(out, depth, "not_null")?;
        }
        if let Some(parameters) = self.type_parameters.debug_string() {
            write_line!(out, depth, "type_parameters: {parameters}")?;
        }
        options_block(out, depth, "option_list", &self.option_list)?;
        for (i, child) in self.child_list.iter().enumerate() {
            write_line!(out, depth, "child {i}:")?;
            child.dump(out, depth + 1)?;
        }
        Ok(())
    }
}

impl CreateTableStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "CreateTableStmt")?;
        self.base.dump(out, depth + 1)?;
        if let Some(clone_from) = &self.clone_from {
            scan_block(out, depth + 1, "clone_from", clone_from)?;
        }
        if let Some(copy_from) = &self.copy_from {
            scan_block(out, depth + 1, "copy_from", copy_from)?;
        }
        expr_block(out, depth + 1, "partition_by_list", &self.partition_by_list)?;
        expr_block(out, depth + 1, "cluster_by_list", &self.cluster_by_list)
    }
}

impl CreateTableAsSelectStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "CreateTableAsSelectStmt")?;
        self.base.dump(out, depth + 1)?;
        expr_block(out, depth + 1, "partition_by_list", &self.partition_by_list)?;
        expr_block(out, depth + 1, "cluster_by_list", &self.cluster_by_list)?;
        output_columns_block(out, depth + 1, &self.output_column_list)?;
        scan_block(out, depth + 1, "query", &self.query)
    }
}

impl CreateExternalTableStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "CreateExternalTableStmt")?;
        self.base.dump(out, depth + 1)?;
        let Some(with_partition_columns) = &self.with_partition_columns else {
            return Ok(());
        };
        write_line!(out, depth + 1, "with_partition_columns:")?;
        for cd in &with_partition_columns.column_definition_list {
            column_definition_line(out, depth + 2, cd)?;
        }
        Ok(())
    }
}

impl CreateModelStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "CreateModelStmt")?;
        create_header_of!(out, depth + 1, self)?;
        if self.is_remote {
            write_line!(out, depth + 1, "is_remote")?;
        }
        connection_line(out, depth + 1, self.connection.as_ref())?;
        for (label, list) in [
            (
                "input_column_definition_list",
                &self.input_column_definition_list,
            ),
            (
                "output_column_definition_list",
                &self.output_column_definition_list,
            ),
        ] {
            if list.is_empty() {
                continue;
            }
            write_line!(out, depth + 1, "{label}:")?;
            for cd in list {
                column_definition_line(out, depth + 2, cd)?;
            }
        }
        output_columns_block(out, depth + 1, &self.output_column_list)?;
        if let Some(query) = &self.query {
            scan_block(out, depth + 1, "query", query)?;
        }
        for aliased in &self.aliased_query_list {
            write_line!(out, depth + 1, "aliased_query {}:", aliased.alias)?;
            output_columns_block(out, depth + 2, &aliased.output_column_list)?;
            scan_block(out, depth + 2, "query", &aliased.query)?;
        }
        Ok(())
    }
}

fn connection_line(
    out: &mut dyn fmt::Write,
    depth: usize,
    connection: Option<&Connection>,
) -> fmt::Result {
    let Some(connection) = connection else {
        return Ok(());
    };
    indent(out, depth)?;
    writeln!(out, "connection: {}", connection.connection.full_name())
}

impl CreateViewStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "CreateViewStmt")?;
        self.base.dump(out, depth + 1)
    }
}

impl CreateMaterializedViewStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "CreateMaterializedViewStmt")?;
        self.base.dump(out, depth + 1)?;
        expr_block(out, depth + 1, "partition_by_list", &self.partition_by_list)?;
        expr_block(out, depth + 1, "cluster_by_list", &self.cluster_by_list)?;
        match &self.replica_source {
            None => Ok(()),
            Some(source) => table_block(out, depth + 1, "replica_source", source),
        }
    }
}

impl CreateViewBase {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        create_header_of!(out, depth, self)?;
        output_columns_block(out, depth, &self.output_column_list)?;
        if self.recursive {
            write_line!(out, depth, "recursive")?;
        }
        if self.has_explicit_columns {
            write_line!(out, depth, "has_explicit_columns")?;
        }
        if self.sql_security != SqlSecurity::Unspecified {
            write_line!(out, depth, "sql_security: {}", self.sql_security.label())?;
        }
        for cd in &self.column_definition_list {
            column_definition_line(out, depth, cd)?;
        }
        match &self.query {
            None => Ok(()),
            Some(query) => {
                write_line!(out, depth, "sql: {}", self.sql)?;
                scan_block(out, depth, "query", query)
            }
        }
    }
}

impl CreateFunctionStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "CreateFunctionStmt")?;
        create_header_of!(out, depth + 1, self)?;
        indent(out, depth + 1)?;
        writeln!(out, "signature: {}", signature_text(&self.signature))?;
        if self.is_aggregate {
            write_line!(out, depth + 1, "is_aggregate")?;
        }
        write_line!(out, depth + 1, "language: {}", self.language)?;
        write_line!(out, depth + 1, "code: {}", self.code)?;
        if self.has_explicit_return_type {
            write_line!(out, depth + 1, "has_explicit_return_type")?;
        }
        if self.sql_security != SqlSecurity::Unspecified {
            indent(out, depth + 1)?;
            writeln!(out, "sql_security: {}", self.sql_security.label())?;
        }
        if self.determinism_level != DeterminismLevel::Unspecified {
            indent(out, depth + 1)?;
            writeln!(out, "determinism_level: {}", self.determinism_level.label())?;
        }
        for cc in &self.aggregate_expression_list {
            computed_column_line(out, depth + 1, Some("aggregate"), cc)?;
        }
        if let Some(expr) = &self.function_expression {
            nested_line(out, depth + 1, "function_expression", expr)?;
        }
        Ok(())
    }
}

fn tvf_signature_text(signature: &TableValuedFunctionSignature) -> String {
    let arguments = signature
        .arguments
        .iter()
        .map(|argument| {
            let text = match &argument.kind {
                TableValuedFunctionArgumentKind::Scalar(ty) => ty.to_string(),
                TableValuedFunctionArgumentKind::AnyScalar => "ANY TYPE".to_string(),
                TableValuedFunctionArgumentKind::AnyRelation => "ANY TABLE".to_string(),
                TableValuedFunctionArgumentKind::RelationWithSchema { columns, .. } => {
                    tvf_relation_text(columns)
                }
                TableValuedFunctionArgumentKind::AnyModel => "ANY MODEL".to_string(),
                TableValuedFunctionArgumentKind::AnyConnection => "ANY CONNECTION".to_string(),
                TableValuedFunctionArgumentKind::AnyDescriptor { .. } => {
                    "ANY DESCRIPTOR".to_string()
                }
            };
            match &argument.name {
                Some(name) => format!("{text} {name}"),
                None => text,
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    let result = match &signature.result {
        TableValuedFunctionResult::AnyRelation => "ANY TABLE".to_string(),
        TableValuedFunctionResult::RelationWithSchema(columns) => tvf_relation_text(columns),
    };
    format!("({arguments}) -> {result}")
}

fn tvf_relation_text(columns: &[crate::catalog::Column]) -> String {
    format!(
        "TABLE<{}>",
        columns
            .iter()
            .map(|column| if column.name().is_empty() {
                column.ty().to_string()
            } else {
                format!("{} {}", column.name(), column.ty())
            })
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn signature_type_text(ty: &ScalarFunctionSignatureType) -> String {
    match ty {
        ScalarFunctionSignatureType::Concrete(ty) => ty.to_string(),
        ScalarFunctionSignatureType::AnyType => "ANY TYPE".to_string(),
    }
}

fn signature_text(signature: &ScalarFunctionSignature) -> String {
    let arguments = signature
        .arguments
        .iter()
        .map(|argument| {
            let not_aggregate = if argument.is_not_aggregate {
                "{is_not_aggregate: true} "
            } else {
                ""
            };
            format!(
                "{} {not_aggregate}{}",
                signature_type_text(&argument.ty),
                argument.name
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "({arguments}) -> {}",
        signature_type_text(&signature.result)
    )
}

impl CreateTableFunctionStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "CreateTableFunctionStmt")?;
        create_header_of!(out, depth + 1, self)?;
        write_line!(
            out,
            depth + 1,
            "argument_name_list: [{}]",
            self.argument_name_list.join(", ")
        )?;
        indent(out, depth + 1)?;
        writeln!(out, "signature: {}", tvf_signature_text(&self.signature))?;
        write_line!(out, depth + 1, "language: {}", self.language)?;
        write_line!(out, depth + 1, "code: {}", self.code)?;
        if self.has_explicit_return_schema {
            write_line!(out, depth + 1, "has_explicit_return_schema")?;
        }
        if self.is_value_table {
            write_line!(out, depth + 1, "is_value_table")?;
        }
        if self.sql_security != SqlSecurity::Unspecified {
            indent(out, depth + 1)?;
            writeln!(out, "sql_security: {}", self.sql_security.label())?;
        }
        output_columns_block(out, depth + 1, &self.output_column_list)?;
        match &self.query {
            Some(query) => scan_block(out, depth + 1, "query", query),
            None => Ok(()),
        }
    }
}

fn procedure_signature_text(signature: &ProcedureSignature) -> String {
    let arguments = signature
        .arguments
        .iter()
        .map(|argument| {
            let ty = match &argument.kind {
                ProcedureArgumentKind::Scalar(ty) => ty.to_string(),
                ProcedureArgumentKind::AnyType => "ANY TYPE".to_string(),
                ProcedureArgumentKind::AnyTable => "ANY TABLE".to_string(),
                ProcedureArgumentKind::Relation(columns) => tvf_relation_text(columns),
            };
            let mode = match argument.mode.label() {
                Some(mode) => format!("{{procedure_argument_mode: {mode}}} "),
                None => String::new(),
            };
            format!("{ty} {mode}{}", argument.name)
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("({arguments}) -> <void>")
}

impl CreateProcedureStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "CreateProcedureStmt")?;
        create_header_of!(out, depth + 1, self)?;
        write_line!(
            out,
            depth + 1,
            "argument_name_list: [{}]",
            self.argument_name_list.join(", ")
        )?;
        write_line!(
            out,
            depth + 1,
            "signature: {}",
            procedure_signature_text(&self.signature)
        )?;
        if !self.procedure_body.is_empty() {
            write_line!(
                out,
                depth + 1,
                "procedure_body: {}",
                crate::encoding::literal::to_string_literal(&self.procedure_body)
            )?;
        }
        if !self.language.is_empty() {
            write_line!(out, depth + 1, "language: {}", self.language)?;
        }
        if !self.code.is_empty() {
            write_line!(out, depth + 1, "code: {}", self.code)?;
        }
        if self.external_security != SqlSecurity::Unspecified {
            indent(out, depth + 1)?;
            writeln!(out, "external_security: {}", self.external_security.label())?;
        }
        Ok(())
    }
}

impl CreateSnapshotTableStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "CreateSnapshotTableStmt")?;
        create_header_of!(out, depth + 1, self)?;
        scan_block(out, depth + 1, "clone_from", &self.clone_from)
    }
}

impl CreateSchemaStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "CreateSchemaStmt")?;
        create_header_of!(out, depth + 1, self)
    }
}

impl CreatePropertyGraphStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "CreatePropertyGraphStmt")?;
        create_header_of!(out, depth + 1, self, &[])?;
        element_table_block(out, depth + 1, "node_table_list", &self.node_table_list)?;
        element_table_block(out, depth + 1, "edge_table_list", &self.edge_table_list)?;
        if !self.label_list.is_empty() {
            write_line!(out, depth + 1, "label_list:")?;
            for label in &self.label_list {
                write_line!(
                    out,
                    depth + 2,
                    "GraphElementLabel(name=\"{}\", property_declaration_name_list=[{}])",
                    label.name,
                    label.property_declaration_name_list.join(", ")
                )?;
            }
        }
        if self.property_declaration_list.is_empty() {
            return Ok(());
        }
        write_line!(out, depth + 1, "property_declaration_list:")?;
        for declaration in &self.property_declaration_list {
            write_line!(
                out,
                depth + 2,
                "GraphPropertyDeclaration(name=\"{}\", type={})",
                declaration.name,
                declaration.ty
            )?;
        }
        Ok(())
    }
}

fn element_table_block(
    out: &mut dyn fmt::Write,
    depth: usize,
    label: &str,
    tables: &[GraphElementTable],
) -> fmt::Result {
    if tables.is_empty() {
        return Ok(());
    }
    write_line!(out, depth, "{label}:")?;
    for table in tables {
        table.dump(out, depth + 1)?;
    }
    Ok(())
}

impl GraphElementTable {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "GraphElementTable")?;
        write_line!(out, depth + 1, "alias: {}", self.alias)?;
        table_block(out, depth + 1, "input_scan", &self.input_scan)?;
        expr_block(out, depth + 1, "key_list", &self.key_list)?;
        if let Some(reference) = &self.source_node_reference {
            reference.dump(out, depth + 1, "source_node_reference")?;
        }
        if let Some(reference) = &self.dest_node_reference {
            reference.dump(out, depth + 1, "dest_node_reference")?;
        }
        write_line!(
            out,
            depth + 1,
            "label_name_list: [{}]",
            self.label_name_list.join(", ")
        )?;
        if self.property_definition_list.is_empty() {
            return Ok(());
        }
        write_line!(out, depth + 1, "property_definition_list:")?;
        for definition in &self.property_definition_list {
            definition.dump(out, depth + 2)?;
        }
        Ok(())
    }
}

impl GraphNodeTableReference {
    fn dump(&self, out: &mut dyn fmt::Write, depth: usize, label: &str) -> fmt::Result {
        write_line!(out, depth, "{label}:")?;
        write_line!(
            out,
            depth + 1,
            "node_table_identifier: {}",
            self.node_table_identifier
        )?;
        expr_block(
            out,
            depth + 1,
            "edge_table_column_list",
            &self.edge_table_column_list,
        )?;
        expr_block(
            out,
            depth + 1,
            "node_table_column_list",
            &self.node_table_column_list,
        )
    }
}

impl GraphPropertyDefinition {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "GraphPropertyDefinition")?;
        if self.is_measure {
            write_line!(out, depth + 1, "is_measure: true")?;
        }
        nested_line(out, depth + 1, "expr", &self.expr)?;
        write_line!(out, depth + 1, "sql: {}", self.sql)?;
        write_line!(
            out,
            depth + 1,
            "property_declaration_name: {}",
            self.property_declaration_name
        )?;
        options_block(out, depth + 1, "option_list", &self.option_list)
    }
}

impl CreateRowAccessPolicyStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        indent(out, depth)?;
        write!(out, "CreateRowAccessPolicyStmt")?;
        if !self.name.is_empty() {
            write!(out, " {}", self.name)?;
        }
        write!(out, " ON {}", self.target_name_path.join("."))?;
        if self.create_mode != CreateMode::CreateDefault {
            write!(out, " {}", self.create_mode.label())?;
        }
        out.write_char('\n')?;
        for grantee in &self.grantee_expr_list {
            nested_line(out, depth + 1, "grantee", grantee)?;
        }
        table_block(out, depth + 1, "table_scan", &self.table_scan)?;
        nested_line(out, depth + 1, "predicate", &self.predicate)?;
        write_line!(out, depth + 1, "predicate_str: {}", self.predicate_str)
    }
}

impl DropRowAccessPolicyStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        indent(out, depth)?;
        if self.is_drop_all {
            write!(out, "DropRowAccessPolicyStmt ALL")?;
        } else {
            write!(out, "DropRowAccessPolicyStmt {}", self.name)?;
        }
        write!(out, " ON {}", self.target_name_path.join("."))?;
        if self.is_if_exists {
            out.write_str(" IF EXISTS")?;
        }
        out.write_char('\n')
    }
}

macro_rules! dcl_statements {
    ($($stmt:ident),+ $(,)?) => {$(
        impl $stmt {
            pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
                dump_dcl(
                    out,
                    depth,
                    stringify!($stmt),
                    &self.privilege_list,
                    &self.object_type_list,
                    &self.name_path,
                    &self.grantee_expr_list,
                )
            }
        }
    )+};
}

dcl_statements!(GrantStmt, RevokeStmt);

fn dump_dcl(
    out: &mut dyn fmt::Write,
    depth: usize,
    node_name: &str,
    privilege_list: &[Privilege],
    object_type_list: &[String],
    name_path: &[String],
    grantee_expr_list: &[Expr],
) -> fmt::Result {
    indent(out, depth)?;
    write!(out, "{node_name}")?;
    if !object_type_list.is_empty() {
        write!(out, " ON {}", object_type_list.join(" "))?;
    }
    writeln!(out, " {}", name_path.join("."))?;
    if privilege_list.is_empty() {
        write_line!(out, depth + 1, "privilege_list: ALL")?;
    }
    for privilege in privilege_list {
        indent(out, depth + 1)?;
        write!(out, "Privilege {}", privilege.action_type)?;
        if privilege.unit_list.is_empty() {
            out.write_char('\n')?;
        } else {
            let units: Vec<String> = privilege
                .unit_list
                .iter()
                .map(|unit| unit.name_path.join("."))
                .collect();
            writeln!(out, "({})", units.join(", "))?;
        }
    }
    for grantee in grantee_expr_list {
        nested_line(out, depth + 1, "grantee", grantee)?;
    }
    Ok(())
}

impl DropStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        indent(out, depth)?;
        write!(
            out,
            "DropStmt {} {}",
            self.object_type,
            self.name_path.join(".")
        )?;
        if self.is_if_exists {
            out.write_str(" IF EXISTS")?;
        }
        if self.drop_mode != DropMode::Unspecified {
            write!(out, " {}", self.drop_mode.label())?;
        }
        out.write_char('\n')
    }
}

impl DropFunctionStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        indent(out, depth)?;
        write!(out, "DropFunctionStmt {}", self.name_path.join("."))?;
        if let Some(types) = &self.argument_types {
            write!(
                out,
                "({})",
                types
                    .iter()
                    .map(Type::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            )?;
        }
        if self.is_if_exists {
            out.write_str(" IF EXISTS")?;
        }
        out.write_char('\n')
    }
}

fn name_path_line(
    out: &mut dyn fmt::Write,
    depth: usize,
    node_name: &str,
    name_path: &[String],
    is_if_exists: bool,
) -> fmt::Result {
    indent(out, depth)?;
    write!(out, "{node_name} {}", name_path.join("."))?;
    if is_if_exists {
        out.write_str(" IF EXISTS")?;
    }
    out.write_char('\n')
}

macro_rules! name_path_line {
    ($out:expr, $depth:expr, $name:expr, $node:expr) => {
        name_path_line($out, $depth, $name, &$node.name_path, $node.is_if_exists)
    };
}

impl DropTableFunctionStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        name_path_line!(out, depth, "DropTableFunctionStmt", self)
    }
}

impl DropMaterializedViewStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        name_path_line!(out, depth, "DropMaterializedViewStmt", self)
    }
}

impl DropSnapshotTableStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        name_path_line!(out, depth, "DropSnapshotTableStmt", self)
    }
}

impl CreateEntityStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "CreateEntityStmt")?;
        create_header_of!(out, depth + 1, self, &[])?;
        write_line!(out, depth + 1, "entity_type: {}", self.entity_type)?;
        if let Some(json) = &self.entity_body_json {
            write_line!(out, depth + 1, "entity_body_json: {json}")?;
        }
        if let Some(text) = &self.entity_body_text {
            write_line!(
                out,
                depth + 1,
                "entity_body_text: {}",
                crate::encoding::literal::to_string_literal(text)
            )?;
        }
        options_block(out, depth + 1, "option_list", &self.option_list)
    }
}

impl AlterEntityStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        if self.name_path.is_empty() {
            write_line!(out, depth, "AlterEntityStmt")?;
        } else {
            name_path_line!(out, depth, "AlterEntityStmt", self)?;
        }
        write_line!(out, depth + 1, "entity_type: {}", self.entity_type)?;
        for action in &self.alter_action_list {
            action.dump(out, depth + 1)?;
        }
        Ok(())
    }
}

impl CreateIndexStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        indent(out, depth)?;
        write!(
            out,
            "CreateIndexStmt {} ON {}",
            self.name_path.join("."),
            self.table_name_path.join(".")
        )?;
        write!(out, " {}", self.index_type.label())?;
        if self.index_all_columns {
            out.write_str(" ALL COLUMNS")?;
        }
        if self.create_mode != CreateMode::CreateDefault {
            write!(out, " {}", self.create_mode.label())?;
        }
        out.write_char('\n')?;
        table_block(out, depth + 1, "table_scan", &self.table_scan)?;
        if !self.index_item_list.is_empty() {
            write_line!(out, depth + 1, "index_item_list:")?;
            for item in &self.index_item_list {
                nested_line(out, depth + 2, "IndexItem", &item.column_ref)?;
            }
        }
        expr_block(
            out,
            depth + 1,
            "storing_expression_list",
            &self.storing_expression_list,
        )?;
        options_block(out, depth + 1, "option_list", &self.option_list)
    }
}

impl AlterIndexStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        indent(out, depth)?;
        write!(out, "AlterIndexStmt {}", self.name_path.join("."))?;
        if !self.table_name_path.is_empty() {
            write!(out, " ON {}", self.table_name_path.join("."))?;
        }
        write!(out, " {}", self.index_type.label())?;
        if self.is_if_exists {
            out.write_str(" IF EXISTS")?;
        }
        out.write_char('\n')?;
        if let Some(table_scan) = &self.table_scan {
            table_block(out, depth + 1, "table_scan", table_scan)?;
        }
        for action in &self.alter_action_list {
            action.dump(out, depth + 1)?;
        }
        Ok(())
    }
}

impl DropIndexStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        indent(out, depth)?;
        write!(out, "DropIndexStmt {}", self.name)?;
        if !self.table_name_path.is_empty() {
            write!(out, " ON {}", self.table_name_path.join("."))?;
        }
        write!(out, " {}", self.index_type.label())?;
        if self.is_if_exists {
            out.write_str(" IF EXISTS")?;
        }
        out.write_char('\n')
    }
}

impl ExportDataStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        indent(out, depth)?;
        out.write_str("ExportDataStmt")?;
        if self.is_value_table {
            out.write_str(" value_table")?;
        }
        out.write_char('\n')?;
        options_block(out, depth + 1, "option_list", &self.option_list)?;
        output_columns_block(out, depth + 1, &self.output_column_list)?;
        scan_block(out, depth + 1, "query", &self.query)
    }
}

impl ExportModelStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(
            out,
            depth,
            "ExportModelStmt {}",
            self.model_name_path.join(".")
        )?;
        options_block(out, depth + 1, "option_list", &self.option_list)
    }
}

impl LoadDataStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "LoadDataStmt {}", self.insertion_mode.label())?;
        self.base.dump(out, depth + 1)?;
        expr_block(out, depth + 1, "partition_by_list", &self.partition_by_list)?;
        expr_block(out, depth + 1, "cluster_by_list", &self.cluster_by_list)?;
        options_block(
            out,
            depth + 1,
            "from_files_option_list",
            &self.from_files_option_list,
        )
    }
}

impl CreateConnectionStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "CreateConnectionStmt")?;
        create_header(
            out,
            depth + 1,
            &self.name_path,
            CreateScope::CreateDefaultScope,
            self.create_mode,
            &self.option_list,
        )
    }
}

impl CreateExternalSchemaStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "CreateExternalSchemaStmt")?;
        connection_line(out, depth + 1, self.connection.as_ref())?;
        create_header_of!(out, depth + 1, self)
    }
}

impl UndropStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "UndropStmt {}", self.schema_object_kind)?;
        write_line!(out, depth + 1, "name_path: {}", self.name_path.join("."))?;
        if self.is_if_not_exists {
            write_line!(out, depth + 1, "is_if_not_exists")?;
        }
        if let Some(expr) = &self.for_system_time_expr {
            nested_line(out, depth + 1, "for_system_time_expr", expr)?;
        }
        options_block(out, depth + 1, "option_list", &self.option_list)
    }
}

impl AlterObjectStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        name_path_line!(out, depth, self.object.node_name(), self)?;
        for action in &self.alter_action_list {
            action.dump(out, depth + 1)?;
        }
        Ok(())
    }
}

impl AlterAction {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        let if_exists = |flag: &bool| if *flag { " IF EXISTS" } else { "" };
        match self {
            AlterAction::SetOptions { option_list } => {
                write_line!(out, depth, "SetOptionsAction")?;
                options_block(out, depth + 1, "option_list", option_list)
            }
            AlterAction::AddConstraint(a) => {
                indent(out, depth)?;
                write!(out, "AddConstraintAction")?;
                if a.is_if_not_exists {
                    out.write_str(" IF NOT EXISTS")?;
                }
                out.write_char('\n')?;
                match &a.constraint {
                    Constraint::PrimaryKey(pk) => primary_key_line(out, depth + 1, pk),
                    Constraint::ForeignKey(fk) => foreign_key_line(out, depth + 1, fk),
                }
            }
            AlterAction::DropConstraint { is_if_exists, name } => {
                write_line!(
                    out,
                    depth,
                    "DropConstraintAction {name}{}",
                    if_exists(is_if_exists)
                )
            }
            AlterAction::DropPrimaryKey { is_if_exists } => {
                indent(out, depth)?;
                writeln!(out, "DropPrimaryKeyAction{}", if_exists(is_if_exists))
            }
            AlterAction::AddColumn(a) => {
                write_line!(
                    out,
                    depth,
                    "AddColumnAction{}",
                    if a.is_if_not_exists {
                        " IF NOT EXISTS"
                    } else {
                        ""
                    }
                )?;
                column_definition_line(out, depth + 1, &a.column_definition)
            }
            AlterAction::DropColumn { is_if_exists, name } => {
                indent(out, depth)?;
                writeln!(out, "DropColumnAction {name}{}", if_exists(is_if_exists))
            }
            AlterAction::RenameColumn {
                is_if_exists,
                name,
                new_name,
            } => {
                write_line!(
                    out,
                    depth,
                    "RenameColumnAction {name} TO {new_name}{}",
                    if_exists(is_if_exists)
                )
            }
            AlterAction::RenameTo { new_path } => {
                write_line!(out, depth, "RenameToAction {}", new_path.join("."))
            }
            AlterAction::Rebuild => write_line!(out, depth, "RebuildAction"),
            AlterAction::SetCollate { collation_name } => {
                write_line!(
                    out,
                    depth,
                    "SetCollateClause {}",
                    collation_name.spec().unwrap_or_default()
                )
            }
            AlterAction::AlterColumnOptions {
                is_if_exists,
                column,
                option_list,
            } => {
                write_line!(
                    out,
                    depth,
                    "AlterColumnOptionsAction {column}{}",
                    if_exists(is_if_exists)
                )?;
                options_block(out, depth + 1, "option_list", option_list)
            }
            AlterAction::AlterColumnDropNotNull {
                is_if_exists,
                column,
            } => {
                write_line!(
                    out,
                    depth,
                    "AlterColumnDropNotNullAction {column}{}",
                    if_exists(is_if_exists)
                )
            }
            AlterAction::AlterColumnDropDefault {
                is_if_exists,
                column,
            } => {
                write_line!(
                    out,
                    depth,
                    "AlterColumnDropDefaultAction {column}{}",
                    if_exists(is_if_exists)
                )
            }
            AlterAction::AlterColumnDropGenerated {
                is_if_exists,
                column,
            } => {
                write_line!(
                    out,
                    depth,
                    "AlterColumnDropGeneratedAction {column}{}",
                    if_exists(is_if_exists)
                )
            }
            AlterAction::AlterColumnSetDataType(a) => {
                write_line!(
                    out,
                    depth,
                    "AlterColumnSetDataTypeAction {} [{}]{}",
                    a.column,
                    a.updated_type,
                    if_exists(&a.is_if_exists)
                )?;
                match &a.updated_annotations {
                    Some(annotations) => annotations.dump(out, depth + 1),
                    None => Ok(()),
                }
            }
            AlterAction::AlterColumnSetDefault(a) => {
                write_line!(
                    out,
                    depth,
                    "AlterColumnSetDefaultAction {}{}",
                    a.column,
                    if_exists(&a.is_if_exists)
                )?;
                a.default_value.dump(out, depth + 1)
            }
        }
    }
}

impl ColumnDefaultValue {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        nested_line(out, depth, "default", &self.expression)?;
        write_line!(out, depth, "default_sql: {}", self.sql)
    }
}

impl AlterTableSetOptionsStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        name_path_line!(out, depth, "AlterTableSetOptionsStmt", self)?;
        options_block(out, depth + 1, "option_list", &self.option_list)
    }
}

impl AssertStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "AssertStmt")?;
        nested_line(out, depth + 1, "expression", &self.expression)?;
        if self.description.is_empty() {
            return Ok(());
        }
        write_line!(out, depth + 1, "description: {}", self.description)
    }
}

impl CallStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "CallStmt")?;
        write_line!(
            out,
            depth + 1,
            "procedure: {}",
            self.procedure_name_path.join(".")
        )?;
        for argument in &self.argument_list {
            nested_line(out, depth + 1, "argument", &argument.expr)?;
        }
        Ok(())
    }
}

impl BeginStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "BeginStmt")?;
        if self.read_write_mode != TransactionReadWriteMode::ModeUnspecified {
            write_line!(
                out,
                depth + 1,
                "read_write_mode: {}",
                self.read_write_mode.label()
            )?;
        }
        if self.isolation_level_list.is_empty() {
            return Ok(());
        }
        write_line!(
            out,
            depth + 1,
            "isolation_level_list: {}",
            crate::lexer::keyword::to_path_literal(&self.isolation_level_list)
        )
    }
}

impl CommitStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "CommitStmt")
    }
}

impl RollbackStmt {
    pub(in crate::resolved) fn dump(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        write_line!(out, depth, "RollbackStmt")
    }
}

fn access_line(out: &mut dyn fmt::Write, depth: usize, list: &[ObjectAccess]) -> fmt::Result {
    indent(out, depth)?;
    out.write_str("column_access_list:")?;
    for (i, access) in list.iter().enumerate() {
        out.write_str(if i == 0 { " " } else { ", " })?;
        out.write_str(access.label())?;
    }
    out.write_char('\n')
}

fn update_items_block(out: &mut dyn fmt::Write, depth: usize, items: &[UpdateItem]) -> fmt::Result {
    for item in items {
        write_line!(out, depth, "UpdateItem")?;
        nested_line(out, depth + 1, "target", &item.target)?;
        nested_line(out, depth + 1, "set_value", &item.set_value)?;
    }
    Ok(())
}

fn scan_block(out: &mut dyn fmt::Write, depth: usize, label: &str, scan: &Scan) -> fmt::Result {
    write_line!(out, depth, "{label}:")?;
    scan.dump(out, depth + 1)
}

fn table_block(
    out: &mut dyn fmt::Write,
    depth: usize,
    label: &str,
    table: &TableScan,
) -> fmt::Result {
    write_line!(out, depth, "{label}:")?;
    table.dump_line(out, depth + 1)
}

fn output_columns_block(
    out: &mut dyn fmt::Write,
    depth: usize,
    list: &[OutputColumn],
) -> fmt::Result {
    if list.is_empty() {
        return Ok(());
    }
    write_line!(out, depth, "output_columns:")?;
    for oc in list {
        indent(out, depth + 1)?;
        writeln!(out, "{} := {} [{}]", oc.name, Col(&oc.column), oc.column.ty)?;
    }
    Ok(())
}

fn create_header(
    out: &mut dyn fmt::Write,
    depth: usize,
    name_path: &[String],
    scope: CreateScope,
    mode: CreateMode,
    options: &[ResolvedOption],
) -> fmt::Result {
    write_line!(out, depth, "name_path: {}", name_path.join("."))?;
    if scope != CreateScope::CreateDefaultScope {
        write_line!(out, depth, "create_scope: {}", scope.label())?;
    }
    if mode != CreateMode::CreateDefault {
        write_line!(out, depth, "create_mode: {}", mode.label())?;
    }
    options_block(out, depth, "option_list", options)
}

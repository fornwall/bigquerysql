//! Generic traversal of the resolved tree.
//!
//! [`Node`] borrows any resolved node and [`NodeMut`] borrows one mutably.
//! [`Visitable::descendants`] walks a tree in depth-first preorder, and
//! [`Descendants::skip_children`] prunes the walk below the node it last
//! yielded. [`VisitableMut::for_each_node_mut`] rewrites a tree in place.
//!
//! ```
//! use bigquerysql::resolved::visit::Visitable as _;
//! use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, analyze};
//!
//! let catalog = SimpleCatalog::new()
//!     .with_table(SimpleTable::new("t", vec![Column::new("x", Type::Int64)]));
//! let analysis = analyze("SELECT x + 1 AS y FROM t", &catalog)?;
//! let mut read = Vec::new();
//! for node in analysis.statement().descendants() {
//!     node.referenced_columns(&mut read);
//! }
//! assert!(read.iter().any(|column| &*column.name == "x"));
//! # Ok::<(), bigquerysql::Error>(())
//! ```

use super::*;
use crate::visit_nodes::visit_nodes;

visit_nodes! {
    tree { resolved }

    nodes {
        Statement {
            [Query(QueryStmt), Insert(InsertStmt), Delete(DeleteStmt), Update(UpdateStmt),
             Merge(MergeStmt), Truncate(TruncateStmt), CreateTable(CreateTableStmt),
             CreateTableAsSelect(CreateTableAsSelectStmt),
             CreateExternalTable(CreateExternalTableStmt), CreateModel(CreateModelStmt),
             CreateView(CreateViewStmt),
             CreateMaterializedView(CreateMaterializedViewStmt),
             CreateSnapshotTable(CreateSnapshotTableStmt),
             CreateSchema(CreateSchemaStmt), CreateFunction(CreateFunctionStmt),
             CreateTableFunction(CreateTableFunctionStmt),
             CreateProcedure(CreateProcedureStmt),
             CreatePropertyGraph(CreatePropertyGraphStmt),
             CreateRowAccessPolicy(CreateRowAccessPolicyStmt), Drop(DropStmt),
             DropFunction(DropFunctionStmt),
             DropTableFunction(DropTableFunctionStmt),
             DropMaterializedView(DropMaterializedViewStmt),
             DropSnapshotTable(DropSnapshotTableStmt),
             DropRowAccessPolicy(DropRowAccessPolicyStmt),
             Grant(GrantStmt), Revoke(RevokeStmt),
             AlterObject(AlterObjectStmt),
             AlterTableSetOptions(AlterTableSetOptionsStmt),
             CreateEntity(CreateEntityStmt), AlterEntity(AlterEntityStmt),
             CreateIndex(CreateIndexStmt), AlterIndex(AlterIndexStmt), DropIndex(DropIndexStmt),
             ExportData(ExportDataStmt), ExportModel(ExportModelStmt), LoadData(LoadDataStmt),
             CreateConnection(CreateConnectionStmt),
             CreateExternalSchema(CreateExternalSchemaStmt), Undrop(UndropStmt),
             Assert(AssertStmt),
             Call(CallStmt), Begin(BeginStmt), Commit(CommitStmt),
             Rollback(RollbackStmt)]
        },
        QueryStmt {
            hint_list: [ResolvedOption], output_columns: [OutputColumn], is_value_table: _, query: Scan },
        InsertStmt {
            hint_list: [ResolvedOption],
            table_scan: TableScan, insert_mode: _, assert_rows_modified: (AssertRowsModified),
            insert_column_list: _, source: {InsertSource}, column_access_list: _,
        },
        DeleteStmt {
            hint_list: [ResolvedOption],
            table_scan: TableScan, assert_rows_modified: (AssertRowsModified),
            column_access_list: _, where_expr: Expr,
        },
        UpdateStmt {
            hint_list: [ResolvedOption],
            table_scan: TableScan, column_access_list: _,
            assert_rows_modified: (AssertRowsModified), where_expr: Expr,
            update_item_list: [UpdateItem], from_scan: (Scan),
        },
        MergeStmt {
            hint_list: [ResolvedOption],
            table_scan: TableScan, column_access_list: _, from_scan: Scan, merge_expr: Expr,
            when_clause_list: [MergeWhen],
        },
        TruncateStmt {
            hint_list: [ResolvedOption],
            table_scan: TableScan,
        },
        MergeWhen {
            match_type: _, match_expr: (Expr), action_type: _, insert_column_list: _,
            insert_row: (InsertRow), update_item_list: [UpdateItem],
        },
        AssertRowsModified { rows: Expr },
        InsertRow { value_list: [DmlValue] },
        DmlValue {
            [Value(Expr), Default(_)]
        },
        UpdateItem { target: Expr, set_value: DmlValue },
        CreateTableStmt {
            hint_list: [ResolvedOption],
            base: {CreateTableBase}, clone_from: (*Scan), copy_from: (*Scan),
            partition_by_list: [Expr], cluster_by_list: [Expr],
        },
        CreateTableAsSelectStmt {
            hint_list: [ResolvedOption],
            base: {CreateTableBase}, partition_by_list: [Expr], cluster_by_list: [Expr],
            output_column_list: [OutputColumn], query: Scan,
        },
        CreateExternalTableStmt {
            hint_list: [ResolvedOption],
            base: {CreateTableBase}, with_partition_columns: (WithPartitionColumns),
        },
        WithPartitionColumns { column_definition_list: [ColumnDefinition] },
        CreateModelStmt {
            hint_list: [ResolvedOption],
            name_path: _, create_scope: _, create_mode: _, option_list: [ResolvedOption],
            output_column_list: [OutputColumn], query: (Scan),
            aliased_query_list: [CreateModelAliasedQuery],
            input_column_definition_list: [ColumnDefinition],
            output_column_definition_list: [ColumnDefinition], is_remote: _,
            connection: (Connection),
        },
        CreateModelAliasedQuery {
            alias: _, query: Scan, output_column_list: [OutputColumn],
        },
        Connection { connection: _ },
        CreateViewStmt {
            hint_list: [ResolvedOption],
            base: {CreateViewBase},
        },
        CreateMaterializedViewStmt {
            hint_list: [ResolvedOption],
            base: {CreateViewBase}, partition_by_list: [Expr], cluster_by_list: [Expr],
            replica_source: (TableScan),
        },
        CreateSnapshotTableStmt {
            hint_list: [ResolvedOption],
            name_path: _, create_scope: _, create_mode: _, clone_from: Scan,
            option_list: [ResolvedOption],
        },
        CreateSchemaStmt {
            hint_list: [ResolvedOption],
            name_path: _, create_scope: _, create_mode: _, collation_name: _,
            option_list: [ResolvedOption],
        },
        CreateEntityStmt {
            hint_list: [ResolvedOption],
            name_path: _, create_scope: _, create_mode: _, entity_type: _,
            entity_body_json: _, entity_body_text: _, option_list: [ResolvedOption],
        },
        AlterEntityStmt {
            hint_list: [ResolvedOption],
            name_path: _, alter_action_list: [AlterAction], entity_type: _, is_if_exists: _,
        },
        CreateIndexStmt {
            hint_list: [ResolvedOption],
            name_path: _, create_mode: _, table_name_path: _,
            table_scan: TableScan, index_type: _, index_all_columns: _,
            index_item_list: [IndexItem], storing_expression_list: [Expr],
            option_list: [ResolvedOption],
        },
        IndexItem { column_ref: Expr },
        AlterIndexStmt {
            hint_list: [ResolvedOption],
            name_path: _, table_name_path: _, index_type: _, table_scan: (TableScan),
            alter_action_list: [AlterAction], is_if_exists: _,
        },
        DropIndexStmt {
            hint_list: [ResolvedOption],
            is_if_exists: _, name: _, table_name_path: _, index_type: _,
        },
        ExportDataStmt {
            hint_list: [ResolvedOption],
            option_list: [ResolvedOption], output_column_list: [OutputColumn],
            is_value_table: _, query: Scan,
        },
        ExportModelStmt {
            hint_list: [ResolvedOption],
            model_name_path: _, option_list: [ResolvedOption],
        },
        LoadDataStmt {
            hint_list: [ResolvedOption],
            insertion_mode: _, base: {CreateTableBase},
            partition_by_list: [Expr], cluster_by_list: [Expr],
            from_files_option_list: [ResolvedOption],
        },
        CreateConnectionStmt {
            hint_list: [ResolvedOption],
            name_path: _, create_mode: _, option_list: [ResolvedOption],
        },
        CreateExternalSchemaStmt {
            hint_list: [ResolvedOption],
            name_path: _, create_scope: _, create_mode: _, connection: (Connection),
            option_list: [ResolvedOption],
        },
        UndropStmt {
            hint_list: [ResolvedOption],
            schema_object_kind: _, name_path: _, is_if_not_exists: _,
            for_system_time_expr: (Expr), option_list: [ResolvedOption],
        },
        CreateFunctionStmt {
            hint_list: [ResolvedOption],
            name_path: _, create_scope: _, create_mode: _, has_explicit_return_type: _,
            return_type: _, signature: _, is_aggregate: _,
            language: _, code: _,
            aggregate_expression_list: [ComputedColumn],
            function_expression: (Expr), option_list: [ResolvedOption], sql_security: _,
            determinism_level: _,
        },
        CreateTableFunctionStmt {
            hint_list: [ResolvedOption],
            name_path: _, create_scope: _, create_mode: _, argument_name_list: _, signature: _,
            has_explicit_return_schema: _, option_list: [ResolvedOption], language: _, code: _,
            query: (Scan), output_column_list: [OutputColumn], is_value_table: _,
            sql_security: _,
        },
        CreateProcedureStmt {
            hint_list: [ResolvedOption],
            name_path: _, create_scope: _, create_mode: _, argument_name_list: _, signature: _,
            option_list: [ResolvedOption], procedure_body: _, language: _, code: _,
            external_security: _,
        },
        CreatePropertyGraphStmt {
            hint_list: [ResolvedOption],
            name_path: _, create_scope: _, create_mode: _,
            node_table_list: [GraphElementTable], edge_table_list: [GraphElementTable],
            label_list: [GraphElementLabel],
            property_declaration_list: [GraphPropertyDeclaration],
        },
        GraphElementTable {
            alias: _, input_scan: TableScan, key_list: [Expr],
            source_node_reference: (GraphNodeTableReference),
            dest_node_reference: (GraphNodeTableReference),
            label_name_list: _, property_definition_list: [GraphPropertyDefinition],
        },
        GraphNodeTableReference {
            node_table_identifier: _, edge_table_column_list: [Expr],
            node_table_column_list: [Expr],
        },
        GraphElementLabel { name: _, property_declaration_name_list: _ },
        GraphPropertyDeclaration { name: _, ty: _ },
        GraphPropertyDefinition {
            is_measure: _, expr: Expr, sql: _, property_declaration_name: _, option_list: [ResolvedOption],
        },
        CreateRowAccessPolicyStmt {
            hint_list: [ResolvedOption],
            create_mode: _, name: _, target_name_path: _, grantee_expr_list: [Expr],
            table_scan: TableScan, predicate: Expr, predicate_str: _,
        },
        DropStmt {
            hint_list: [ResolvedOption], object_type: _, is_if_exists: _, name_path: _, drop_mode: _ },
        DropFunctionStmt {
            hint_list: [ResolvedOption], is_if_exists: _, name_path: _, argument_types: _ },
        DropTableFunctionStmt {
            hint_list: [ResolvedOption], is_if_exists: _, name_path: _ },
        DropMaterializedViewStmt {
            hint_list: [ResolvedOption], is_if_exists: _, name_path: _ },
        DropSnapshotTableStmt {
            hint_list: [ResolvedOption], is_if_exists: _, name_path: _ },
        DropRowAccessPolicyStmt {
            hint_list: [ResolvedOption],
            is_drop_all: _, is_if_exists: _, name: _, target_name_path: _,
        },
        GrantStmt {
            hint_list: [ResolvedOption],
            privilege_list: [Privilege], object_type_list: _, name_path: _,
            grantee_expr_list: [Expr],
        },
        RevokeStmt {
            hint_list: [ResolvedOption],
            privilege_list: [Privilege], object_type_list: _, name_path: _,
            grantee_expr_list: [Expr],
        },
        Privilege { action_type: _, unit_list: [ObjectUnit] },
        ObjectUnit { name_path: _ },
        AlterObjectStmt {
            hint_list: [ResolvedOption],
            object: _, name_path: _, alter_action_list: [AlterAction], is_if_exists: _,
        },
        AlterTableSetOptionsStmt {
            hint_list: [ResolvedOption],
            name_path: _, option_list: [ResolvedOption], is_if_exists: _,
        },
        AssertStmt {
            hint_list: [ResolvedOption], expression: Expr, description: _ },
        CallStmt {
            hint_list: [ResolvedOption], system_procedure: _, procedure_name_path: _, signature: _,
            argument_list: [CallArgument],
        },
        CallArgument { expr: Expr, mode: _, variable: _ },
        BeginStmt {
            hint_list: [ResolvedOption], read_write_mode: _, isolation_level_list: _ },
        CommitStmt { hint_list: [ResolvedOption] },
        RollbackStmt { hint_list: [ResolvedOption] },
        AlterAction {
            [AddConstraint({AddConstraintAction}), AddColumn({AddColumnAction}),
             AlterColumnSetDataType({AlterColumnSetDataTypeAction}),
             AlterColumnSetDefault({AlterColumnSetDefaultAction})]
            SetOptions { option_list: [ResolvedOption] },
            DropConstraint { is_if_exists: _, name: _ },
            DropPrimaryKey { is_if_exists: _ },
            DropColumn { is_if_exists: _, name: _ },
            RenameColumn { is_if_exists: _, name: _, new_name: _ },
            RenameTo { new_path: _ },
            SetCollate { collation_name: _ },
            AlterColumnOptions { is_if_exists: _, column: _, option_list: [ResolvedOption] },
            AlterColumnDropNotNull { is_if_exists: _, column: _ },
            AlterColumnDropDefault { is_if_exists: _, column: _ },
            AlterColumnDropGenerated { is_if_exists: _, column: _ },
            Rebuild {},
        },
        ColumnDefinition {
            name: _, ty: _, annotations: (ColumnAnnotations), column: _,
            default_value: (ColumnDefaultValue),
        },
        ColumnDefaultValue { expression: Expr, sql: _ },
        ColumnAnnotations {
            collation_name: _, not_null: _, option_list: [ResolvedOption],
            child_list: [ColumnAnnotations], type_parameters: _,
        },
        PrimaryKey {
            column_offset_list: _, option_list: [ResolvedOption], unenforced: _,
            constraint_name: _, column_name_list: _,
        },
        ForeignKey {
            constraint_name: _, referencing_column_offset_list: _, referenced_table: _,
            referenced_written_path: _, referenced_column_offset_list: _, match_mode: _,
            update_action: _, delete_action: _, enforced: _, option_list: [ResolvedOption],
            referencing_column_list: _,
        },
        ResolvedOption { qualifier: _, name: _, value: Expr, assignment_op: _ },
        OutputColumn { name: _, column: _ },
        Scan {
            [Table({TableScan}), RelationArgument({RelationArgumentScan}), Tvf({TvfScan}),
             Array({ArrayScan}), Sample({SampleScan}),
             Filter({FilterScan}), Project({ProjectScan}), Aggregate({AggregateScan}),
             DifferentialPrivacyAggregate({DifferentialPrivacyAggregateScan}),
             AggregationThresholdAggregate({AggregationThresholdAggregateScan}),
             Pivot({PivotScan}), Unpivot({UnpivotScan}), Analytic({AnalyticScan}),
             MatchRecognize({MatchRecognizeScan}), OrderBy({OrderByScan}),
             LimitOffset({LimitOffsetScan}), Join({JoinScan}), SetOperation({SetOperationScan}),
             Recursive({RecursiveScan}), RecursiveRef({RecursiveRefScan}), With({WithScan}),
             WithRef({WithRefScan}), GraphRef({GraphRefScan}), GraphPattern({GraphPatternScan}),
             GraphNode({GraphNodeScan}), GraphEdge({GraphEdgeScan}), GraphPath({GraphPathScan}),
             GraphLinear({GraphLinearScan}), GraphTable({GraphTableScan}),
             GraphCall({GraphCallScan})]
            SingleRow {},
        },
        TableScan {
            hint_list: [ResolvedOption], table: _, written_path: _, for_system_time_expr: (*Expr), alias: _, column_list: _, column_index_list: _, node_source: _ },
        TvfArgument {
            [Expr(Expr), Relation({RelationArgument}), Model(_), Connection(_),
             Descriptor({DescriptorArgument})]
            Omitted {}
        },
        WithEntry { name: _, subquery: Scan },
        SetOperationItem { scan: Scan, output_column_list: _ },
        ComputedColumn { column: _, expr: Expr },
        GroupingCall { group_by_column: _, output_column: _ },
        GroupingSet {
            [Set([Expr]), Rollup([GroupingSetMultiColumn]), Cube([GroupingSetMultiColumn])]
        },
        GroupingSetMultiColumn { column_list: [Expr] },
        PivotColumn { column: _, pivot_expr_index: _, pivot_value_index: _ },
        UnpivotArg { column_list: [Expr] },
        OrderByItem { column_ref: _, collation: _, is_descending: _, null_order: _ },
        AnalyticFunctionGroup {
            partition_by: ({WindowPartitioning}), order_by: ({WindowOrdering}),
            analytic_function_list: [ComputedColumn],
        },
        MatchRecognizeVariableDefinition { name: _, predicate: Expr },
        MeasureGroup { pattern_variable_ref: _, aggregate_list: [ComputedColumn] },
        MatchRecognizePatternExpr {
            [Anchor(_), VariableRef(_)]
            Empty {},
            Operation { op_type: _, operand_list: [MatchRecognizePatternExpr] },
            Quantification {
                operand: MatchRecognizePatternExpr, lower_bound: Expr, upper_bound: (*Expr),
                is_reluctant: _,
            },
        },
        Expr {
            [AggregateFunctionCall({AggregateCall}), ArrayAggregate({ArrayAggregate}), AnalyticFunctionCall({AnalyticCall}),
             SubqueryExpr({SubqueryExpr}), WithExpr({WithExpr}),
             GraphGetElementProperty({GraphGetElementProperty})]
            Literal { value: _, ty: _, has_explicit_type: _, float_literal_id: _ },
            ColumnRef { column: _, is_correlated: _ },
            CatalogColumnRef { name: _, ty: _ },
            ArgumentRef { name: _, ty: _, argument_kind: _, parse_location: _ },
            FunctionCall {
                hint_list: [ResolvedOption], function: _, written_alias: _, args: [Expr],
                collation_list: _, ty: _, error_mode: _,
                signature: _,
            },
            Parameter { binding: _, ty: _, declaration: _ },
            Constant { constant: _, ty: _ },
            SystemVariable { name_path: _, ty: _ },
            Cast { expr: Expr, ty: _, collation: _, return_null_on_error: _, format: (*{CastFormat}) },
            MakeStruct { fields: [Expr], ty: _ },
            MakeProto { fields: [{MakeProtoField}], ty: _ },
            GetStructField { expr: Expr, field_idx: _, ty: _, field_expr_is_positional: _ },
            GetProtoField { expr: Expr, field: _, get_has_bit: _, ty: _ },
            GetJsonField { expr: Expr, field_name: _, ty: _ },
        },
    }

    flattened {
        CastFormat { format: Expr, time_zone: (Expr) },
        RelationArgumentScan {
            hint_list: [ResolvedOption], name: _, is_value_table: _, column_list: _ },
        AggregateBase {
            group_by_list: [ComputedColumn],
            aggregate_list: [ComputedColumn], grouping_set_list: [GroupingSet],
            grouping_call_list: [GroupingCall], column_list: _,
        },
        CreateTableBase {
            name_path: _, create_scope: _, create_mode: _, collation_name: _,
            option_list: [ResolvedOption], column_definition_list: [ColumnDefinition],
            pseudo_column_list: _, primary_key: (PrimaryKey), foreign_key_list: [ForeignKey],
            is_value_table: _, connection: (Connection), like_table: _,
        },
        CreateViewBase {
            name_path: _, create_scope: _, create_mode: _, option_list: [ResolvedOption],
            output_column_list: [OutputColumn], has_explicit_columns: _, query: (Scan), sql: _,
            sql_security: _, is_value_table: _, recursive: _,
            column_definition_list: [ColumnDefinition],
        },
        AddConstraintAction { is_if_not_exists: _, constraint: {Constraint}, table: _ },
        AddColumnAction { is_if_not_exists: _, column_definition: ColumnDefinition },
        AlterColumnSetDataTypeAction {
            is_if_exists: _, column: _, existing_type: _, existing_collation_names: _, existing_type_parameters: _,
            updated_type: _, updated_collation: _, updated_type_parameters: _, updated_type_parameter_tree: _,
            updated_annotations: (ColumnAnnotations),
        },
        AlterColumnSetDefaultAction {
            is_if_exists: _, column: _, default_value: ColumnDefaultValue,
        },
        Constraint {
            [PrimaryKey(PrimaryKey), ForeignKey(ForeignKey)]
        },
        InsertSource {
            [Rows([InsertRow])]
            Query { query: Scan, output_column_list: _ },
        },
        TvfScan {
            hint_list: [ResolvedOption],
            tvf: _, signature: _, function_call_signature: _, argument_list: [TvfArgument],
            column_index_list: _, alias: _, node_source: _, history_bounds: _, column_list: _,
        },
        RelationArgument { scan: Scan, argument_column_list: _ },
        DescriptorArgument { descriptor_column_list: _, descriptor_column_name_list: _ },
        ArrayScan {
            hint_list: [ResolvedOption],
            input: (*Scan), array_expr_list: [Expr], element_column_list: _,
            array_offset_column: _, join_expr: (Expr), is_outer: _, column_list: _,
        },
        SampleScan {
            input_scan: Scan, method: _, size: Expr, unit: _, repeatable_argument: (Expr),
            weight_column: _, partition_by_list: [Expr], column_list: _,
        },
        FilterScan { input: Scan, predicate: Expr, column_list: _ },
        ProjectScan {
            hint_list: [ResolvedOption], input: Scan, exprs: [ComputedColumn], column_list: _,
            is_ordered: _, node_source: _ },
        AggregateScan {
            hint_list: [ResolvedOption], input: Scan, base: {AggregateBase} },
        DifferentialPrivacyAggregateScan {
            hint_list: [ResolvedOption],
            input: Scan, base: {AggregateBase}, option_list: [ResolvedOption],
        },
        AggregationThresholdAggregateScan {
            hint_list: [ResolvedOption],
            input: Scan, base: {AggregateBase}, option_list: [ResolvedOption],
        },
        PivotScan {
            input: Scan, group_by_list: [ComputedColumn], pivot_expr_list: [{PivotExpr}],
            for_expr: {PivotForExpr}, pivot_value_list: [{PivotValueExpr}],
            pivot_column_list: [PivotColumn], column_list: _,
        },
        PivotExpr { expr: Expr, parse_location: _ },
        PivotForExpr { expr: Expr, parse_location: _ },
        PivotValueExpr { expr: Expr, preserve_in_literal_remover: _ },
        UnpivotScan {
            input: Scan, value_column_list: _, label_column: _, label_list: [Expr],
            unpivot_arg_list: [UnpivotArg],
            projected_input_column_list: [ComputedColumn], include_nulls: _, column_list: _,
        },
        AnalyticScan {
            input: Scan, function_group_list: [AnalyticFunctionGroup], column_list: _,
        },
        MatchRecognizeScan {
            input: Scan, option_list: [ResolvedOption],
            analytic_function_group_list: [AnalyticFunctionGroup],
            pattern_variable_definition_list: [MatchRecognizeVariableDefinition],
            pattern: MatchRecognizePatternExpr, after_match_skip_mode: _,
            measure_group_list: [MeasureGroup], match_number_column: _,
            match_row_number_column: _, classifier_column: _, column_list: _,
        },
        OrderByScan {
            hint_list: [ResolvedOption], input: Scan, items: [OrderByItem], column_list: _, is_ordered: _ },
        LimitOffsetScan {
            input: Scan, limit: Expr, offset: (Expr), column_list: _, is_ordered: _,
        },
        JoinScan {
            hint_list: [ResolvedOption],
            left: Scan, right: Scan, join_type: _, join_expr: (Expr), has_using: _,
            column_list: _,
        },
        SetOperationScan {
            hint_list: [ResolvedOption],
            op_type: _, column_match_mode: _, column_propagation_mode: _,
            input_item_list: [SetOperationItem], column_list: _,
        },
        RecursiveScan {
            hint_list: [ResolvedOption], op_type: _, non_recursive_term: SetOperationItem, recursive_term: SetOperationItem,
            column_list: _,
        },
        RecursiveRefScan {
            hint_list: [ResolvedOption], column_list: _, node_source: _ },
        WithScan {
            entries: [WithEntry], query: Scan, column_list: _, is_ordered: _, recursive: _,
        },
        WithRefScan {
            hint_list: [ResolvedOption], with_query_name: _, column_list: _, node_source: _ },
        GraphRefScan { column_list: _ },
        GraphPatternScan {
            hint_list: [ResolvedOption], input_scan_list: [Scan], filter_expr: (Expr), input_scan: (*Scan), optional: _,
            column_list: _,
        },
        GraphNodeScan {
            filter_expr: (Expr), hint_list: [ResolvedOption], label_expr: {GraphLabelExpr},
            target_element_table_list: _, column_list: _,
        },
        GraphEdgeScan {
            filter_expr: (Expr), hint_list: [ResolvedOption], label_expr: {GraphLabelExpr},
            target_element_table_list: _, orientation: _, lhs_hint_list: [ResolvedOption],
            rhs_hint_list: [ResolvedOption], cost_expr: (Expr), column_list: _,
        },
        GraphPathScan {
            input_scan_list: [Scan], filter_expr: (Expr), path: _, head: _, tail: _,
            path_hint_list: [ResolvedOption], quantifier: ({GraphPathPatternQuantifier}),
            group_variable_list: _, path_mode: _, search_prefix: ({GraphPathSearchPrefix}),
            path_cost: _, column_list: _,
        },
        GraphPathPatternQuantifier { lower_bound: Expr, upper_bound: (Expr) },
        GraphPathSearchPrefix { prefix_type: _, path_count: (Expr) },
        GraphLinearScan { scan_list: [Scan], column_list: _ },
        GraphTableScan {
            property_graph: _, input_scan: Scan, shape_expr_list: [ComputedColumn],
            column_list: _,
        },
        GraphCallScan {
            optional: _, subquery: Scan, input_scan: Scan, parameter_list: _, column_list: _,
        },
        WindowPartitioning {
            hint_list: [ResolvedOption], partition_by_list: _,
        },
        WindowOrdering {
            hint_list: [ResolvedOption], order_by_item_list: [OrderByItem],
        },
        AggregateCall {
            hint_list: [ResolvedOption], function: _, written_alias: _, args: [Expr],
            collation_list: _, distinct: _,
            null_handling: _, where_expr: (*Expr),
            having_modifier: (*{AggregateHavingModifier}), order_by_item_list: [OrderByItem],
            limit: (*Expr), multi_level: (*{AggregateGrouping}), ty: _, error_mode: _, signature: _,
        },
        AggregateGrouping {
            group_by_list: [ComputedColumn], hint_list: [ResolvedOption],
            aggregate_list: [ComputedColumn], having_expr: (*Expr),
        },
        AnalyticCall {
            hint_list: [ResolvedOption], function: _, written_alias: _, args: [Expr],
            collation_list: _, distinct: _,
            null_handling: _, where_expr: (*Expr),
            window_frame: (*{WindowFrame}), ty: _, error_mode: _, signature: _,
        },
        AggregateHavingModifier { kind: _, expr: Expr },
        WindowFrame { unit: _, start: {WindowFrameExpr}, end: {WindowFrameExpr} },
        WindowFrameExpr {
            [OffsetPreceding(Expr), OffsetFollowing(Expr)]
            UnboundedPreceding {}, CurrentRow {}, UnboundedFollowing {},
        },
        MakeProtoField { field: _, expr: Expr },
        SubqueryExpr {
            hint_list: [ResolvedOption],
            subquery_type: _, parameter_list: _, in_expr: (*Expr), in_collation: _,
            subquery: Scan, ty: _,
        },
        WithExpr { assignment_list: [ComputedColumn], expr: Expr, ty: _ },
        ArrayAggregate { array: Expr, element_column: _, pre_aggregate_computed_column_list: [ComputedColumn], aggregate: Expr },
        GraphGetElementProperty { expr: Expr, property: _, ty: _ },
    }
}

macro_rules! graph_label_expr_children {
    ($children:ident, $node:ident, $reference:ty, $iter:ident) => {
        impl<'a> $children<'a> for $reference {
            fn push_children(self, out: &mut Vec<$node<'a>>) {
                let mut labels = vec![self];
                while let Some(label) = labels.pop() {
                    match label {
                        GraphLabelExpr::Wildcard { parse_location: _ } => {}
                        GraphLabelExpr::Label(GraphLabel {
                            label: _,
                            label_name,
                            parse_location: _,
                        }) => out.extend(label_name.$iter().map($node::Expr)),
                        GraphLabelExpr::Nary {
                            op: _,
                            operand_list,
                            parse_location: _,
                        } => labels.extend(operand_list.$iter().rev()),
                    }
                }
            }
        }
    };
}

graph_label_expr_children!(Children, Node, &'a GraphLabelExpr, iter);
graph_label_expr_children!(ChildrenMut, NodeMut, &'a mut GraphLabelExpr, iter_mut);

impl<'a> Node<'a> {
    /// Walks this node and its descendants in depth-first preorder.
    pub fn descendants(self) -> Descendants<'a> {
        Descendants {
            stack: vec![self],
            pending: None,
        }
    }

    /// The scan, if this node is one.
    pub fn as_scan(self) -> Option<&'a Scan> {
        match self {
            Node::Scan(scan) => Some(scan),
            _ => None,
        }
    }

    /// The table read or targeted, if this node is a [`TableScan`] either as a
    /// [`Scan::Table`] or as a statement's target.
    pub fn base_table(self) -> Option<&'a TableScan> {
        match self {
            Node::Scan(Scan::Table(t)) => Some(t),
            Node::TableScan(t) => Some(t),
            _ => None,
        }
    }

    /// The expression, if this node is one.
    pub fn as_expr(self) -> Option<&'a Expr> {
        match self {
            Node::Expr(expr) => Some(expr),
            _ => None,
        }
    }

    /// Appends the columns this node itself reads, not those its child nodes read.
    ///
    /// Call it on each of a tree's [`descendants`](Self::descendants) to
    /// collect every column the tree reads.
    pub fn referenced_columns(self, out: &mut Vec<&'a ResolvedColumn>) {
        match self {
            Node::InsertStmt(insert) => {
                out.extend(insert.insert_column_list.iter());
                out.extend(insert.source.output_column_list());
            }
            Node::MergeWhen(when) => out.extend(when.insert_column_list.iter()),
            Node::TvfArgument(argument) => match argument {
                TvfArgument::Relation(relation) => {
                    out.extend(relation.argument_column_list.iter());
                }
                TvfArgument::Descriptor(descriptor) => {
                    out.extend(descriptor.descriptor_column_list.iter());
                }
                TvfArgument::Omitted
                | TvfArgument::Expr(_)
                | TvfArgument::Model(_)
                | TvfArgument::Connection(_) => {}
            },
            Node::OutputColumn(output) => out.push(&output.column),
            Node::OrderByItem(item) => out.push(&item.column_ref.column),
            Node::GroupingCall(call) => out.push(&call.group_by_column),
            Node::AnalyticFunctionGroup(group) => {
                if let Some(partitioning) = &group.partition_by {
                    out.extend(partitioning.partition_by_list.iter().map(|key| &key.column));
                }
            }
            Node::Expr(expr) => match expr {
                Expr::ColumnRef {
                    column,
                    is_correlated: _,
                } => out.push(column),
                Expr::SubqueryExpr(subquery) => {
                    out.extend(subquery.parameter_list.iter().map(|p| &p.column));
                }
                Expr::AggregateFunctionCall(call) => {
                    let AggregateCall {
                        hint_list: _,
                        function: _,
                        written_alias: _,
                        args: _,
                        collation_list: _,
                        distinct: _,
                        null_handling: _,
                        where_expr: _,
                        having_modifier: _,
                        multi_level: _,
                        order_by_item_list: _,
                        limit: _,
                        ty: _,
                        error_mode: _,
                        signature: _,
                    } = &**call;
                }
                Expr::AnalyticFunctionCall(call) => {
                    let AnalyticCall {
                        hint_list: _,
                        function: _,
                        written_alias: _,
                        args: _,
                        collation_list: _,
                        distinct: _,
                        null_handling: _,
                        where_expr: _,
                        window_frame: _,
                        ty: _,
                        error_mode: _,
                        signature: _,
                    } = &**call;
                }
                Expr::Literal {
                    value: _,
                    ty: _,
                    has_explicit_type: _,
                    float_literal_id: _,
                }
                | Expr::CatalogColumnRef { name: _, ty: _ }
                | Expr::ArgumentRef {
                    name: _,
                    ty: _,
                    argument_kind: _,
                    parse_location: _,
                }
                | Expr::FunctionCall {
                    hint_list: _,
                    function: _,
                    written_alias: _,
                    args: _,
                    ty: _,
                    error_mode: _,
                    signature: _,
                    collation_list: _,
                }
                | Expr::Parameter {
                    binding: _,
                    ty: _,
                    declaration: _,
                }
                | Expr::Cast {
                    collation: _,
                    expr: _,
                    ty: _,
                    return_null_on_error: _,
                    format: _,
                }
                | Expr::Constant { constant: _, ty: _ }
                | Expr::SystemVariable {
                    name_path: _,
                    ty: _,
                }
                | Expr::MakeStruct { fields: _, ty: _ }
                | Expr::MakeProto { fields: _, ty: _ }
                | Expr::GetStructField {
                    expr: _,
                    field_idx: _,
                    ty: _,
                    field_expr_is_positional: _,
                }
                | Expr::GetProtoField {
                    expr: _,
                    field: _,
                    get_has_bit: _,
                    ty: _,
                }
                | Expr::GetJsonField {
                    expr: _,
                    field_name: _,
                    ty: _,
                }
                | Expr::ArrayAggregate(_)
                | Expr::WithExpr(_)
                | Expr::GraphGetElementProperty(_) => {}
            },
            Node::Scan(scan) => match scan {
                Scan::GraphCall(call) => {
                    out.extend(call.parameter_list.iter().map(|p| &p.column));
                }
                Scan::SingleRow
                | Scan::Table(_)
                | Scan::RelationArgument(_)
                | Scan::Tvf(_)
                | Scan::Array(_)
                | Scan::Sample(_)
                | Scan::Filter(_)
                | Scan::Project(_)
                | Scan::Aggregate(_)
                | Scan::DifferentialPrivacyAggregate(_)
                | Scan::AggregationThresholdAggregate(_)
                | Scan::Pivot(_)
                | Scan::Unpivot(_)
                | Scan::Analytic(_)
                | Scan::MatchRecognize(_)
                | Scan::OrderBy(_)
                | Scan::LimitOffset(_)
                | Scan::Join(_)
                | Scan::SetOperation(_)
                | Scan::Recursive(_)
                | Scan::RecursiveRef(_)
                | Scan::With(_)
                | Scan::WithRef(_)
                | Scan::GraphRef(_)
                | Scan::GraphPattern(_)
                | Scan::GraphNode(_)
                | Scan::GraphEdge(_)
                | Scan::GraphPath(_)
                | Scan::GraphLinear(_)
                | Scan::GraphTable(_) => {}
            },
            Node::Statement(_)
            | Node::QueryStmt(_)
            | Node::DeleteStmt(_)
            | Node::UpdateStmt(_)
            | Node::MergeStmt(_)
            | Node::TruncateStmt(_)
            | Node::AssertRowsModified(_)
            | Node::InsertRow(_)
            | Node::DmlValue(_)
            | Node::UpdateItem(_)
            | Node::CreateTableStmt(_)
            | Node::CreateTableAsSelectStmt(_)
            | Node::CreateExternalTableStmt(_)
            | Node::CreateModelStmt(_)
            | Node::CreateViewStmt(_)
            | Node::CreateMaterializedViewStmt(_)
            | Node::CreateSnapshotTableStmt(_)
            | Node::CreateSchemaStmt(_)
            | Node::CreateEntityStmt(_)
            | Node::AlterEntityStmt(_)
            | Node::CreateIndexStmt(_)
            | Node::IndexItem(_)
            | Node::AlterIndexStmt(_)
            | Node::DropIndexStmt(_)
            | Node::ExportDataStmt(_)
            | Node::ExportModelStmt(_)
            | Node::LoadDataStmt(_)
            | Node::CreateConnectionStmt(_)
            | Node::CreateExternalSchemaStmt(_)
            | Node::UndropStmt(_)
            | Node::CreateRowAccessPolicyStmt(_)
            | Node::DropStmt(_)
            | Node::DropFunctionStmt(_)
            | Node::DropTableFunctionStmt(_)
            | Node::DropMaterializedViewStmt(_)
            | Node::DropSnapshotTableStmt(_)
            | Node::DropRowAccessPolicyStmt(_)
            | Node::GrantStmt(_)
            | Node::RevokeStmt(_)
            | Node::Privilege(_)
            | Node::ObjectUnit(_)
            | Node::AlterObjectStmt(_)
            | Node::AlterTableSetOptionsStmt(_)
            | Node::AssertStmt(_)
            | Node::CallStmt(_)
            | Node::CallArgument(_)
            | Node::BeginStmt(_)
            | Node::CommitStmt(_)
            | Node::RollbackStmt(_)
            | Node::AlterAction(_)
            | Node::ColumnDefinition(_)
            | Node::ColumnDefaultValue(_)
            | Node::ColumnAnnotations(_)
            | Node::PrimaryKey(_)
            | Node::ForeignKey(_)
            | Node::ResolvedOption(_)
            | Node::TableScan(_)
            | Node::WithEntry(_)
            | Node::SetOperationItem(_)
            | Node::ComputedColumn(_)
            | Node::PivotColumn(_)
            | Node::UnpivotArg(_)
            | Node::MatchRecognizeVariableDefinition(_)
            | Node::MeasureGroup(_)
            | Node::CreateModelAliasedQuery(_)
            | Node::WithPartitionColumns(_)
            | Node::Connection(_)
            | Node::GroupingSet(_)
            | Node::GroupingSetMultiColumn(_)
            | Node::MatchRecognizePatternExpr(_)
            | Node::CreateTableFunctionStmt(_)
            | Node::CreateFunctionStmt(_)
            | Node::CreateProcedureStmt(_)
            | Node::CreatePropertyGraphStmt(_)
            | Node::GraphElementTable(_)
            | Node::GraphNodeTableReference(_)
            | Node::GraphElementLabel(_)
            | Node::GraphPropertyDeclaration(_)
            | Node::GraphPropertyDefinition(_) => {}
        }
    }
}

/// A depth-first preorder traversal that includes the starting node.
#[derive(Debug)]
pub struct Descendants<'a> {
    stack: Vec<Node<'a>>,
    pending: Option<Node<'a>>,
}

impl Descendants<'_> {
    /// Skips the children of the most recently yielded node.
    pub fn skip_children(&mut self) {
        self.pending = None;
    }
}

impl<'a> Iterator for Descendants<'a> {
    type Item = Node<'a>;

    fn next(&mut self) -> Option<Node<'a>> {
        if let Some(node) = self.pending.take() {
            let from = self.stack.len();
            node.children(&mut self.stack);
            self.stack[from..].reverse();
        }
        let node = self.stack.pop()?;
        self.pending = Some(node);
        Some(node)
    }
}

impl NodeMut<'_> {
    /// Visits this node before its children, traversing children after the callback mutates it.
    pub(crate) fn for_each_mut(self, mut f: impl FnMut(&mut NodeMut<'_>)) {
        let mut stack = vec![self];
        while let Some(mut node) = stack.pop() {
            f(&mut node);
            let from = stack.len();
            node.children(&mut stack);
            stack[from..].reverse();
        }
    }
}

/// Provides shared immutable traversal of resolved nodes.
pub trait Visitable {
    /// Borrows this value as a generic resolved node.
    fn as_node(&self) -> Node<'_>;

    /// Walks this node and its descendants in depth-first preorder.
    fn descendants(&self) -> Descendants<'_> {
        self.as_node().descendants()
    }
}

/// Provides mutable traversal; callers must preserve resolved-tree invariants.
pub trait VisitableMut {
    /// Mutably borrows this value as a generic resolved node.
    fn as_node_mut(&mut self) -> NodeMut<'_>;

    /// Visits nodes in depth-first preorder, traversing each node after the callback.
    fn for_each_node_mut(&mut self, f: impl FnMut(&mut NodeMut<'_>))
    where
        Self: Sized,
    {
        self.as_node_mut().for_each_mut(f);
    }
}

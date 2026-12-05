use super::visit::{Node, NodeMut};
use super::*;

impl Expr {
    /// Rewrites column identities throughout an expression, including the
    /// definitions and references in its nested queries. The mapping must be
    /// consistent and injective; opaque catalog function bodies are unchanged.
    pub fn map_column_ids(&mut self, mut map: impl FnMut(usize) -> usize) {
        NodeMut::Expr(self).for_each_mut(|node| {
            map_columns(node, &mut |column| column.id = map(column.id));
        });
    }
}

impl Node<'_> {
    /// Calls `f` with each column this node defines or references: the ones
    /// [`Expr::map_column_ids`] rewrites. Descendants are not visited.
    ///
    /// # Panics
    ///
    /// On a statement-level node, which no query or expression contains.
    pub fn for_each_column(self, mut f: impl FnMut(&ResolvedColumn)) {
        columns_of(&self, &mut f);
    }
}

fn scan_columns_mut(scan: &mut Scan) -> &mut [ResolvedColumn] {
    match scan.column_lists_mut() {
        ColumnLists::Absent => &mut [],
        ColumnLists::Shared(columns) => columns.make_mut(),
        ColumnLists::Plain(columns) | ColumnLists::Indexed(columns, _) => columns,
    }
}

macro_rules! visit_columns {
    ($name:ident, $node:ident, $scan_columns:path, $iter:ident $(, $mut:tt)?) => {
        fn $name(node: &$($mut)? $node<'_>, f: &mut impl FnMut(&$($mut)? ResolvedColumn)) {
            match node {
                $node::Scan(scan) => {
                    $scan_columns(&$($mut)? **scan).$iter().for_each(&mut *f);
                    match &$($mut)? **scan {
                        Scan::Array(array) => {
                            array.element_column_list.$iter().for_each(&mut *f);
                            array.array_offset_column.$iter().for_each(&mut *f);
                        }
                        Scan::Sample(sample) => sample.weight_column.$iter().for_each(&mut *f),
                        Scan::Unpivot(unpivot) => {
                            unpivot.value_column_list.$iter().for_each(&mut *f);
                            f(&$($mut)? unpivot.label_column);
                        }
                        Scan::MatchRecognize(recognize) => {
                            f(&$($mut)? recognize.match_number_column);
                            f(&$($mut)? recognize.match_row_number_column);
                            f(&$($mut)? recognize.classifier_column);
                        }
                        Scan::GraphPath(path) => {
                            path.path.$iter().for_each(&mut *f);
                            f(&$($mut)? path.head);
                            f(&$($mut)? path.tail);
                            for variable in &$($mut)? path.group_variable_list {
                                f(&$($mut)? variable.element);
                                f(&$($mut)? variable.array);
                            }
                        }
                        Scan::GraphCall(call) => {
                            for parameter in &$($mut)? call.parameter_list {
                                f(&$($mut)? parameter.column);
                            }
                        }
                        Scan::SingleRow
                        | Scan::Table(_)
                        | Scan::RelationArgument(_)
                        | Scan::Tvf(_)
                        | Scan::Filter(_)
                        | Scan::Project(_)
                        | Scan::Aggregate(_)
                        | Scan::DifferentialPrivacyAggregate(_)
                        | Scan::AggregationThresholdAggregate(_)
                        | Scan::Pivot(_)
                        | Scan::Analytic(_)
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
                        | Scan::GraphLinear(_)
                        | Scan::GraphTable(_) => {}
                    }
                }
                $node::Expr(expr) => match &$($mut)? **expr {
                    Expr::ColumnRef { column, .. } => f(column),
                    Expr::SubqueryExpr(subquery) => {
                        for parameter in &$($mut)? subquery.parameter_list {
                            f(&$($mut)? parameter.column);
                        }
                    }
                    Expr::ArrayAggregate(array) => f(&$($mut)? array.element_column),
                    Expr::Literal { .. }
                    | Expr::CatalogColumnRef { .. }
                    | Expr::ArgumentRef { .. }
                    | Expr::FunctionCall { .. }
                    | Expr::AggregateFunctionCall(_)
                    | Expr::AnalyticFunctionCall(_)
                    | Expr::Parameter { .. }
                    | Expr::Cast { .. }
                    | Expr::Constant { .. }
                    | Expr::SystemVariable { .. }
                    | Expr::MakeStruct { .. }
                    | Expr::MakeProto { .. }
                    | Expr::GetStructField { .. }
                    | Expr::GetProtoField { .. }
                    | Expr::GetJsonField { .. }
                    | Expr::WithExpr(_)
                    | Expr::GraphGetElementProperty(_) => {}
                },
                $node::ComputedColumn(computed) => f(&$($mut)? computed.column),
                $node::OutputColumn(output) => f(&$($mut)? output.column),
                $node::GroupingCall(call) => {
                    f(&$($mut)? call.group_by_column);
                    f(&$($mut)? call.output_column);
                }
                $node::PivotColumn(pivot) => f(&$($mut)? pivot.column),
                $node::OrderByItem(order) => f(&$($mut)? order.column_ref.column),
                $node::SetOperationItem(item) => item.output_column_list.$iter().for_each(&mut *f),
                $node::AnalyticFunctionGroup(group) => {
                    if let Some(partition) = &$($mut)? group.partition_by {
                        for key in &$($mut)? partition.partition_by_list {
                            f(&$($mut)? key.column);
                        }
                    }
                }
                $node::TvfArgument(argument) => match argument {
                    TvfArgument::Relation(relation) => {
                        relation.argument_column_list.$iter().for_each(&mut *f);
                    }
                    TvfArgument::Descriptor(descriptor) => {
                        descriptor.descriptor_column_list.$iter().for_each(&mut *f);
                    }
                    TvfArgument::Omitted
                    | TvfArgument::Expr(_)
                    | TvfArgument::Model(_)
                    | TvfArgument::Connection(_) => {}
                },
                $node::WithEntry(_)
                | $node::GroupingSet(_)
                | $node::GroupingSetMultiColumn(_)
                | $node::UnpivotArg(_)
                | $node::MatchRecognizeVariableDefinition(_)
                | $node::MeasureGroup(_)
                | $node::MatchRecognizePatternExpr(_)
                | $node::ResolvedOption(_) => {}
                $node::Statement(_)
                | $node::QueryStmt(_)
                | $node::InsertStmt(_)
                | $node::DeleteStmt(_)
                | $node::UpdateStmt(_)
                | $node::MergeStmt(_)
                | $node::TruncateStmt(_)
                | $node::MergeWhen(_)
                | $node::AssertRowsModified(_)
                | $node::InsertRow(_)
                | $node::DmlValue(_)
                | $node::UpdateItem(_)
                | $node::CreateTableStmt(_)
                | $node::CreateTableAsSelectStmt(_)
                | $node::CreateExternalTableStmt(_)
                | $node::CreateModelStmt(_)
                | $node::CreateModelAliasedQuery(_)
                | $node::WithPartitionColumns(_)
                | $node::Connection(_)
                | $node::CreateViewStmt(_)
                | $node::CreateMaterializedViewStmt(_)
                | $node::CreateSnapshotTableStmt(_)
                | $node::CreateSchemaStmt(_)
                | $node::CreateEntityStmt(_)
                | $node::AlterEntityStmt(_)
                | $node::CreateIndexStmt(_)
                | $node::IndexItem(_)
                | $node::AlterIndexStmt(_)
                | $node::DropIndexStmt(_)
                | $node::ExportDataStmt(_)
                | $node::ExportModelStmt(_)
                | $node::LoadDataStmt(_)
                | $node::CreateConnectionStmt(_)
                | $node::CreateExternalSchemaStmt(_)
                | $node::UndropStmt(_)
                | $node::CreateFunctionStmt(_)
                | $node::CreateTableFunctionStmt(_)
                | $node::CreateProcedureStmt(_)
                | $node::CreatePropertyGraphStmt(_)
                | $node::GraphElementTable(_)
                | $node::GraphNodeTableReference(_)
                | $node::GraphElementLabel(_)
                | $node::GraphPropertyDeclaration(_)
                | $node::GraphPropertyDefinition(_)
                | $node::CreateRowAccessPolicyStmt(_)
                | $node::DropStmt(_)
                | $node::DropFunctionStmt(_)
                | $node::DropTableFunctionStmt(_)
                | $node::DropMaterializedViewStmt(_)
                | $node::DropSnapshotTableStmt(_)
                | $node::DropRowAccessPolicyStmt(_)
                | $node::GrantStmt(_)
                | $node::RevokeStmt(_)
                | $node::Privilege(_)
                | $node::ObjectUnit(_)
                | $node::AlterObjectStmt(_)
                | $node::AlterTableSetOptionsStmt(_)
                | $node::AssertStmt(_)
                | $node::CallStmt(_)
                | $node::CallArgument(_)
                | $node::BeginStmt(_)
                | $node::CommitStmt(_)
                | $node::RollbackStmt(_)
                | $node::AlterAction(_)
                | $node::ColumnDefinition(_)
                | $node::ColumnDefaultValue(_)
                | $node::ColumnAnnotations(_)
                | $node::PrimaryKey(_)
                | $node::ForeignKey(_)
                | $node::TableScan(_) => {
                    unreachable!("statement node inside a query or expression")
                }
            }
        }
    };
}

visit_columns!(map_columns, NodeMut, scan_columns_mut, iter_mut, mut);
visit_columns!(columns_of, Node, Scan::column_list, iter);

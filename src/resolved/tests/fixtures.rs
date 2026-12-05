use super::*;

pub(super) fn boolean(value: bool) -> Expr {
    Expr::Literal {
        value: Value::Bool(value),
        ty: Type::Bool,
        has_explicit_type: false,
        float_literal_id: crate::resolved::FloatLiteralId::default(),
    }
}

pub(super) fn string_literal(image: &str) -> Expr {
    Expr::Literal {
        value: Value::String(image.to_string()),
        ty: Type::String,
        has_explicit_type: false,
        float_literal_id: crate::resolved::FloatLiteralId::default(),
    }
}

pub(super) fn table_scan_over(column_list: Vec<ResolvedColumn>) -> TableScan {
    TableScan {
        hint_list: Vec::new(),
        table: Arc::new(SimpleTable::new("t", vec![Column::new("a", Type::Int64)])),
        written_path: "t".into(),
        for_system_time_expr: None,
        alias: None,
        column_index_list: (0..column_list.len()).collect(),
        column_list,
        node_source: None,
    }
}

pub(super) fn option_named(name: &str, value: Expr) -> ResolvedOption {
    ResolvedOption {
        qualifier: None,
        name: name.to_string(),
        value,
        assignment_op: AssignmentOp::DefaultAssign,
    }
}

pub(super) fn hint_named(name: &str) -> Vec<ResolvedOption> {
    vec![option_named(name, string_literal(name))]
}

pub(super) fn graph_query_fixture() -> Statement {
    let a = ResolvedColumn::new(1, "$graph", "a", Type::Int64);
    let b = ResolvedColumn::new(2, "$graph", "b", Type::Int64);
    let c = ResolvedColumn::new(3, "$graph", "c", Type::Int64);

    let first = Scan::Project(ProjectScan {
        hint_list: Vec::new(),
        is_ordered: false,
        input: ScanSpine::new(Scan::SingleRow),
        exprs: vec![ComputedColumn {
            column: a.clone(),
            expr: int64(1),
        }],
        column_list: vec![a.clone()],
        node_source: None,
    });
    let second = Scan::Project(ProjectScan {
        hint_list: Vec::new(),
        is_ordered: false,
        input: ScanSpine::new(Scan::GraphRef(GraphRefScan {
            column_list: vec![a.clone()],
        })),
        exprs: vec![ComputedColumn {
            column: b.clone(),
            expr: int64(2),
        }],
        column_list: vec![a.clone(), b.clone()],
        node_source: None,
    });
    let linear = Scan::GraphLinear(GraphLinearScan {
        scan_list: vec![first, second],
        column_list: vec![a.clone(), b.clone()],
    });
    Statement::Query(QueryStmt {
        hint_list: Vec::new(),
        is_value_table: false,
        output_columns: vec![OutputColumn {
            name: "c".into(),
            column: c.clone(),
        }],
        query: Scan::GraphTable(GraphTableScan {
            property_graph: Arc::new(SimplePropertyGraph::new(["catalog", "graph"])),
            input_scan: Box::new(linear),
            shape_expr_list: vec![ComputedColumn {
                column: c.clone(),
                expr: Expr::local_column_ref(b),
            }],
            column_list: vec![a, c],
        }),
    })
}

pub(super) fn one_of_everything() -> Statement {
    let column = |id: usize, name: &str| ResolvedColumn::new(id, "t", name, Type::Int64);

    let table = Scan::Table(Box::new(table_scan_over(vec![column(1, "a")])));
    let filter = Scan::Filter(Box::new(FilterScan {
        input: ScanSpine::new(table),
        predicate: Expr::FunctionCall {
            hint_list: Vec::new(),
            function: crate::Function::Builtin(crate::BuiltinFunction::InternalEqual),
            written_alias: WrittenAlias::Canonical,
            args: vec![
                Expr::cast(
                    Expr::ColumnRef {
                        column: column(1, "a"),
                        is_correlated: false,
                    },
                    Type::Int64,
                ),
                Expr::GetStructField {
                    expr: Box::new(Expr::MakeStruct {
                        fields: vec![int64(1)],
                        ty: Type::Int64,
                    }),
                    field_idx: 0,
                    ty: Type::Int64,
                    field_expr_is_positional: false,
                },
                Expr::GetJsonField {
                    expr: Box::new(Expr::Literal {
                        value: Value::Null,
                        ty: Type::Json,
                        has_explicit_type: true,
                        float_literal_id: crate::resolved::FloatLiteralId::default(),
                    }),
                    field_name: "a".to_string(),
                    ty: Type::Json,
                },
                Expr::Constant {
                    constant: Arc::new(SimpleConstant::new(["c"], Type::Int64, Value::Int64(1))),
                    ty: Type::Int64,
                },
                Expr::GetProtoField {
                    expr: Box::new(Expr::MakeProto {
                        fields: vec![MakeProtoField {
                            field: ProtoField::new(
                                "key",
                                1,
                                Type::Int64,
                                ProtoFieldCardinality::Required,
                            ),
                            expr: int64(1),
                        }],
                        ty: Type::Proto(Arc::new(ProtoType::new("pkg.TestMessage"))),
                    }),
                    field: ProtoField::new("key", 1, Type::Int64, ProtoFieldCardinality::Required),
                    get_has_bit: false,
                    ty: Type::Int64,
                },
            ],
            ty: Type::Bool,
            error_mode: ErrorMode::DefaultErrorMode,
            signature: CallSignature::each_argument_required(),
            collation_list: Default::default(),
        },
        column_list: vec![column(1, "a")],
    }));
    let join = Scan::Join(Box::new(JoinScan {
        hint_list: Vec::new(),
        left: ScanSpine::new(filter),
        right: Box::new(Scan::WithRef(WithRefScan {
            hint_list: Vec::new(),
            with_query_name: "q".to_string(),
            column_list: vec![column(2, "b")],
            node_source: None,
        })),
        join_type: JoinType::Inner,
        join_expr: None,
        has_using: false,
        column_list: vec![column(1, "a"), column(2, "b")].into(),
    }));
    let set_op = Scan::SetOperation(SetOperationScan {
        hint_list: Vec::new(),
        op_type: SetOperationType::UnionAll,
        column_match_mode: SetOperationColumnMatchMode::ByPosition,
        column_propagation_mode: SetOperationColumnPropagationMode::Strict,
        input_item_list: vec![
            SetOperationItem {
                scan: ScanSpine::new(join),
                output_column_list: vec![column(1, "a")],
            },
            SetOperationItem {
                scan: ScanSpine::new(Scan::SingleRow),
                output_column_list: vec![column(2, "b")],
            },
        ],
        column_list: vec![column(3, "c")],
    });
    let project = Scan::Project(ProjectScan {
        hint_list: Vec::new(),
        is_ordered: set_op.is_ordered(),
        input: ScanSpine::new(set_op),
        exprs: vec![ComputedColumn {
            column: column(3, "c"),
            expr: Expr::SubqueryExpr(Box::new(SubqueryExpr {
                hint_list: Vec::new(),
                subquery_type: SubqueryType::In,
                parameter_list: vec![KeyColumnRef {
                    column: column(1, "a"),
                    is_correlated: false,
                }],
                in_expr: Some(Box::new(int64(1))),
                subquery: Box::new(Scan::SingleRow),
                ty: Type::Bool,
                in_collation: Default::default(),
            })),
        }],
        column_list: vec![column(3, "c")],
        node_source: None,
    });
    let aggregate = Scan::Aggregate(Box::new(AggregateScan {
        hint_list: Vec::new(),
        input: ScanSpine::new(project),
        base: AggregateBase {
            group_by_list: Vec::new(),
            aggregate_list: Vec::new(),
            grouping_set_list: Vec::new(),
            grouping_call_list: vec![GroupingCall {
                group_by_column: column(3, "c"),
                output_column: column(5, "grouping"),
            }],
            column_list: vec![column(3, "c"), column(5, "grouping")],
        },
    }));
    let pivot = Scan::Pivot(Box::new(PivotScan {
        input: ScanSpine::new(aggregate),
        group_by_list: Vec::new(),
        pivot_expr_list: vec![PivotExpr {
            expr: Expr::AggregateFunctionCall(Box::new(AggregateCall {
                hint_list: Vec::new(),
                function: crate::Function::Builtin(crate::BuiltinFunction::InternalCountStar),
                written_alias: WrittenAlias::Canonical,
                args: Vec::new(),
                distinct: false,
                null_handling: NullHandlingModifier::DefaultNullHandling,
                where_expr: None,
                having_modifier: None,
                multi_level: None,
                order_by_item_list: Box::default(),
                limit: None,
                ty: Type::Int64,
                error_mode: ErrorMode::DefaultErrorMode,
                signature: CallSignature::each_argument_required(),
                collation_list: Default::default(),
            })),
            parse_location: crate::Span::new(0, 0),
        }],
        for_expr: PivotForExpr {
            expr: int64(1),
            parse_location: crate::Span::new(0, 0),
        },
        pivot_value_list: vec![PivotValueExpr {
            expr: int64(1),
            preserve_in_literal_remover: true,
        }],
        pivot_column_list: vec![PivotColumn {
            column: column(6, "pivot"),
            pivot_expr_index: 0,
            pivot_value_index: 0,
        }],
        column_list: vec![column(6, "pivot")],
    }));
    let unpivot = Scan::Unpivot(Box::new(UnpivotScan {
        input: ScanSpine::new(pivot),
        value_column_list: vec![column(7, "value")],
        label_column: column(8, "label"),
        label_list: vec![string_literal("pivot")],
        unpivot_arg_list: vec![UnpivotArg {
            column_list: vec![Expr::ColumnRef {
                column: column(6, "pivot"),
                is_correlated: false,
            }],
        }],
        projected_input_column_list: Vec::new(),
        include_nulls: false,
        column_list: vec![column(7, "value"), column(8, "label")],
    }));
    let analytic = Scan::Analytic(AnalyticScan {
        input: ScanSpine::new(unpivot),
        function_group_list: vec![AnalyticFunctionGroup {
            partition_by: Some(WindowPartitioning {
                hint_list: Vec::new(),
                partition_by_list: vec![KeyColumnRef::local(column(3, "c"))],
            }),
            order_by: Some(WindowOrdering {
                hint_list: Vec::new(),
                order_by_item_list: vec![OrderByItem {
                    column_ref: KeyColumnRef::local(column(3, "c")),
                    is_descending: true,
                    null_order: NullOrderMode::NullsLast,
                    collation: Default::default(),
                }],
            }),
            analytic_function_list: vec![ComputedColumn {
                column: column(4, "d"),
                expr: Expr::AnalyticFunctionCall(Box::new(AnalyticCall {
                    hint_list: Vec::new(),
                    function: crate::Function::Builtin(crate::BuiltinFunction::RowNumber),
                    written_alias: WrittenAlias::Canonical,
                    args: Vec::new(),
                    distinct: false,
                    null_handling: NullHandlingModifier::DefaultNullHandling,
                    where_expr: None,
                    window_frame: None,
                    ty: Type::Int64,
                    error_mode: ErrorMode::DefaultErrorMode,
                    signature: CallSignature::each_argument_required(),
                    collation_list: Default::default(),
                })),
            }],
        }],
        column_list: vec![column(3, "c"), column(4, "d")],
    });
    let order_by = Scan::OrderBy(OrderByScan {
        hint_list: Vec::new(),
        input: ScanSpine::new(analytic),
        items: vec![OrderByItem {
            column_ref: KeyColumnRef::local(column(3, "c")),
            is_descending: false,
            null_order: NullOrderMode::Unspecified,
            collation: Default::default(),
        }],
        column_list: vec![column(3, "c")],
        is_ordered: true,
    });
    let limit = Scan::LimitOffset(Box::new(LimitOffsetScan {
        input: ScanSpine::new(order_by),
        limit: int64(1),
        offset: Some(int64(1)),
        column_list: vec![column(3, "c")],
        is_ordered: true,
    }));
    let with = Scan::With(WithScan {
        entries: vec![WithEntry {
            name: "q".to_string(),
            subquery: Scan::SingleRow,
        }],
        query: Box::new(limit),
        column_list: vec![column(3, "c")],
        is_ordered: true,
        recursive: false,
    });
    Statement::Query(QueryStmt {
        hint_list: Vec::new(),
        is_value_table: false,
        output_columns: vec![OutputColumn {
            name: "c".into(),
            column: column(3, "c"),
        }],
        query: with,
    })
}

pub(super) fn one_of_every_dml_node() -> Vec<Statement> {
    let column = |id: usize, name: &str| ResolvedColumn::new(id, "t", name, Type::Int64);
    let target = || table_scan_over(vec![column(1, "a")]);

    vec![
        Statement::Insert(InsertStmt {
            hint_list: Vec::new(),
            table_scan: target(),
            insert_mode: InsertMode::OrIgnore,
            assert_rows_modified: None,
            insert_column_list: vec![column(1, "a")],
            source: InsertSource::Rows(vec![InsertRow {
                value_list: vec![DmlValue::Value(int64(1)), DmlValue::Default(Type::Int64)],
            }]),
            column_access_list: vec![ObjectAccess::Write],
        }),
        Statement::Delete(DeleteStmt {
            hint_list: Vec::new(),
            table_scan: target(),
            assert_rows_modified: Some(AssertRowsModified { rows: int64(1) }),
            column_access_list: vec![ObjectAccess::Read],
            where_expr: boolean(true),
        }),
        Statement::Update(UpdateStmt {
            hint_list: Vec::new(),
            table_scan: target(),
            column_access_list: vec![ObjectAccess::ReadWrite],
            assert_rows_modified: None,
            where_expr: boolean(true),
            update_item_list: vec![UpdateItem {
                target: Expr::ColumnRef {
                    column: column(1, "a"),
                    is_correlated: false,
                },
                set_value: DmlValue::Value(int64(1)),
            }],
            from_scan: Some(Scan::SingleRow),
        }),
        Statement::Merge(MergeStmt {
            hint_list: Vec::new(),
            table_scan: target(),
            column_access_list: vec![ObjectAccess::ReadWrite],
            from_scan: Scan::SingleRow,
            merge_expr: boolean(true),
            when_clause_list: vec![MergeWhen {
                match_type: MergeMatchType::Matched,
                match_expr: None,
                action_type: MergeActionType::Update,
                insert_column_list: Vec::new(),
                insert_row: None,
                update_item_list: vec![UpdateItem {
                    target: Expr::ColumnRef {
                        column: column(1, "a"),
                        is_correlated: false,
                    },
                    set_value: DmlValue::Value(int64(1)),
                }],
            }],
        }),
        Statement::Truncate(TruncateStmt {
            hint_list: Vec::new(),
            table_scan: target(),
        }),
    ]
}

pub(super) fn one_of_every_ddl_node() -> Vec<Statement> {
    let referenced: Arc<dyn Table> =
        Arc::new(SimpleTable::new("u", vec![Column::new("k", Type::Int64)]));
    let indexed = ResolvedColumn::new(6, "t", "a", Type::Int64);
    let option = || option_named("o", int64(1));
    let base = || CreateTableBase {
        is_value_table: false,
        connection: None,
        like_table: None,
        name_path: vec!["t".to_string()],
        create_scope: CreateScope::CreateTemp,
        create_mode: CreateMode::CreateOrReplace,
        option_list: vec![option()],
        column_definition_list: vec![ColumnDefinition {
            name: "a".into(),
            ty: Type::Int64,
            annotations: Some(ColumnAnnotations {
                not_null: true,
                option_list: vec![option()],
                child_list: vec![ColumnAnnotations {
                    not_null: false,
                    option_list: vec![option()],
                    child_list: Vec::new(),
                    collation_name: Default::default(),
                    type_parameters: Default::default(),
                }],
                collation_name: Default::default(),
                type_parameters: Default::default(),
            }),
            column: ResolvedColumn::new(1, "t", "a", Type::Int64),
            default_value: None,
        }],
        pseudo_column_list: vec![ResolvedColumn::new(
            2,
            "t",
            "_partitiontime",
            Type::Timestamp,
        )],
        primary_key: Some(PrimaryKey {
            column_offset_list: vec![0],
            option_list: vec![option()],
            unenforced: false,
            constraint_name: String::new(),
            column_name_list: vec!["a".to_string()],
        }),
        foreign_key_list: vec![ForeignKey {
            constraint_name: "fk".to_string(),
            referencing_column_offset_list: vec![0],
            referenced_table: Arc::clone(&referenced),
            referenced_written_path: "u".into(),
            referenced_column_offset_list: vec![0],
            match_mode: ForeignKeyMatchMode::Simple,
            update_action: ForeignKeyActionOperation::NoAction,
            delete_action: ForeignKeyActionOperation::NoAction,
            enforced: true,
            option_list: vec![option()],
            referencing_column_list: vec!["a".to_string()],
        }],
        collation_name: Default::default(),
    };
    let partition = || {
        vec![Expr::ColumnRef {
            column: ResolvedColumn::new(1, "t", "a", Type::Int64),
            is_correlated: false,
        }]
    };
    let view_base = || CreateViewBase {
        name_path: vec!["v".to_string()],
        create_scope: CreateScope::CreateDefaultScope,
        create_mode: CreateMode::CreateDefault,
        option_list: vec![option()],
        output_column_list: vec![OutputColumn {
            name: "a".into(),
            column: ResolvedColumn::new(3, "$view", "a", Type::Int64),
        }],
        has_explicit_columns: false,
        query: Some(Scan::SingleRow),
        sql: "SELECT 1".to_string(),
        sql_security: SqlSecurity::Unspecified,
        is_value_table: false,
        recursive: false,
        column_definition_list: base().column_definition_list,
    };

    vec![
        Statement::CreateTable(CreateTableStmt {
            hint_list: Vec::new(),
            base: base(),
            clone_from: None,
            copy_from: None,
            partition_by_list: partition(),
            cluster_by_list: partition(),
        }),
        Statement::CreateTableAsSelect(CreateTableAsSelectStmt {
            hint_list: Vec::new(),
            base: base(),
            partition_by_list: Vec::new(),
            cluster_by_list: Vec::new(),
            output_column_list: vec![OutputColumn {
                name: "a".into(),
                column: ResolvedColumn::new(2, "$create_as", "a", Type::Int64),
            }],
            query: Scan::SingleRow,
        }),
        Statement::CreateExternalTable(CreateExternalTableStmt {
            hint_list: Vec::new(),
            base: base(),
            with_partition_columns: Some(WithPartitionColumns {
                column_definition_list: vec![ColumnDefinition {
                    name: "p".into(),
                    ty: Type::Int64,
                    annotations: None,
                    column: ResolvedColumn::new(5, "t", "p", Type::Int64),
                    default_value: None,
                }],
            }),
        }),
        Statement::CreateModel(CreateModelStmt {
            hint_list: Vec::new(),
            name_path: vec!["m".to_string()],
            create_scope: CreateScope::CreateDefaultScope,
            create_mode: CreateMode::CreateDefault,
            option_list: vec![option()],
            output_column_list: Vec::new(),
            query: None,
            aliased_query_list: vec![CreateModelAliasedQuery {
                alias: "training_data".to_string(),
                query: Scan::SingleRow,
                output_column_list: Vec::new(),
            }],
            input_column_definition_list: Vec::new(),
            output_column_definition_list: Vec::new(),
            is_remote: true,
            connection: Some(Connection {
                connection: Arc::new(crate::catalog::SimpleConnection::new(["c"])),
            }),
        }),
        Statement::CreateView(CreateViewStmt {
            hint_list: Vec::new(),
            base: view_base(),
        }),
        Statement::CreateMaterializedView(CreateMaterializedViewStmt {
            hint_list: Vec::new(),
            base: view_base(),
            partition_by_list: partition(),
            cluster_by_list: partition(),
            replica_source: None,
        }),
        Statement::CreateFunction(CreateFunctionStmt {
            hint_list: Vec::new(),
            name_path: vec!["f".to_string()],
            create_scope: CreateScope::CreateTemp,
            create_mode: CreateMode::CreateOrReplace,
            has_explicit_return_type: true,
            return_type: Type::Int64,
            signature: ScalarFunctionSignature {
                arguments: vec![ScalarFunctionSignatureArgument {
                    name: "x".to_string(),
                    ty: ScalarFunctionSignatureType::Concrete(Type::Int64),
                    is_not_aggregate: false,
                }],
                result: ScalarFunctionSignatureType::Concrete(Type::Int64),
            },
            is_aggregate: false,
            language: "SQL".to_string(),
            code: "x".to_string(),
            aggregate_expression_list: Vec::new(),
            function_expression: Some(Expr::ArgumentRef {
                name: "x".to_string(),
                ty: Type::Int64,
                argument_kind: ArgumentKind::Scalar,
                parse_location: None,
            }),
            option_list: vec![option()],
            sql_security: SqlSecurity::Invoker,
            determinism_level: DeterminismLevel::NotDeterministic,
        }),
        Statement::CreateTableFunction(CreateTableFunctionStmt {
            hint_list: Vec::new(),
            name_path: vec!["tf".to_string()],
            create_scope: CreateScope::CreateDefaultScope,
            create_mode: CreateMode::CreateDefault,
            argument_name_list: vec!["t".to_string()],
            signature: TableValuedFunctionSignature {
                arguments: vec![
                    crate::catalog::TableValuedFunctionArgument::relation_with_schema(
                        vec![Column::new("a", Type::Int64)],
                        false,
                    )
                    .with_name("t"),
                ],
                result: TableValuedFunctionResult::RelationWithSchema(vec![Column::new(
                    "a",
                    Type::Int64,
                )]),
            },
            has_explicit_return_schema: false,
            option_list: vec![option()],
            language: "SQL".to_string(),
            code: "select a from t".to_string(),
            query: Some(Scan::RelationArgument(RelationArgumentScan {
                hint_list: Vec::new(),
                name: "t".to_string(),
                is_value_table: false,
                column_list: vec![ResolvedColumn::new(4, "t", "a", Type::Int64)],
            })),
            output_column_list: vec![OutputColumn {
                name: "a".into(),
                column: ResolvedColumn::new(4, "t", "a", Type::Int64),
            }],
            is_value_table: false,
            sql_security: SqlSecurity::Unspecified,
        }),
        Statement::CreateProcedure(CreateProcedureStmt {
            hint_list: Vec::new(),
            name_path: vec!["ds".to_string(), "p".to_string()],
            create_scope: CreateScope::CreateDefaultScope,
            create_mode: CreateMode::CreateDefault,
            argument_name_list: vec!["a".to_string(), "t".to_string()],
            signature: ProcedureSignature {
                arguments: vec![
                    ProcedureSignatureArgument {
                        name: "a".to_string(),
                        mode: ProcedureArgumentMode::Out,
                        kind: ProcedureArgumentKind::Scalar(Type::String),
                    },
                    ProcedureSignatureArgument {
                        name: "t".to_string(),
                        mode: ProcedureArgumentMode::NotSet,
                        kind: ProcedureArgumentKind::Relation(vec![Column::new("k", Type::Int64)]),
                    },
                ],
            },
            option_list: vec![option()],
            procedure_body: "BEGIN END".to_string(),
            language: String::new(),
            code: String::new(),
            external_security: SqlSecurity::Unspecified,
        }),
        Statement::CreateSchema(CreateSchemaStmt {
            hint_list: Vec::new(),
            name_path: vec!["s".to_string()],
            create_scope: CreateScope::CreateDefaultScope,
            create_mode: CreateMode::CreateIfNotExists,
            option_list: vec![option()],
            collation_name: Default::default(),
        }),
        Statement::Drop(DropStmt {
            hint_list: Vec::new(),
            object_type: "TABLE".to_string(),
            is_if_exists: true,
            name_path: vec!["t".to_string()],
            drop_mode: DropMode::Unspecified,
        }),
        Statement::CreateEntity(CreateEntityStmt {
            hint_list: Vec::new(),
            name_path: vec!["region-us".to_string(), "r".to_string()],
            create_scope: CreateScope::CreateDefaultScope,
            create_mode: CreateMode::CreateIfNotExists,
            entity_type: "RESERVATION".to_string(),
            entity_body_json: Some("{}".to_string()),
            entity_body_text: None,
            option_list: vec![option()],
        }),
        Statement::AlterEntity(AlterEntityStmt {
            hint_list: Vec::new(),
            name_path: vec!["region-us".to_string(), "r".to_string()],
            alter_action_list: vec![AlterAction::SetOptions {
                option_list: vec![option()],
            }],
            entity_type: "RESERVATION".to_string(),
            is_if_exists: false,
        }),
        Statement::CreateIndex(CreateIndexStmt {
            hint_list: Vec::new(),
            name_path: vec!["i".to_string()],
            create_mode: CreateMode::CreateIfNotExists,
            table_name_path: vec!["t".to_string()],
            table_scan: table_scan_over(vec![indexed.clone()]),
            index_type: IndexType::Search,
            index_all_columns: false,
            index_item_list: vec![IndexItem {
                column_ref: Expr::local_column_ref(indexed.clone()),
            }],
            storing_expression_list: vec![string_literal("s")],
            option_list: vec![option()],
        }),
        Statement::AlterIndex(AlterIndexStmt {
            hint_list: Vec::new(),
            name_path: vec!["i".to_string()],
            table_name_path: vec!["t".to_string()],
            index_type: IndexType::Vector,
            table_scan: Some(table_scan_over(vec![indexed])),
            alter_action_list: vec![AlterAction::Rebuild],
            is_if_exists: true,
        }),
        Statement::DropIndex(DropIndexStmt {
            hint_list: Vec::new(),
            is_if_exists: false,
            name: "i".to_string(),
            table_name_path: vec!["t".to_string()],
            index_type: IndexType::Search,
        }),
        Statement::ExportData(ExportDataStmt {
            hint_list: Vec::new(),
            option_list: vec![option()],
            output_column_list: vec![OutputColumn {
                name: "a".into(),
                column: ResolvedColumn::new(2, "$export_data", "a", Type::Int64),
            }],
            is_value_table: false,
            query: Scan::SingleRow,
        }),
        Statement::ExportModel(ExportModelStmt {
            hint_list: Vec::new(),
            model_name_path: vec!["ds".to_string(), "m".to_string()],
            option_list: vec![option()],
        }),
        Statement::LoadData(LoadDataStmt {
            hint_list: Vec::new(),
            insertion_mode: LoadInsertionMode::Overwrite,
            base: base(),
            partition_by_list: Vec::new(),
            cluster_by_list: Vec::new(),
            from_files_option_list: vec![option()],
        }),
        Statement::CreateConnection(CreateConnectionStmt {
            hint_list: Vec::new(),
            name_path: vec!["us".to_string(), "c".to_string()],
            create_mode: CreateMode::CreateIfNotExists,
            option_list: vec![option()],
        }),
        Statement::CreateExternalSchema(CreateExternalSchemaStmt {
            hint_list: Vec::new(),
            name_path: vec!["ds".to_string()],
            create_scope: CreateScope::CreateDefaultScope,
            create_mode: CreateMode::CreateIfNotExists,
            connection: Some(Connection {
                connection: Arc::new(crate::catalog::SimpleConnection::new(["c"])),
            }),
            option_list: vec![option()],
        }),
        Statement::Undrop(UndropStmt {
            hint_list: Vec::new(),
            schema_object_kind: "SCHEMA".to_string(),
            name_path: vec!["ds".to_string()],
            is_if_not_exists: true,
            for_system_time_expr: Some(Expr::Literal {
                value: Value::Timestamp(0),
                ty: Type::Timestamp,
                has_explicit_type: true,
                float_literal_id: crate::resolved::FloatLiteralId::default(),
            }),
            option_list: vec![option()],
        }),
        Statement::DropFunction(DropFunctionStmt {
            hint_list: Vec::new(),
            is_if_exists: false,
            name_path: vec!["ds".to_string(), "f".to_string()],
            argument_types: Some(vec![Type::Int64]),
        }),
        Statement::DropTableFunction(DropTableFunctionStmt {
            hint_list: Vec::new(),
            is_if_exists: true,
            name_path: vec!["ds".to_string(), "tf".to_string()],
        }),
        Statement::DropMaterializedView(DropMaterializedViewStmt {
            hint_list: Vec::new(),
            is_if_exists: true,
            name_path: vec!["ds".to_string(), "mv".to_string()],
        }),
        Statement::DropSnapshotTable(DropSnapshotTableStmt {
            hint_list: Vec::new(),
            is_if_exists: true,
            name_path: vec!["ds".to_string(), "snap".to_string()],
        }),
        Statement::CreateSnapshotTable(CreateSnapshotTableStmt {
            hint_list: Vec::new(),
            name_path: vec!["ds".to_string(), "snap".to_string()],
            create_scope: CreateScope::CreateDefaultScope,
            create_mode: CreateMode::CreateIfNotExists,
            clone_from: Scan::Table(Box::new(table_scan_over(vec![ResolvedColumn::new(
                1,
                "t",
                "a",
                Type::Int64,
            )]))),
            option_list: vec![option()],
        }),
        Statement::CreateRowAccessPolicy(CreateRowAccessPolicyStmt {
            hint_list: Vec::new(),
            create_mode: CreateMode::CreateOrReplace,
            name: "p".to_string(),
            target_name_path: vec!["t".to_string()],
            grantee_expr_list: vec![string_literal("u")],
            table_scan: table_scan_over(vec![ResolvedColumn::new(5, "t", "a", Type::Int64)]),
            predicate: boolean(true),
            predicate_str: "TRUE".to_string(),
        }),
        Statement::DropRowAccessPolicy(DropRowAccessPolicyStmt {
            hint_list: Vec::new(),
            is_drop_all: false,
            is_if_exists: true,
            name: "p".to_string(),
            target_name_path: vec!["t".to_string()],
        }),
        Statement::AlterObject(AlterObjectStmt {
            hint_list: Vec::new(),
            object: AlterObject::Table,
            name_path: vec!["t".to_string()],
            alter_action_list: vec![
                AlterAction::SetOptions {
                    option_list: vec![option()],
                },
                AlterAction::AddConstraint(AddConstraintAction {
                    is_if_not_exists: false,
                    constraint: Constraint::ForeignKey(
                        base()
                            .foreign_key_list
                            .into_iter()
                            .next()
                            .expect("the base has one foreign key"),
                    ),
                    table: None,
                }),
                AlterAction::AddConstraint(AddConstraintAction {
                    is_if_not_exists: true,
                    constraint: Constraint::PrimaryKey(
                        base().primary_key.expect("the base has a primary key"),
                    ),
                    table: None,
                }),
                AlterAction::DropConstraint {
                    is_if_exists: true,
                    name: "fk".to_string(),
                },
                AlterAction::DropPrimaryKey {
                    is_if_exists: false,
                },
                AlterAction::AddColumn(Box::new(AddColumnAction {
                    is_if_not_exists: true,
                    column_definition: ColumnDefinition {
                        name: "added".to_string(),
                        ty: Type::String,
                        annotations: Some(ColumnAnnotations {
                            not_null: true,
                            ..ColumnAnnotations::default()
                        }),
                        column: ResolvedColumn::new(5, "t", "added", Type::String),
                        default_value: None,
                    },
                })),
                AlterAction::DropColumn {
                    is_if_exists: true,
                    name: "gone".to_string(),
                },
                AlterAction::RenameTo {
                    new_path: vec!["s".to_string(), "t2".to_string()],
                },
                AlterAction::SetCollate {
                    collation_name: CollationName::UndCi,
                },
                AlterAction::AlterColumnOptions {
                    is_if_exists: true,
                    column: "c".to_string(),
                    option_list: vec![option()],
                },
                AlterAction::AlterColumnDropNotNull {
                    is_if_exists: false,
                    column: "c".to_string(),
                },
                AlterAction::AlterColumnDropDefault {
                    is_if_exists: true,
                    column: "c".to_string(),
                },
                AlterAction::AlterColumnSetDataType(Box::new(AlterColumnSetDataTypeAction {
                    is_if_exists: false,
                    column: "c".to_string(),
                    existing_type: Some(Type::String),
                    existing_collation_names: Default::default(),
                    existing_type_parameters: Default::default(),
                    updated_type: Type::String,
                    updated_collation: Default::default(),
                    updated_type_parameters: TypeParameters::StringLength(ParameterBound::Written(
                        42,
                    )),
                    updated_type_parameter_tree: crate::types::TypeParameterTree {
                        parameters: TypeParameters::StringLength(ParameterBound::Written(42)),
                        children: Vec::new(),
                    },
                    updated_annotations: Some(ColumnAnnotations {
                        type_parameters: TypeParameters::StringLength(ParameterBound::Written(42)),
                        ..ColumnAnnotations::default()
                    }),
                })),
                AlterAction::AlterColumnSetDefault(Box::new(AlterColumnSetDefaultAction {
                    is_if_exists: false,
                    column: "c".to_string(),
                    default_value: ColumnDefaultValue {
                        expression: string_literal("x"),
                        sql: "'x'".to_string(),
                    },
                })),
            ],
            is_if_exists: false,
        }),
        Statement::AlterTableSetOptions(AlterTableSetOptionsStmt {
            hint_list: Vec::new(),
            name_path: vec!["t".to_string()],
            option_list: vec![option()],
            is_if_exists: true,
        }),
    ]
}

fn dcl_fixtures() -> impl Iterator<Item = Statement> {
    use super::{GrantStmt, ObjectUnit, Privilege, RevokeStmt};
    let privilege_list = || {
        vec![
            Privilege {
                action_type: "select".to_string(),
                unit_list: vec![ObjectUnit {
                    name_path: vec!["a".to_string()],
                }],
            },
            Privilege {
                action_type: "insert".to_string(),
                unit_list: Vec::new(),
            },
        ]
    };
    let grantee_expr_list = || vec![string_literal("user@example.com")];
    [
        Statement::Grant(GrantStmt {
            hint_list: Vec::new(),
            privilege_list: privilege_list(),
            object_type_list: vec!["TABLE".to_string()],
            name_path: vec!["ds".to_string(), "t".to_string()],
            grantee_expr_list: grantee_expr_list(),
        }),
        Statement::Revoke(RevokeStmt {
            hint_list: Vec::new(),
            privilege_list: privilege_list(),
            object_type_list: vec!["MATERIALIZED".to_string(), "VIEW".to_string()],
            name_path: vec!["ds".to_string(), "v".to_string()],
            grantee_expr_list: grantee_expr_list(),
        }),
    ]
    .into_iter()
}

fn transaction_fixtures() -> impl Iterator<Item = Statement> {
    [
        Statement::Begin(BeginStmt {
            hint_list: Vec::new(),
            read_write_mode: TransactionReadWriteMode::ModeReadOnly,
            isolation_level_list: vec!["SERIALIZABLE".to_string()],
        }),
        Statement::Commit(CommitStmt {
            hint_list: Vec::new(),
        }),
        Statement::Rollback(RollbackStmt {
            hint_list: Vec::new(),
        }),
    ]
    .into_iter()
}

fn assert_fixture() -> Statement {
    Statement::Assert(AssertStmt {
        hint_list: Vec::new(),
        expression: boolean(true),
        description: "a reason".to_string(),
    })
}

fn call_fixture() -> Statement {
    use super::{
        CallArgument, CallStmt, ProcedureArgumentKind, ProcedureArgumentMode, ProcedureSignature,
        ProcedureSignatureArgument,
    };
    Statement::Call(CallStmt {
        hint_list: Vec::new(),
        system_procedure: None,
        procedure_name_path: vec!["ds".to_string(), "p".to_string()],
        signature: ProcedureSignature {
            arguments: vec![ProcedureSignatureArgument {
                name: "x".to_string(),
                mode: ProcedureArgumentMode::InOut,
                kind: ProcedureArgumentKind::Scalar(Type::Int64),
            }],
        },
        argument_list: vec![CallArgument {
            expr: int64(1),
            mode: ProcedureArgumentMode::InOut,
            variable: Some("x".to_string()),
        }],
    })
}

fn grouping_sets_fixture() -> Statement {
    let source = ResolvedColumn::new(1, "t", "a", Type::Int64);
    let key = ResolvedColumn::new(2, "$groupby", "c", Type::Int64);
    let other = ResolvedColumn::new(3, "$groupby", "d", Type::Int64);
    let key_ref = || Expr::local_column_ref(key.clone());
    let other_ref = || Expr::local_column_ref(other.clone());
    Statement::Query(QueryStmt {
        hint_list: Vec::new(),
        is_value_table: false,
        output_columns: vec![OutputColumn {
            name: "c".into(),
            column: key.clone(),
        }],
        query: Scan::Aggregate(Box::new(AggregateScan {
            hint_list: Vec::new(),
            input: ScanSpine::new(Scan::Table(Box::new(table_scan_over(vec![source.clone()])))),
            base: AggregateBase {
                group_by_list: vec![
                    ComputedColumn {
                        column: key.clone(),
                        expr: Expr::local_column_ref(source.clone()),
                    },
                    ComputedColumn {
                        column: other.clone(),
                        expr: Expr::local_column_ref(source),
                    },
                ],
                aggregate_list: Vec::new(),
                grouping_set_list: vec![
                    GroupingSet::Set(vec![key_ref()]),
                    GroupingSet::Rollup(vec![
                        GroupingSetMultiColumn {
                            column_list: vec![key_ref()],
                        },
                        GroupingSetMultiColumn {
                            column_list: vec![other_ref()],
                        },
                    ]),
                    GroupingSet::Cube(vec![GroupingSetMultiColumn {
                        column_list: vec![key_ref(), other_ref()],
                    }]),
                ],
                grouping_call_list: Vec::new(),
                column_list: vec![key, other],
            },
        })),
    })
}

pub(super) fn every_fixture() -> impl Iterator<Item = Statement> {
    std::iter::once(one_of_everything())
        .chain(one_of_every_dml_node())
        .chain(one_of_every_ddl_node())
        .chain(std::iter::once(assert_fixture()))
        .chain(dcl_fixtures())
        .chain(transaction_fixtures())
        .chain(std::iter::once(call_fixture()))
        .chain(std::iter::once(recursive_fixture()))
        .chain(std::iter::once(match_recognize_fixture()))
        .chain(std::iter::once(tvf_relation_argument_fixture()))
        .chain(std::iter::once(graph_pattern_fixture()))
        .chain(std::iter::once(grouping_sets_fixture()))
        .chain(std::iter::once(create_property_graph_fixture()))
}

pub(super) fn create_property_graph_fixture() -> Statement {
    use super::{
        GraphElementLabel, GraphElementTable, GraphNodeTableReference, GraphPropertyDeclaration,
        GraphPropertyDefinition,
    };
    let person_id = ResolvedColumn::new(1, "person", "id", Type::Int64);
    let person_name = ResolvedColumn::new(2, "person", "name", Type::String);
    let edge_src = ResolvedColumn::new(3, "knows", "src", Type::Int64);
    let edge_dst = ResolvedColumn::new(4, "knows", "dst", Type::Int64);
    let column_ref = |column: &ResolvedColumn| Expr::local_column_ref(column.clone());
    let node_scan = TableScan {
        hint_list: Vec::new(),
        table: Arc::new(SimpleTable::new(
            "person",
            vec![
                Column::new("id", Type::Int64),
                Column::new("name", Type::String),
            ],
        )),
        written_path: "person".into(),
        for_system_time_expr: None,
        alias: None,
        column_list: vec![person_id.clone(), person_name.clone()],
        column_index_list: vec![0, 1],
        node_source: None,
    };
    let edge_scan = TableScan {
        hint_list: Vec::new(),
        table: Arc::new(SimpleTable::new(
            "knows",
            vec![
                Column::new("src", Type::Int64),
                Column::new("dst", Type::Int64),
            ],
        )),
        written_path: "knows".into(),
        for_system_time_expr: None,
        alias: None,
        column_list: vec![edge_src.clone(), edge_dst.clone()],
        column_index_list: vec![0, 1],
        node_source: None,
    };
    let endpoint = |edge: &ResolvedColumn| GraphNodeTableReference {
        node_table_identifier: "person".to_string(),
        edge_table_column_list: vec![column_ref(edge)],
        node_table_column_list: vec![column_ref(&person_id)],
    };
    Statement::CreatePropertyGraph(CreatePropertyGraphStmt {
        hint_list: Vec::new(),
        name_path: vec!["sq".to_string(), "g".to_string()],
        create_scope: CreateScope::CreateDefaultScope,
        create_mode: CreateMode::CreateOrReplace,
        node_table_list: vec![GraphElementTable {
            alias: "person".to_string(),
            input_scan: node_scan,
            key_list: vec![column_ref(&person_id)],
            source_node_reference: None,
            dest_node_reference: None,
            label_name_list: vec!["Person".to_string()],
            property_definition_list: vec![
                GraphPropertyDefinition {
                    is_measure: false,
                    expr: column_ref(&person_id),
                    sql: "id".to_string(),
                    property_declaration_name: "id".to_string(),
                    option_list: Vec::new(),
                },
                GraphPropertyDefinition {
                    is_measure: false,
                    expr: column_ref(&person_name),
                    sql: "name".to_string(),
                    property_declaration_name: "name".to_string(),
                    option_list: vec![option_named("o", int64(1))],
                },
            ],
        }],
        edge_table_list: vec![GraphElementTable {
            alias: "knows".to_string(),
            input_scan: edge_scan,
            key_list: vec![column_ref(&edge_src), column_ref(&edge_dst)],
            source_node_reference: Some(endpoint(&edge_src)),
            dest_node_reference: Some(endpoint(&edge_dst)),
            label_name_list: vec!["Knows".to_string()],
            property_definition_list: Vec::new(),
        }],
        label_list: vec![
            GraphElementLabel {
                name: "Person".to_string(),
                property_declaration_name_list: vec!["id".to_string(), "name".to_string()],
            },
            GraphElementLabel {
                name: "Knows".to_string(),
                property_declaration_name_list: Vec::new(),
            },
        ],
        property_declaration_list: vec![
            GraphPropertyDeclaration {
                name: "id".to_string(),
                ty: Type::Int64,
            },
            GraphPropertyDeclaration {
                name: "name".to_string(),
                ty: Type::String,
            },
        ],
    })
}

fn tvf_relation_argument_fixture() -> Statement {
    let source = ResolvedColumn::new(1, "t", "a", Type::Int64);
    let produced = ResolvedColumn::new(2, "f", "out", Type::Int64);
    let signature = TableValuedFunctionSignature {
        arguments: vec![
            crate::catalog::TableValuedFunctionArgument::positional(Type::Int64),
            crate::catalog::TableValuedFunctionArgument::any_relation(),
        ],
        result: TableValuedFunctionResult::RelationWithSchema(vec![Column::new(
            "out",
            Type::Int64,
        )]),
    };
    Statement::Query(QueryStmt {
        hint_list: Vec::new(),
        is_value_table: false,
        output_columns: vec![OutputColumn {
            name: "out".into(),
            column: produced.clone(),
        }],
        query: Scan::Tvf(Box::new(TvfScan {
            hint_list: Vec::new(),
            tvf: TableValuedFunctionIdentity::Catalog(Arc::new(
                crate::catalog::SimpleTableValuedFunction::new(
                    ["f"],
                    vec![signature.clone()],
                    crate::catalog::TableValuedFunctionOutput::Fixed(vec![Column::new(
                        "out",
                        Type::Int64,
                    )]),
                ),
            )),
            signature: ConcreteTvfSignature {
                arguments: vec![
                    ConcreteTvfArgument::Scalar {
                        ty: Type::Int64,
                        literal_value: Some(Value::Int64(1)),
                    },
                    ConcreteTvfArgument::Relation(vec![Column::new("a", Type::Int64)]),
                ],
                result_schema: vec![Column::new("out", Type::Int64)],
            },
            function_call_signature: signature,
            argument_list: vec![
                TvfArgument::Expr(int64(1)),
                TvfArgument::Relation(Box::new(RelationArgument {
                    scan: ScanSpine::new(Scan::Table(Box::new(TableScan {
                        node_source: Some(NodeSource::TableClause),
                        ..table_scan_over(vec![source.clone()])
                    }))),
                    argument_column_list: vec![source],
                })),
            ],
            column_index_list: vec![0],
            alias: None,
            node_source: None,
            history_bounds: None,
            column_list: vec![produced],
        })),
    })
}

struct GraphSchema {
    person: Arc<GraphNodeTable>,
    knows: Arc<GraphEdgeTable>,
    person_label: Arc<InstalledGraphElementLabel>,
    knows_label: Arc<InstalledGraphElementLabel>,
    weight: Arc<InstalledGraphPropertyDeclaration>,
    node_type: Arc<GraphElementType>,
    edge_type: Arc<GraphElementType>,
}

fn graph_schema() -> GraphSchema {
    let weight = Arc::new(InstalledGraphPropertyDeclaration::new(
        "weight",
        Type::Int64,
    ));
    let person_label = Arc::new(InstalledGraphElementLabel::new("Person", Vec::new()));
    let knows_label = Arc::new(InstalledGraphElementLabel::new(
        "Knows",
        vec![Arc::clone(&weight)],
    ));
    let people: Arc<dyn Table> = Arc::new(SimpleTable::new(
        "people",
        vec![Column::new("id", Type::Int64)],
    ));
    let edges: Arc<dyn Table> = Arc::new(SimpleTable::new(
        "knows",
        vec![
            Column::new("src", Type::Int64),
            Column::new("dst", Type::Int64),
            Column::new("weight", Type::Int64),
        ],
    ));
    let person = Arc::new(GraphNodeTable::new(InstalledGraphElementTable::new(
        "PersonTable",
        ["catalog", "graph"],
        people,
        vec![0],
        vec![Arc::clone(&person_label)],
        Vec::new(),
    )));
    let knows = Arc::new(GraphEdgeTable::new(
        InstalledGraphElementTable::new(
            "KnowsTable",
            ["catalog", "graph"],
            edges,
            vec![0, 1],
            vec![Arc::clone(&knows_label)],
            vec![InstalledGraphPropertyDefinition::from_input_column(
                Arc::clone(&weight),
                2,
            )],
        ),
        InstalledGraphNodeTableReference::new(Arc::clone(&person), vec![0], vec![0]),
        InstalledGraphNodeTableReference::new(Arc::clone(&person), vec![1], vec![0]),
    ));
    let element_type = |kind| {
        Arc::new(GraphElementType::new_with_element_tables(
            ["catalog", "graph"],
            kind,
            [match kind {
                GraphElementKind::Node => "PersonTable",
                GraphElementKind::Edge => "KnowsTable",
            }],
            vec![GraphPropertyType::new("weight", Type::Int64)],
        ))
    };
    GraphSchema {
        person,
        knows,
        person_label,
        knows_label,
        weight,
        node_type: element_type(GraphElementKind::Node),
        edge_type: element_type(GraphElementKind::Edge),
    }
}

fn graph_label_expr(label: &Arc<InstalledGraphElementLabel>) -> GraphLabelExpr {
    GraphLabelExpr::Nary {
        op: GraphLabelLogicalOp::And,
        operand_list: vec![
            GraphLabelExpr::Label(GraphLabel {
                label: Some(Arc::clone(label)),
                label_name: Some(string_literal(label.name())),
                parse_location: Some(crate::Span::new(1, 2)),
            }),
            GraphLabelExpr::Nary {
                op: GraphLabelLogicalOp::Or,
                operand_list: vec![
                    GraphLabelExpr::Wildcard {
                        parse_location: Some(crate::Span::new(3, 4)),
                    },
                    GraphLabelExpr::Label(GraphLabel {
                        label: None,
                        label_name: Some(string_literal("Other")),
                        parse_location: None,
                    }),
                ],
                parse_location: Some(crate::Span::new(3, 5)),
            },
        ],
        parse_location: Some(crate::Span::new(1, 5)),
    }
}

pub(super) fn graph_pattern_fixture() -> Statement {
    let schema = graph_schema();
    let option = || option_named("hint", int64(1));
    let node_column = |id, name| {
        ResolvedColumn::new(
            id,
            "$graph",
            name,
            Type::GraphElement(Arc::clone(&schema.node_type)),
        )
    };
    let edge_column = ResolvedColumn::new(
        3,
        "$graph",
        "e",
        Type::GraphElement(Arc::clone(&schema.edge_type)),
    );
    let first = node_column(1, "n");
    let last = node_column(2, "m");
    let head = node_column(8, "$head");
    let tail = node_column(9, "$tail");
    let seed = ResolvedColumn::new(10, "$graph", "seed", Type::Int64);
    let path_column = ResolvedColumn::new(
        4,
        "$graph",
        "p",
        Type::GraphPath(Arc::new(GraphPathType::new(
            Arc::clone(&schema.node_type),
            Arc::clone(&schema.edge_type),
        ))),
    );
    let grouped = ResolvedColumn::new(
        5,
        "$graph",
        "e_group",
        Type::Array(Arc::new(Type::GraphElement(Arc::clone(&schema.edge_type)))),
    );
    let weight = ResolvedColumn::new(7, "$graph", "weight", Type::Int64);

    let node_scan = |column: &ResolvedColumn| {
        Scan::GraphNode(Box::new(GraphNodeScan {
            filter_expr: Some(boolean(true)),
            hint_list: vec![option()],
            label_expr: graph_label_expr(&schema.person_label),
            target_element_table_list: vec![Arc::clone(&schema.person)],
            column_list: vec![column.clone()],
        }))
    };
    let edge_scan = Scan::GraphEdge(Box::new(GraphEdgeScan {
        filter_expr: Some(boolean(true)),
        hint_list: vec![option()],
        label_expr: graph_label_expr(&schema.knows_label),
        target_element_table_list: vec![Arc::clone(&schema.knows)],
        orientation: GraphEdgeOrientation::Right,
        lhs_hint_list: vec![option()],
        rhs_hint_list: vec![option()],
        cost_expr: Some(int64(1)),
        column_list: vec![edge_column.clone()],
    }));
    let path = Scan::GraphPath(Box::new(GraphPathScan {
        input_scan_list: vec![node_scan(&first), edge_scan, node_scan(&last)],
        filter_expr: Some(boolean(true)),
        path: Some(path_column.clone()),
        head: head.clone(),
        tail: tail.clone(),
        path_hint_list: vec![option()],
        quantifier: Some(GraphPathPatternQuantifier {
            lower_bound: int64(1),
            upper_bound: Some(int64(2)),
        }),
        group_variable_list: vec![GraphMakeArrayVariable {
            element: edge_column.clone(),
            array: grouped.clone(),
        }],
        path_mode: Some(GraphPathMode::Trail),
        search_prefix: Some(GraphPathSearchPrefix {
            prefix_type: GraphPathSearchPrefixType::Shortest,
            path_count: Some(int64(1)),
        }),
        path_cost: Some(GraphPathCost {
            cost_supertype: Type::Int64,
        }),
        column_list: vec![
            head.clone(),
            tail.clone(),
            first,
            edge_column.clone(),
            last,
            grouped,
            path_column,
        ],
    }));
    let pattern = Scan::GraphPattern(Box::new(GraphPatternScan {
        hint_list: Vec::new(),
        input_scan_list: vec![path],
        filter_expr: Some(Expr::Parameter {
            binding: ParameterBinding::Name("matched".into()),
            ty: Type::Bool,
            declaration: ParameterDeclaration::Declared,
        }),
        input_scan: Some(Box::new(Scan::GraphRef(GraphRefScan {
            column_list: vec![seed.clone()],
        }))),
        optional: true,
        column_list: vec![seed.clone(), head.clone(), tail, edge_column.clone()],
    }));

    let preceding = Scan::Project(ProjectScan {
        hint_list: Vec::new(),
        is_ordered: false,
        input: ScanSpine::new(Scan::SingleRow),
        exprs: vec![ComputedColumn {
            column: seed.clone(),
            expr: int64(1),
        }],
        column_list: vec![seed],
        node_source: None,
    });

    Statement::Query(QueryStmt {
        hint_list: Vec::new(),
        is_value_table: false,
        output_columns: vec![OutputColumn {
            name: "weight".into(),
            column: weight.clone(),
        }],
        query: Scan::GraphTable(GraphTableScan {
            property_graph: Arc::new(SimplePropertyGraph::new(["catalog", "graph"])),
            input_scan: Box::new(Scan::GraphLinear(GraphLinearScan {
                scan_list: vec![preceding, pattern],
                column_list: vec![head.clone(), edge_column.clone()],
            })),
            shape_expr_list: vec![ComputedColumn {
                column: weight.clone(),
                expr: Expr::GraphGetElementProperty(Box::new(GraphGetElementProperty {
                    expr: Box::new(Expr::local_column_ref(edge_column)),
                    property: Arc::clone(&schema.weight),
                    ty: Type::Int64,
                })),
            }],
            column_list: vec![head, weight],
        }),
    })
}

pub(super) fn match_recognize_fixture() -> Statement {
    let measure = ResolvedColumn::new(1, "$match_recognize", "m", Type::Int64);
    let match_number = ResolvedColumn::new(2, "$match_recognize", "$match_number", Type::Int64);
    let match_row_number =
        ResolvedColumn::new(3, "$match_recognize", "$match_row_number", Type::Int64);
    let classifier = ResolvedColumn::new(4, "$match_recognize", "$classifier", Type::String);
    Statement::Query(QueryStmt {
        hint_list: Vec::new(),
        is_value_table: false,
        output_columns: vec![OutputColumn {
            name: "m".into(),
            column: measure.clone(),
        }],
        query: Scan::MatchRecognize(Box::new(MatchRecognizeScan {
            input: ScanSpine::new(Scan::SingleRow),
            option_list: Vec::new(),
            analytic_function_group_list: vec![AnalyticFunctionGroup {
                partition_by: None,
                order_by: None,
                analytic_function_list: Vec::new(),
            }],
            pattern_variable_definition_list: vec![MatchRecognizeVariableDefinition {
                name: "A".to_string(),
                predicate: boolean(true),
            }],
            pattern: MatchRecognizePatternExpr::Quantification {
                operand: Box::new(MatchRecognizePatternExpr::VariableRef("A".to_string())),
                lower_bound: Box::new(int64(1)),
                upper_bound: Some(Box::new(int64(1))),
                is_reluctant: false,
            },
            after_match_skip_mode: AfterMatchSkipMode::EndOfMatch,
            measure_group_list: vec![MeasureGroup {
                pattern_variable_ref: None,
                aggregate_list: vec![ComputedColumn {
                    column: measure.clone(),
                    expr: int64(1),
                }],
            }],
            match_number_column: match_number.clone(),
            match_row_number_column: match_row_number.clone(),
            classifier_column: classifier.clone(),
            column_list: vec![measure, match_number, match_row_number, classifier],
        })),
    })
}

fn recursive_fixture() -> Statement {
    Statement::Query(QueryStmt {
        hint_list: Vec::new(),
        is_value_table: false,
        output_columns: Vec::new(),
        query: Scan::With(WithScan {
            entries: vec![WithEntry {
                name: "r".to_string(),
                subquery: Scan::Recursive(Box::new(RecursiveScan {
                    hint_list: Vec::new(),
                    op_type: RecursiveSetOperationType::UnionAll,
                    non_recursive_term: Box::new(SetOperationItem {
                        scan: ScanSpine::new(Scan::SingleRow),
                        output_column_list: Vec::new(),
                    }),
                    recursive_term: Box::new(SetOperationItem {
                        scan: ScanSpine::new(Scan::RecursiveRef(RecursiveRefScan {
                            hint_list: Vec::new(),
                            column_list: Vec::new(),
                            node_source: None,
                        })),
                        output_column_list: Vec::new(),
                    }),
                    column_list: Vec::new(),
                })),
            }],
            query: Box::new(Scan::SingleRow),
            column_list: Vec::new(),
            is_ordered: false,
            recursive: true,
        }),
    })
}

pub(super) fn cast_with_a_format(format: Expr, time_zone: Option<Expr>) -> Statement {
    let column = ResolvedColumn::new(1, "$query", "$col1", Type::Bytes);
    Statement::Query(QueryStmt {
        hint_list: Vec::new(),
        output_columns: vec![OutputColumn {
            name: "$col1".into(),
            column: column.clone(),
        }],
        is_value_table: false,
        query: Scan::Project(ProjectScan {
            hint_list: Vec::new(),
            is_ordered: false,
            input: ScanSpine::new(Scan::SingleRow),
            exprs: vec![ComputedColumn {
                column: column.clone(),
                expr: Expr::Cast {
                    collation: Default::default(),
                    expr: Box::new(string_literal("a")),
                    ty: Type::Bytes,
                    return_null_on_error: false,
                    format: Some(Box::new(CastFormat { format, time_zone })),
                },
            }],
            column_list: vec![column],
            node_source: None,
        }),
    })
}

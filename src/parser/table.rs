use super::list::list_span;
use super::{Parser, deferred_survives, raise_deferred};
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;
use crate::parser::expected::Expectation;

impl Parser<'_> {
    pub(super) fn parse_create_table_tail(
        &mut self,
        start: Span,
        scope: CreateScope,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let mut create = self.parse_create_table_prefix(start, scope, is_or_replace)?;

        if self.eat_reserved(kw!("as")) {
            create.query = Some(self.parse_query_after_as()?);
            create.span = start.to(self.prev_span());
        }

        Ok(create.into())
    }

    pub(super) fn parse_create_table_prefix(
        &mut self,
        start: Span,
        scope: CreateScope,
        is_or_replace: bool,
    ) -> Result<CreateTableStatement> {
        let is_if_not_exists = self.parse_if_not_exists()?;

        let name = self.parse_maybe_dashed_path_expression()?;
        let elements = self.parse_optional_table_element_list()?;

        if self.at_unreserved(kw!("primary")) {
            return Err(self.error_unprefixed(
                self.span(),
                "PRIMARY KEY must be defined in the table element list \
                         as column attribute or constraint.",
            ));
        }

        let like_path = self.parse_like_path_expression()?;

        let clone_from = self.parse_at_unreserved(kw!("clone"), Self::parse_clone_data_source)?;
        let copy_from = self.parse_at_unreserved(kw!("copy"), Self::parse_copy_data_source)?;

        let collate = self.parse_default_collate_clause()?;
        let (partition_by, cluster_by) = self.parse_optional_partition_and_cluster_by()?;
        self.reject_ttl_clause()?;
        let with_connection = self.parse_optional_with_connection_clause()?;
        let options = self.parse_optional_options_list()?;

        Ok(CreateTableStatement {
            name,
            elements,
            like_path,
            clone_from,
            copy_from,
            collate,
            partition_by,
            cluster_by,
            with_connection,
            options,
            query: None,
            scope,
            is_or_replace,
            is_if_not_exists,
            span: start.to(self.prev_span()),
        })
    }

    pub(super) fn parse_create_live_table_tail(
        &mut self,
        start: Span,
        scope_span: Option<Span>,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;

        let name = self.parse_maybe_dashed_path_expression()?;
        let elements = self.parse_optional_table_element_list()?;
        let collate = self.parse_default_collate_clause()?;
        let (partition_by, cluster_by) = self.parse_optional_partition_and_cluster_by()?;
        let with_connection = self.parse_optional_with_connection_clause()?;
        let options = self.parse_optional_options_list()?;
        let has_query = self.eat_reserved(kw!("as"));
        let query = self.parse_if(has_query, Self::parse_query_after_as)?;

        if let Some(scope_span) = scope_span {
            return Err(self.error(
                scope_span,
                "TEMP, TEMPORARY, PUBLIC, or PRIVATE modifiers are not supported for LIVE TABLE",
            ));
        }

        let span = start.to(self.prev_span());
        Ok(CreateLiveTableStatement {
            name,
            elements,
            collate,
            partition_by,
            cluster_by,
            with_connection,
            options,
            query,
            is_or_replace,
            is_if_not_exists,
            span,
        }
        .into())
    }

    pub(super) fn parse_create_external_table_tail(
        &mut self,
        start: Span,
        scope: CreateScope,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;

        let name = self.parse_maybe_dashed_path_expression()?;
        let elements = self.parse_optional_table_element_list()?;
        let like_path = self.parse_like_path_expression()?;
        let collate = self.parse_default_collate_clause()?;

        let (with_partition_columns, with_connection) =
            self.parse_with_partition_and_connection_clauses()?;

        let Some(options) = self.parse_optional_options_list()? else {
            let alternatives: &[Expectation] = if with_connection.is_some() {
                &[Expectation::Keyword("options")]
            } else if collate.is_some() || with_partition_columns.is_some() {
                &[
                    Expectation::Keyword("options"),
                    Expectation::Keyword("with"),
                ]
            } else if like_path.is_some() {
                &[
                    Expectation::Keyword("default"),
                    Expectation::Keyword("options"),
                    Expectation::Keyword("with"),
                ]
            } else if elements.is_some() {
                &[
                    Expectation::Keyword("default"),
                    Expectation::Keyword("like"),
                    Expectation::Keyword("options"),
                    Expectation::Keyword("with"),
                ]
            } else {
                &[
                    Expectation::Token("("),
                    Expectation::Keyword("default"),
                    Expectation::Keyword("like"),
                    Expectation::Keyword("options"),
                    Expectation::Keyword("with"),
                ]
            };
            return Err(self.expected_one_of(alternatives));
        };

        let span = start.to(options.span);
        Ok(CreateExternalTableStatement {
            name,
            elements,
            like_path,
            collate,
            with_partition_columns,
            with_connection,
            options,
            scope,
            is_or_replace,
            is_if_not_exists,
            span,
        }
        .into())
    }

    pub(super) fn parse_create_snapshot_tail(
        &mut self,
        start: Span,
        is_or_replace: bool,
    ) -> Result<Statement> {
        let object_kind = if self.eat_unreserved(kw!("table")) {
            None
        } else {
            let Some(kind) = self.parse_schema_object_kind()? else {
                return Err(self.unexpected());
            };
            Some(kind)
        };

        let mut kind_rejected = object_kind
            .filter(|&(kind, _)| kind != SchemaObjectKind::Schema)
            .map(|(kind, kind_span)| {
                self.error_unprefixed(
                    kind_span,
                    format!("CREATE SNAPSHOT {} is not supported", kind.name()),
                )
            });

        let statement = deferred_survives(
            &mut kind_rejected,
            self.parse_create_snapshot_body(start, is_or_replace, object_kind.is_some()),
        )?;
        raise_deferred(kind_rejected)?;
        Ok(statement)
    }

    fn parse_create_snapshot_body(
        &mut self,
        start: Span,
        is_or_replace: bool,
        is_schema: bool,
    ) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_maybe_dashed_path_expression()?;
        let clone_from = self.parse_clone_data_source()?;
        let options = self.parse_optional_options_list()?;

        let span = start.to(self.prev_span());
        let kind = if is_schema {
            StatementKind::CreateSnapshot(Box::new(CreateSnapshotStatement {
                name,
                clone_from,
                options,
                is_or_replace,
                is_if_not_exists,
                span,
            }))
        } else {
            StatementKind::CreateSnapshotTable(Box::new(CreateSnapshotTableStatement {
                name,
                clone_from,
                options,
                is_or_replace,
                is_if_not_exists,
                span,
            }))
        };
        Ok(Statement { kind, span })
    }

    fn parse_clone_data_source(&mut self) -> Result<CloneDataSource> {
        self.expect_unreserved(kw!("clone"))?;
        self.parse_clone_data_source_body()
    }

    pub(super) fn parse_clone_data_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.expect_unreserved(kw!("data"))?;
        self.expect_reserved(kw!("into"))?;
        let target = self.parse_maybe_dashed_path_expression()?;
        self.expect_reserved(kw!("from"))?;
        let mut sources = vec![self.parse_clone_data_source_body()?];
        while self.eat_reserved(kw!("union")) {
            self.expect_reserved(kw!("all"))?;
            sources.push(self.parse_clone_data_source_body()?);
        }
        let list_span = list_span(&sources, |s| s.span);
        let span = start.to(list_span);
        Ok(CloneDataStatement {
            target,
            sources: CloneDataSourceList {
                sources,
                span: list_span,
            },
            span,
        }
        .into())
    }

    fn parse_clone_data_source_body(&mut self) -> Result<CloneDataSource> {
        let path = self.parse_maybe_dashed_path_expression()?;
        let for_system_time = self.parse_at_system_time(None)?;
        let where_clause = self.parse_at_reserved(kw!("where"), Self::parse_where_clause)?;
        let span = path.span.to(self.prev_span());
        Ok(CloneDataSource {
            path,
            for_system_time,
            where_clause,
            span,
        })
    }

    fn parse_copy_data_source(&mut self) -> Result<CopyDataSource> {
        self.bump();
        let CloneDataSource {
            path,
            for_system_time,
            where_clause,
            span,
        } = self.parse_clone_data_source_body()?;
        Ok(CopyDataSource {
            path,
            for_system_time,
            where_clause,
            span,
        })
    }

    fn parse_like_path_expression(&mut self) -> Result<Option<PathExpression>> {
        if !self.eat_reserved(kw!("like")) {
            return Ok(None);
        }
        Ok(Some(self.parse_maybe_dashed_path_expression()?))
    }

    pub(super) fn parse_with_partition_columns_clause(
        &mut self,
    ) -> Result<WithPartitionColumnsClause> {
        let start = self.bump();
        self.expect_reserved(kw!("partition"))?;
        let end = self.expect_unreserved(kw!("columns"))?;
        let elements = self.parse_optional_table_element_list()?;
        Ok(WithPartitionColumnsClause {
            span: start.to(elements.as_ref().map_or(end, |e| e.span)),
            elements,
        })
    }

    fn reject_ttl_clause(&mut self) -> Result<()> {
        let Some(row) = self.eat_unreserved_span(kw!("row")) else {
            return Ok(());
        };
        self.expect_unreserved(kw!("deletion"))?;
        self.expect_unreserved(kw!("policy"))?;
        self.parse_expr_in_parens()?;
        Err(self.error_unprefixed(row, "ROW DELETION POLICY clause is not supported."))
    }
}

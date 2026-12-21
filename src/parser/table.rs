use super::create::CreateHead;
use super::{Parser, deferred_survives, raise_deferred};
use crate::ast::visit::list_span;
use crate::ast::*;
use crate::error::Result;
use crate::lexer::keyword::kw;

impl Parser<'_> {
    pub(super) fn parse_create_table(&mut self, head: CreateHead) -> Result<Statement> {
        let mut create = self.parse_create_table_without_query(head)?;
        create.query = self.parse_after(kw::AS, Self::parse_query_after_as)?;
        create.span = head.start.to(self.prev_span());
        Ok(create.into())
    }

    pub(super) fn parse_create_table_without_query(
        &mut self,
        head: CreateHead,
    ) -> Result<CreateTableStatement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_maybe_dashed_path_expression()?;
        let elements = self.parse_optional_table_element_list()?;
        if self.at(kw::PRIMARY) {
            return Err(self.error_unprefixed(
                self.span(),
                "PRIMARY KEY must be defined in the table element list \
                         as column attribute or constraint.",
            ));
        }
        let like_path = self.parse_like_path_expression()?;
        let clone_from = self.parse_after(kw::CLONE, Self::parse_clone_data_source)?;
        let copy_from = self.parse_after(kw::COPY, Self::parse_clone_data_source)?;
        let copy_from = copy_from.map(|source| CopyDataSource {
            path: source.path,
            for_system_time: source.for_system_time,
            where_clause: source.where_clause,
            span: source.span,
        });
        let collate = self.parse_default_collate_clause()?;
        let (partition_by, cluster_by) = self.parse_optional_partition_and_cluster_by()?;
        self.reject_ttl_clause()?;
        Ok(CreateTableStatement {
            name,
            elements,
            like_path,
            clone_from,
            copy_from,
            collate,
            partition_by,
            cluster_by,
            with_connection: self.parse_optional_with_connection_clause()?,
            options: self.parse_optional_options_list()?,
            query: None,
            scope: head.scope,
            is_or_replace: head.is_or_replace,
            is_if_not_exists,
            span: head.start.to(self.prev_span()),
        })
    }

    pub(super) fn parse_create_live_table(&mut self, head: CreateHead) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_maybe_dashed_path_expression()?;
        let elements = self.parse_optional_table_element_list()?;
        let collate = self.parse_default_collate_clause()?;
        let (partition_by, cluster_by) = self.parse_optional_partition_and_cluster_by()?;
        let with_connection = self.parse_optional_with_connection_clause()?;
        let options = self.parse_optional_options_list()?;
        let query = self.parse_after(kw::AS, Self::parse_query_after_as)?;
        if let Some(scope_span) = head.scope_span {
            return Err(self.error(
                scope_span,
                "TEMP, TEMPORARY, PUBLIC, or PRIVATE modifiers are not supported for LIVE TABLE",
            ));
        }
        Ok(CreateLiveTableStatement {
            name,
            elements,
            collate,
            partition_by,
            cluster_by,
            with_connection,
            options,
            query,
            is_or_replace: head.is_or_replace,
            is_if_not_exists,
            span: head.start.to(self.prev_span()),
        }
        .into())
    }

    pub(super) fn parse_create_external_table(&mut self, head: CreateHead) -> Result<Statement> {
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_maybe_dashed_path_expression()?;
        let elements = self.parse_optional_table_element_list()?;
        let like_path = self.parse_like_path_expression()?;
        let collate = self.parse_default_collate_clause()?;
        let (with_partition_columns, with_connection) =
            self.parse_with_partition_and_connection_clauses()?;
        let Some(options) = self.parse_optional_options_list()? else {
            // The clauses that could still have come before `OPTIONS`.
            let missing: &[&str] = if with_connection.is_some() {
                &["OPTIONS"]
            } else if collate.is_some() || with_partition_columns.is_some() {
                &["OPTIONS", "WITH"]
            } else if like_path.is_some() {
                &["DEFAULT", "OPTIONS", "WITH"]
            } else if elements.is_some() {
                &["DEFAULT", "LIKE", "OPTIONS", "WITH"]
            } else {
                &["(", "DEFAULT", "LIKE", "OPTIONS", "WITH"]
            };
            return Err(self.expected_one_of(missing));
        };
        Ok(CreateExternalTableStatement {
            name,
            elements,
            like_path,
            collate,
            with_partition_columns,
            with_connection,
            options,
            scope: head.scope,
            is_or_replace: head.is_or_replace,
            is_if_not_exists,
            span: head.start.to(self.prev_span()),
        }
        .into())
    }

    pub(super) fn parse_create_snapshot(&mut self, head: CreateHead) -> Result<Statement> {
        if self.eat(kw::TABLE) {
            return self.parse_create_snapshot_of(head, false);
        }
        let (kind, kind_span) = self.expect_schema_object_kind()?;
        let mut unsupported = (kind != SchemaObjectKind::Schema).then(|| {
            let message = format!("CREATE SNAPSHOT {} is not supported", kind.name());
            self.error_unprefixed(kind_span, message)
        });
        let statement =
            deferred_survives(&mut unsupported, self.parse_create_snapshot_of(head, true))?;
        raise_deferred(unsupported)?;
        Ok(statement)
    }

    fn parse_create_snapshot_of(&mut self, head: CreateHead, is_schema: bool) -> Result<Statement> {
        let is_or_replace = head.is_or_replace;
        let is_if_not_exists = self.parse_if_not_exists()?;
        let name = self.parse_maybe_dashed_path_expression()?;
        self.expect(kw::CLONE)?;
        let clone_from = self.parse_clone_data_source()?;
        let options = self.parse_optional_options_list()?;
        let span = head.start.to(self.prev_span());
        Ok(if is_schema {
            CreateSnapshotStatement {
                name,
                clone_from,
                options,
                is_or_replace,
                is_if_not_exists,
                span,
            }
            .into()
        } else {
            CreateSnapshotTableStatement {
                name,
                clone_from,
                options,
                is_or_replace,
                is_if_not_exists,
                span,
            }
            .into()
        })
    }

    pub(super) fn parse_clone_data_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.expect_all(&[kw::DATA, kw::INTO])?;
        let target = self.parse_maybe_dashed_path_expression()?;
        self.expect(kw::FROM)?;
        let mut sources = vec![self.parse_clone_data_source()?];
        while self.eat(kw::UNION) {
            self.expect(kw::ALL)?;
            sources.push(self.parse_clone_data_source()?);
        }
        let span = list_span(&sources);
        Ok(CloneDataStatement {
            target,
            sources: CloneDataSourceList {
                items: sources,
                span,
            },
            span: start.to(span),
        }
        .into())
    }

    fn parse_clone_data_source(&mut self) -> Result<CloneDataSource> {
        let start = self.span();
        Ok(CloneDataSource {
            path: self.parse_maybe_dashed_path_expression()?,
            for_system_time: self.parse_optional_for_system_time()?,
            where_clause: self.parse_at(kw::WHERE, Self::parse_where_clause)?,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_like_path_expression(&mut self) -> Result<Option<PathExpression>> {
        self.parse_after(kw::LIKE, Self::parse_maybe_dashed_path_expression)
    }

    pub(super) fn parse_with_partition_columns_clause(
        &mut self,
    ) -> Result<WithPartitionColumnsClause> {
        let start = self.bump();
        self.expect_all(&[kw::PARTITION, kw::COLUMNS])?;
        Ok(WithPartitionColumnsClause {
            elements: self.parse_optional_table_element_list()?,
            span: start.to(self.prev_span()),
        })
    }

    fn reject_ttl_clause(&mut self) -> Result<()> {
        let Some(row) = self.eat_span(kw::ROW) else {
            return Ok(());
        };
        self.expect_all(&[kw::DELETION, kw::POLICY])?;
        self.parse_expr_in_parens()?;
        Err(self.error_unprefixed(row, "ROW DELETION POLICY clause is not supported."))
    }
}

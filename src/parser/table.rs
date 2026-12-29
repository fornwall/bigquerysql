use super::Parser;
use super::create::CreateHead;
use crate::ast::*;
use crate::lexer::keyword::kw;

impl Parser<'_> {
    pub(super) fn parse_create_table(&mut self, head: CreateHead) -> Statement {
        let mut create = self.parse_create_table_without_query(head);
        create.query = self.eat(kw::AS).then(|| self.parse_query_after_as());
        create.span = head.start.to(self.prev_span());
        create.into()
    }

    pub(super) fn parse_create_table_without_query(
        &mut self,
        head: CreateHead,
    ) -> CreateTableStatement {
        let is_if_not_exists = self.parse_if_not_exists();
        let name = self.parse_maybe_dashed_path_expression();
        let elements = self.parse_optional_table_element_list();
        if self.at(kw::PRIMARY) {
            self.fail_unprefixed(
                self.span(),
                "PRIMARY KEY must be defined in the table element list \
                         as column attribute or constraint.",
            );
        }
        let like_path = self.parse_like_path_expression();
        let clone_from = self.eat(kw::CLONE).then(|| self.parse_clone_data_source());
        let copy_from = self.eat(kw::COPY).then(|| self.parse_clone_data_source());
        let copy_from = copy_from.map(|source| CopyDataSource {
            path: source.path,
            for_system_time: source.for_system_time,
            where_clause: source.where_clause,
            span: source.span,
        });
        let collate = self.parse_default_collate_clause();
        let (partition_by, cluster_by) = self.parse_optional_partition_and_cluster_by();
        self.reject_ttl_clause();
        CreateTableStatement {
            name,
            elements,
            like_path,
            clone_from,
            copy_from,
            collate,
            partition_by,
            cluster_by,
            with_connection: self.parse_optional_with_connection_clause(),
            options: self.parse_optional_options_list(),
            query: None,
            scope: head.scope,
            is_or_replace: head.is_or_replace,
            is_if_not_exists,
            span: head.start.to(self.prev_span()),
        }
    }

    pub(super) fn parse_create_external_table(&mut self, head: CreateHead) -> Statement {
        let is_if_not_exists = self.parse_if_not_exists();
        let name = self.parse_maybe_dashed_path_expression();
        let elements = self.parse_optional_table_element_list();
        let like_path = self.parse_like_path_expression();
        let collate = self.parse_default_collate_clause();
        let (with_partition_columns, with_connection) =
            self.parse_with_partition_and_connection_clauses();
        let options = self.parse_optional_options_list();
        if options.is_none() {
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
            self.fail_expected_one_of(missing);
        }
        CreateExternalTableStatement {
            name,
            elements,
            like_path,
            collate,
            with_partition_columns,
            with_connection,
            options: options.unwrap_or_else(|| (Vec::new(), head.start).into()),
            scope: head.scope,
            is_or_replace: head.is_or_replace,
            is_if_not_exists,
            span: head.start.to(self.prev_span()),
        }
        .into()
    }

    pub(super) fn parse_create_snapshot(&mut self, head: CreateHead) -> Statement {
        let is_table = self.eat(kw::TABLE);
        let object = (!is_table).then(|| self.expect_schema_object_kind());
        let is_if_not_exists = self.parse_if_not_exists();
        let name = self.parse_maybe_dashed_path_expression();
        self.expect(kw::CLONE);
        let clone_from = self.parse_clone_data_source();
        let options = self.parse_optional_options_list();
        match object {
            None => CreateSnapshotTableStatement {
                name,
                clone_from,
                options,
                is_or_replace: head.is_or_replace,
                is_if_not_exists,
                span: head.start.to(self.prev_span()),
            }
            .into(),
            Some((SchemaObjectKind::Schema, _)) => {
                self.not_supported("CreateSnapshotStatement", head.start)
            }
            Some((kind, kind_span)) => {
                let message = format!("CREATE SNAPSHOT {} is not supported", kind.name());
                self.fail_unprefixed(kind_span, message);
                self.no_statement()
            }
        }
    }

    pub(super) fn parse_clone_data_source(&mut self) -> CloneDataSource {
        let start = self.span();
        CloneDataSource {
            path: self.parse_maybe_dashed_path_expression(),
            for_system_time: self.parse_optional_for_system_time(),
            where_clause: self.at(kw::WHERE).then(|| self.parse_where_clause()),
            span: start.to(self.prev_span()),
        }
    }

    fn parse_like_path_expression(&mut self) -> Option<PathExpression> {
        self.eat(kw::LIKE)
            .then(|| self.parse_maybe_dashed_path_expression())
    }

    pub(super) fn parse_with_partition_columns_clause(&mut self) -> WithPartitionColumnsClause {
        let start = self.bump();
        self.expect_all(&[kw::PARTITION, kw::COLUMNS]);
        WithPartitionColumnsClause {
            elements: self.parse_optional_table_element_list(),
            span: start.to(self.prev_span()),
        }
    }

    fn reject_ttl_clause(&mut self) {
        let Some(row) = self.eat_span(kw::ROW) else {
            return;
        };
        self.expect_all(&[kw::DELETION, kw::POLICY]);
        self.parse_expr_in_parens();
        self.fail_unprefixed(row, "ROW DELETION POLICY clause is not supported.");
    }
}

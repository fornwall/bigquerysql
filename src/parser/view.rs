use super::*;

impl Parser<'_> {
    pub(super) fn parse_create_view(&mut self, head: CreateHead, kind: ViewKind) -> Statement {
        let recursive = self.eat_before(kw::RECURSIVE, kw::VIEW);
        let head = self.parse_create_if_not_exists(head);
        let name = self.parse_maybe_dashed_path_expression();
        let columns = self
            .at(TokenKind::LParen)
            .then(|| self.parse_column_with_options_list());
        let sql_security = self.parse_security_clause(kw::SQL);
        let (partition_by, cluster_by) = if kind == ViewKind::Materialized {
            self.parse_optional_partition_and_cluster_by()
        } else {
            (None, None)
        };
        let options = self.parse_optional_options_list();
        self.expect(kw::AS);
        let is_replica = kind == ViewKind::Materialized && self.eat(kw::REPLICA);
        let source = if is_replica {
            self.expect(kw::OF);
            ViewSource::ReplicaOf(self.parse_maybe_dashed_path_expression())
        } else {
            ViewSource::Query(self.parse_query_after_as())
        };
        CreateViewStatement {
            kind,
            name,
            columns,
            partition_by,
            cluster_by,
            options,
            source,
            head,
            recursive,
            sql_security,
            span: head.start.to(self.prev_span()),
        }
        .into()
    }

    fn parse_column_with_options_list(&mut self) -> ColumnWithOptionsList {
        self.comma_list_in_parens(|p| {
            let name = p.parse_identifier();
            let options = p.parse_optional_options_list();
            ColumnWithOptions {
                span: name.span.to_end_of(&options),
                name,
                options,
            }
        })
        .into()
    }
}

use super::*;

impl Parser<'_> {
    pub(super) fn parse_export_statement(&mut self) -> Statement {
        let start = self.bump();
        match self.kind().keyword() {
            Some(kw::DATA) => {
                let (with_connection, options) = self.parse_export_data_target();
                self.expect(kw::AS);
                ExportDataStatement {
                    with_connection,
                    options,
                    query: self.parse_query_after_as(),
                    span: start.to(self.prev_span()),
                }
                .into()
            }
            Some(kw::MODEL) => {
                self.bump();
                ExportModelStatement {
                    name: self.parse_path_expression(),
                    with_connection: self.parse_optional_with_connection_clause(),
                    options: self.parse_optional_options_list(),
                    span: start.to(self.prev_span()),
                }
                .into()
            }
            Some(kw::TABLE) => self.parse_export_table_metadata(start),
            _ => {
                self.fail_expected(&["DATA", "MODEL", "TABLE"]);
                self.no_statement()
            }
        }
    }

    /// Parses what stands between `EXPORT` and the query of an `EXPORT DATA`.
    pub(super) fn parse_export_data_target(
        &mut self,
    ) -> (Option<WithConnectionClause>, Option<OptionsList>) {
        self.expect(kw::DATA);
        (
            self.parse_optional_with_connection_clause(),
            self.parse_optional_options_list(),
        )
    }

    fn parse_export_table_metadata(&mut self, start: Span) -> Statement {
        let table = self.bump();
        let has_function = self.eat_before(kw::FUNCTION, kw::METADATA);
        self.expect(kw::FROM);
        let statement = ExportMetadataStatement {
            name: self.parse_maybe_dashed_path_expression(),
            with_connection: self.parse_optional_with_connection_clause(),
            options: self.parse_optional_options_list(),
            span: start.to(self.prev_span()),
        };
        if has_function {
            self.fail_unprefixed(table, "EXPORT TABLE FUNCTION METADATA is not supported");
        }
        statement.into()
    }
}

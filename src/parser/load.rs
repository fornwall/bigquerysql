use super::Parser;
use crate::ast::{
    AuxLoadDataFromFilesOptionsList, AuxLoadDataPartitionsClause, AuxLoadDataStatement,
    LoadInsertionMode, PathExpression, Statement, WithConnectionClause, WithPartitionColumnsClause,
};
use crate::error::Result;
use crate::lexer::keyword::kw;
use crate::parser::expected::Expectation;

impl Parser<'_> {
    pub(super) fn parse_load_data_statement(&mut self) -> Result<Statement> {
        let start = self.bump();
        self.expect_unreserved(kw!("data"))?;
        let insertion_mode = if self.eat_reserved(kw!("into")) {
            LoadInsertionMode::Into
        } else if self.eat_unreserved(kw!("overwrite")) {
            LoadInsertionMode::Overwrite
        } else {
            return Err(self.expected_one_of(&[
                Expectation::Keyword("into"),
                Expectation::Keyword("overwrite"),
            ]));
        };
        let (is_temp_table, name) = self.parse_load_data_target()?;
        let elements = self.parse_optional_table_element_list()?;
        let partitions = self.parse_load_data_partitions_clause()?;
        let collate = self.parse_collate_clause()?;
        let partition_by = self.parse_optional_partition_by_no_hint()?;
        let cluster_by = self.parse_optional_cluster_by()?;
        let options = self.parse_optional_options_list()?;
        let from = self.expect_reserved(kw!("from"))?;
        self.expect_unreserved(kw!("files"))?;
        let files_options = self.parse_options_list()?;
        let from_files = AuxLoadDataFromFilesOptionsList {
            span: from.to(files_options.span),
            options: files_options,
        };
        let (with_partition_columns, with_connection) =
            self.parse_with_partition_and_connection_clauses()?;
        let span = start.to(self.prev_span());
        Ok(AuxLoadDataStatement {
            insertion_mode,
            is_temp_table,
            name,
            elements,
            partitions,
            collate,
            partition_by,
            cluster_by,
            options,
            from_files,
            with_partition_columns,
            with_connection,
            span,
        }
        .into())
    }

    fn parse_load_data_target(&mut self) -> Result<(bool, PathExpression)> {
        let is_temp_table = (self.at_unreserved(kw!("temp"))
            || self.at_unreserved(kw!("temporary")))
            && self.peek_unreserved(1, kw!("table"));
        if is_temp_table {
            self.bump();
            self.bump();
        }
        Ok((is_temp_table, self.parse_maybe_dashed_path_expression()?))
    }

    fn parse_load_data_partitions_clause(&mut self) -> Result<Option<AuxLoadDataPartitionsClause>> {
        let is_overwrite = self.at_unreserved(kw!("overwrite"));
        if !is_overwrite && !self.at_unreserved(kw!("partitions")) {
            return Ok(None);
        }
        let start = self.bump();
        if is_overwrite {
            self.expect_unreserved(kw!("partitions"))?;
        }
        let (filter, close) = self.parse_expr_in_parens()?;
        Ok(Some(AuxLoadDataPartitionsClause {
            is_overwrite,
            filter,
            span: start.to(close),
        }))
    }

    pub(super) fn parse_with_partition_and_connection_clauses(
        &mut self,
    ) -> Result<(
        Option<WithPartitionColumnsClause>,
        Option<WithConnectionClause>,
    )> {
        let mut with_partition_columns = None;
        if self.at_reserved(kw!("with")) {
            if self.peek_reserved(1, kw!("partition")) {
                with_partition_columns = Some(self.parse_with_partition_columns_clause()?);
            } else if !self.peek_unreserved(1, kw!("connection")) {
                self.bump();
                return Err(self.expected_one_of(&[
                    Expectation::Keyword("connection"),
                    Expectation::Keyword("partition"),
                ]));
            }
        }
        let with_connection = self.parse_optional_with_connection_clause()?;
        Ok((with_partition_columns, with_connection))
    }
}

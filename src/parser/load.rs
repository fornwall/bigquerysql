use super::Parser;
use crate::ast::*;
use crate::lexer::keyword::kw;

impl Parser<'_> {
    pub(super) fn parse_load_data_statement(&mut self) -> Statement {
        let start = self.bump();
        self.expect(kw::DATA);
        let insertion_mode = self.expect_choice(&[
            (kw::INTO, LoadInsertionMode::Into),
            (kw::OVERWRITE, LoadInsertionMode::Overwrite),
        ]);
        let is_temp = self
            .eat_pair([kw::TEMP, kw::TEMPORARY], kw::TABLE)
            .is_some();
        let name = self.parse_maybe_dashed_path_expression();
        let elements = self.parse_optional_table_element_list();
        let partitions = self
            .at([kw::OVERWRITE, kw::PARTITIONS])
            .then(|| self.parse_load_data_partitions());
        let collate = self.parse_collate_clause();
        let (partition_by, cluster_by) = self.parse_optional_partition_and_cluster_by();
        let options = self.parse_optional_options_list();
        if !self.at(kw::FROM) {
            let clauses = [
                (partitions.is_some(), "PARTITIONS"),
                (collate.is_some(), "COLLATE"),
                (partition_by.is_some(), "PARTITION"),
                (cluster_by.is_some(), "CLUSTER"),
                (options.is_some(), "OPTIONS"),
            ];
            self.fail_after_clauses(&clauses, &["FROM"]);
        }
        let from = self.bump();
        self.expect(kw::FILES);
        let files_options = self.parse_options_list();
        let from_files = AuxLoadDataFromFilesOptionsList {
            span: from.to(files_options.span),
            options: files_options,
        };
        let (with_partition_columns, with_connection) =
            self.parse_with_partition_and_connection_clauses();
        AuxLoadDataStatement {
            insertion_mode,
            is_temp,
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
            span: start.to(self.prev_span()),
        }
        .into()
    }

    fn parse_load_data_partitions(&mut self) -> AuxLoadDataPartitionsClause {
        let start = self.span();
        AuxLoadDataPartitionsClause {
            is_overwrite: self.eat(kw::OVERWRITE),
            filter: {
                self.expect(kw::PARTITIONS);
                self.parse_expr_in_parens().0
            },
            span: start.to(self.prev_span()),
        }
    }

    pub(super) fn parse_with_partition_and_connection_clauses(
        &mut self,
    ) -> (
        Option<WithPartitionColumnsClause>,
        Option<WithConnectionClause>,
    ) {
        let has_partition_columns = self.at_pair(kw::WITH, kw::PARTITION);
        if !has_partition_columns && !self.at_nth(1, kw::CONNECTION) && self.eat(kw::WITH) {
            self.fail_expected(&["CONNECTION", "PARTITION"]);
        }
        (
            has_partition_columns.then(|| self.parse_with_partition_columns_clause()),
            self.parse_optional_with_connection_clause(),
        )
    }
}

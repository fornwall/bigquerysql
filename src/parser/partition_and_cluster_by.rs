use super::Parser;
use crate::ast::*;
use crate::error::Span;
use crate::lexer::keyword::kw;

impl Parser<'_> {
    pub(super) fn parse_optional_partition_by(&mut self) -> Option<PartitionBy> {
        self.at(kw::PARTITION).then(|| {
            let start = self.bump();
            let hint = self.parse_optional_hint_before_by();
            let (exprs, span) = self.parse_by_expressions(start);
            PartitionBy { hint, exprs, span }
        })
    }

    pub(super) fn parse_optional_partition_by_without_hint(&mut self) -> Option<PartitionBy> {
        self.at(kw::PARTITION).then(|| {
            let start = self.bump();
            let (exprs, span) = self.parse_by_expressions(start);
            PartitionBy {
                hint: None,
                exprs,
                span,
            }
        })
    }

    pub(super) fn parse_optional_cluster_by(&mut self) -> Option<ClusterBy> {
        self.at(kw::CLUSTER).then(|| {
            let start = self.bump();
            let (exprs, span) = self.parse_by_expressions(start);
            ClusterBy { exprs, span }
        })
    }

    pub(super) fn parse_optional_partition_and_cluster_by(
        &mut self,
    ) -> (Option<PartitionBy>, Option<ClusterBy>) {
        (
            self.parse_optional_partition_by_without_hint(),
            self.parse_optional_cluster_by(),
        )
    }

    fn parse_by_expressions(&mut self, start: Span) -> (Vec<Expr>, Span) {
        self.expect(kw::BY);
        let exprs = self.comma_separated(|p| p.parse_expr(0));
        (exprs, start.to(self.prev_span()))
    }
}

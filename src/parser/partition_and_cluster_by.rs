use super::Parser;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;

impl Parser<'_> {
    pub(super) fn parse_optional_partition_by(&mut self) -> Result<Option<PartitionBy>> {
        self.parse_at(kw::PARTITION, |p| {
            let start = p.bump();
            let hint = p.parse_optional_hint_before_by()?;
            let (exprs, span) = p.parse_by_expressions(start)?;
            Ok(PartitionBy { hint, exprs, span })
        })
    }

    pub(super) fn parse_optional_partition_by_without_hint(
        &mut self,
    ) -> Result<Option<PartitionBy>> {
        self.parse_at(kw::PARTITION, |p| {
            let start = p.bump();
            let (exprs, span) = p.parse_by_expressions(start)?;
            Ok(PartitionBy {
                hint: None,
                exprs,
                span,
            })
        })
    }

    pub(super) fn parse_optional_cluster_by(&mut self) -> Result<Option<ClusterBy>> {
        self.parse_at(kw::CLUSTER, |p| {
            let start = p.bump();
            let (exprs, span) = p.parse_by_expressions(start)?;
            Ok(ClusterBy { exprs, span })
        })
    }

    pub(super) fn parse_optional_partition_and_cluster_by(
        &mut self,
    ) -> Result<(Option<PartitionBy>, Option<ClusterBy>)> {
        Ok((
            self.parse_optional_partition_by_without_hint()?,
            self.parse_optional_cluster_by()?,
        ))
    }

    fn parse_by_expressions(&mut self, start: Span) -> Result<(Vec<Expr>, Span)> {
        self.expect(kw::BY)?;
        let exprs = self.comma_separated(|p| p.parse_expr(0))?;
        Ok((exprs, start.to(self.prev_span())))
    }
}

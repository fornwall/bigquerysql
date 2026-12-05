use super::Parser;
use super::list::list_span;
use crate::ast::*;
use crate::error::{Result, Span};
use crate::lexer::keyword::kw;

impl Parser<'_> {
    fn parse_partition_by(&mut self) -> Result<PartitionBy> {
        let start = self.expect_reserved(kw!("partition"))?;
        let hint = self.parse_optional_hint_before_by()?;
        let (exprs, span) = self.parse_by_expression_list(start)?;
        Ok(PartitionBy { hint, exprs, span })
    }

    fn parse_partition_by_no_hint(&mut self) -> Result<PartitionBy> {
        let start = self.expect_reserved(kw!("partition"))?;
        let (exprs, span) = self.parse_by_expression_list(start)?;
        Ok(PartitionBy {
            hint: None,
            exprs,
            span,
        })
    }

    pub(super) fn parse_optional_partition_by(&mut self) -> Result<Option<PartitionBy>> {
        self.parse_at_reserved(kw!("partition"), Self::parse_partition_by)
    }

    pub(super) fn parse_optional_partition_by_no_hint(&mut self) -> Result<Option<PartitionBy>> {
        self.parse_at_reserved(kw!("partition"), Self::parse_partition_by_no_hint)
    }

    fn parse_cluster_by(&mut self) -> Result<ClusterBy> {
        let start = self.expect_unreserved(kw!("cluster"))?;
        let (exprs, span) = self.parse_by_expression_list(start)?;
        Ok(ClusterBy { exprs, span })
    }

    pub(super) fn parse_optional_cluster_by(&mut self) -> Result<Option<ClusterBy>> {
        self.parse_at_unreserved(kw!("cluster"), Self::parse_cluster_by)
    }

    pub(super) fn parse_optional_partition_and_cluster_by(
        &mut self,
    ) -> Result<(Option<PartitionBy>, Option<ClusterBy>)> {
        let partition_by = self.parse_optional_partition_by_no_hint()?;
        let cluster_by = self.parse_optional_cluster_by()?;
        Ok((partition_by, cluster_by))
    }

    fn parse_by_expression_list(&mut self, start: Span) -> Result<(Vec<Expr>, Span)> {
        self.expect_reserved(kw!("by"))?;
        let exprs = self.comma_separated(|p| p.parse_expr(0))?;
        let span = start.to(list_span(&exprs, Expr::span));
        Ok((exprs, span))
    }
}

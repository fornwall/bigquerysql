use super::*;

/// INTERSECT ALL or EXCEPT ALL, in a query or a graph query, which BigQuery rejects once the
/// whole statement resolves, when its query walk reaches the operation.
pub(super) fn all_quantifier(scan: &r::SetOperationScan) -> Result<()> {
    let (all, distinct) = match scan.op_type {
        r::SetOperationType::IntersectAll => ("INTERSECT ALL", "INTERSECT DISTINCT"),
        r::SetOperationType::ExceptAll => ("EXCEPT ALL", "EXCEPT DISTINCT"),
        r::SetOperationType::UnionAll
        | r::SetOperationType::UnionDistinct
        | r::SetOperationType::IntersectDistinct
        | r::SetOperationType::ExceptDistinct => return Ok(()),
    };
    Err(Error::feature_not_enabled(
        None,
        format!("{all} is not supported. Only {distinct} is supported."),
    ))
}

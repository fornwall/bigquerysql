use super::*;
use crate::ascii::AsciiCase as _;
use crate::resolved::visit::Node;
use std::{collections::HashMap, sync::Arc};

pub(super) fn tablesample_method(stmt: &r::Statement, checking: Checking) -> Result<()> {
    let only_reservoir_is_rejected = checking == Checking::ViewBodyOnRead;
    for node in nodes_except_options(r::visit::Node::Statement(stmt)) {
        let Some(r::Scan::Sample(sample)) = node.as_scan() else {
            continue;
        };
        let rejected = if only_reservoir_is_rejected {
            sample.method == "reservoir"
        } else {
            sample.method != "system"
        };
        if rejected {
            return reject(format!(
                "Unsupported sampling method {} for TABLESAMPLE.",
                sample.method.to_upper()
            ));
        }
    }
    Ok(())
}

/// Checks a sample once its input is checked, as BigQuery does.
pub(super) fn tablesample_shape(sample: &r::SampleScan) -> Result<()> {
    if sample.unit != ast::SampleUnit::Percent {
        return reject("Units for SYSTEM sampling must be PERCENT.");
    }
    if sample.repeatable_argument.is_some() {
        return reject("REPEATABLE clause is unsupported.");
    }
    if sample.weight_column.is_some() {
        return reject("WITH WEIGHT is unsupported with TABLESAMPLE.");
    }
    if sampled_table(sample).is_none() {
        return reject("TABLESAMPLE SYSTEM can only be applied directly to base tables.");
    }
    Ok(())
}

/// The table whose rows `sample` takes as they are stored.
fn sampled_table(sample: &r::SampleScan) -> Option<&r::TableScan> {
    let mut scan = &*sample.input_scan;
    loop {
        scan = match scan {
            r::Scan::Table(table) => return Some(table),
            r::Scan::Project(project) if project.exprs.is_empty() => &project.input,
            r::Scan::Sample(sample) => &sample.input_scan,
            r::Scan::With(with) => &with.query,
            _ => return None,
        };
    }
}

/// BigQuery samples a table only in a statement that reads it once, where each reference to a
/// `WITH` entry reads the entry's tables again, and only an `INSERT` does not read its target.
pub(super) fn sampled_table_read_again(stmt: &r::Statement) -> Result<()> {
    let mut entries = HashMap::new();
    let mut read: Vec<&r::TableScan> = Vec::new();
    let mut sampled: Vec<&r::TableScan> = Vec::new();
    let mut stack = vec![Node::Statement(stmt)];
    while let Some(node) = stack.pop() {
        let from = stack.len();
        match node {
            Node::Scan(r::Scan::Table(table)) => read.push(table),
            Node::TableScan(target) if !matches!(stmt, r::Statement::Insert(_)) => {
                read.push(target);
            }
            Node::Scan(r::Scan::Sample(sample)) => sampled.extend(sampled_table(sample)),
            Node::Scan(r::Scan::With(with)) => {
                entries.extend(
                    with.entries
                        .iter()
                        .map(|entry| (entry.name.as_str(), (&entry.subquery, 0))),
                );
                stack.push(Node::Scan(&with.query));
                continue;
            }
            Node::Scan(r::Scan::WithRef(reference)) => {
                // Two readings already repeat every table of the entry.
                if let Some((query, readings)) = entries.get_mut(reference.with_query_name.as_str())
                    && *readings < 2
                {
                    *readings += 1;
                    stack.push(Node::Scan(query));
                }
                continue;
            }
            _ => {}
        }
        push_children_except_options(node, &mut stack);
        stack[from..].reverse();
    }
    let repeated = read.iter().enumerate().find(|(at, scan)| {
        let same_table = |other: &&r::TableScan| Arc::ptr_eq(&other.table, &scan.table);
        sampled.iter().any(same_table) && read[..*at].iter().any(same_table)
    });
    match repeated {
        Some((_, scan)) => sampling_not_supported(&scan.written_path),
        None => Ok(()),
    }
}

pub(super) fn sampling_not_supported<T>(table: &str) -> Result<T> {
    reject(format!(
        "Sampling of table {table} not supported. Possible reasons: (1) sampled table referenced \
         more than once or (2) sampling used inside IN subquery."
    ))
}

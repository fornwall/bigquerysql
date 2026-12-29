use super::*;
use crate::ascii::AsciiCase as _;
use crate::resolved::visit::Node;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// BigQuery checks for this method before the rules on the query.
pub(super) fn reservoir_method(stmt: &r::Statement) -> Result<()> {
    nodes_except_options(Node::Statement(stmt)).try_for_each(|node| match node.as_scan() {
        Some(r::Scan::Sample(sample)) if sample.method == "reservoir" => unsupported_method(sample),
        _ => Ok(()),
    })
}

fn unsupported_method(sample: &r::SampleScan) -> Result<()> {
    Err(invalid!(
        "Unsupported sampling method {} for TABLESAMPLE.",
        sample.method.to_upper()
    ))
}

pub(super) fn sample_clause(sample: &r::SampleScan) -> Result<()> {
    if sample.method != "system" {
        return unsupported_method(sample);
    }
    if sample.unit != ast::SampleUnit::Percent {
        reject!("Units for SYSTEM sampling must be PERCENT.");
    }
    if sample.repeatable_argument.is_some() {
        reject!("REPEATABLE clause is unsupported.");
    }
    if sample.weight_column.is_some() {
        reject!("WITH WEIGHT is unsupported with TABLESAMPLE.");
    }
    Ok(())
}

pub(super) fn sample_of_a_base_table(sample: &r::SampleScan) -> Result<()> {
    if sampled_table(sample).is_none() {
        reject!("TABLESAMPLE SYSTEM can only be applied directly to base tables.");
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
/// It reads the scans level by level, and names the reference that makes a table both sampled
/// and read twice.
pub(super) fn sampled_table_read_again(stmt: &r::Statement) -> Result<()> {
    let mut entries: HashMap<&str, (&r::Scan, usize)> = HashMap::default();
    let mut read: Vec<&r::TableScan> = Vec::new();
    let mut sampled: Vec<&r::TableScan> = Vec::new();
    let mut level = VecDeque::from([Node::Statement(stmt)]);
    let mut children = Vec::new();
    while let Some(mut node) = level.pop_front() {
        while let Node::Scan(r::Scan::Sample(sample)) = node {
            sampled.extend(sampled_table(sample));
            node = Node::Scan(&sample.input_scan);
        }
        match node {
            Node::Scan(r::Scan::With(with)) => {
                entries.extend(
                    with.entries
                        .iter()
                        .map(|entry| (entry.name.as_str(), (&entry.subquery, 0))),
                );
                level.push_back(Node::Scan(&with.query));
                continue;
            }
            Node::Scan(r::Scan::WithRef(reference)) => {
                // Two readings already repeat every table of the entry.
                if let Some((query, readings)) = entries.get_mut(reference.with_query_name.as_str())
                    && *readings < 2
                {
                    *readings += 1;
                    level.push_back(Node::Scan(query));
                }
                continue;
            }
            Node::Scan(r::Scan::Table(table)) => read.push(table),
            Node::TableScan(target) if !matches!(stmt, r::Statement::Insert(_)) => {
                read.push(target);
            }
            _ => {
                push_children_except_options(node, &mut children);
                level.extend(children.drain(..));
                continue;
            }
        }
        let table = read[read.len() - 1];
        let same_table = |other: &&&r::TableScan| Arc::ptr_eq(&other.table, &table.table);
        if read.iter().filter(same_table).count() > 1 && sampled.iter().any(|s| same_table(&s)) {
            return sampling_not_supported(&table.path);
        }
    }
    Ok(())
}

pub(super) fn sampling_not_supported<T>(table: &str) -> Result<T> {
    Err(invalid!(
        "Sampling of table {table} not supported. Possible reasons: (1) sampled table referenced \
         more than once or (2) sampling used inside IN subquery."
    ))
}

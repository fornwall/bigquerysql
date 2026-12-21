use super::visit::NodeMut;
use super::{Scan, TvfArgument};
use crate::spine::{Spine, SpineNode};
use std::fmt;
use std::ops::{Deref, DerefMut};

/// A boxed input scan that derefs to [`Scan`].
///
/// Dropping, cloning and comparing walk long input chains iteratively, so
/// deeply nested queries do not overflow the stack.
#[derive(Clone, PartialEq)]
pub struct ScanSpine(Spine<Scan>);

impl ScanSpine {
    /// Boxes `scan`.
    pub fn new(scan: Scan) -> Self {
        ScanSpine(Spine::new(scan))
    }

    pub(crate) fn into_scan(mut self) -> Scan {
        std::mem::replace(&mut *self.0, Scan::SingleRow)
    }
}

impl Deref for ScanSpine {
    type Target = Scan;

    fn deref(&self) -> &Scan {
        &self.0
    }
}

impl DerefMut for ScanSpine {
    fn deref_mut(&mut self) -> &mut Scan {
        &mut self.0
    }
}

impl fmt::Debug for ScanSpine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Drop for ScanSpine {
    fn drop(&mut self) {
        drop_scans(&mut self.0);
    }
}

/// Drops the scans below `root` in a loop, leaving a single-row scan in place of each.
pub(super) fn drop_scans(root: &mut Scan) {
    let mut scans = Vec::new();
    detach_scans(root, &mut scans);
    while let Some(mut scan) = scans.pop() {
        detach_scans(&mut scan, &mut scans);
    }
}

fn detach_scans(scan: &mut Scan, scans: &mut Vec<Scan>) {
    let mut nodes = Vec::new();
    NodeMut::Scan(scan).children(&mut nodes);
    while let Some(node) = nodes.pop() {
        match node {
            NodeMut::Scan(child) => scans.push(std::mem::replace(child, Scan::SingleRow)),
            node => node.children(&mut nodes),
        }
    }
}

impl Scan {
    /// The input that continues this scan's chain, such as a filter's input or
    /// a join's left input; `None` for a scan that ends one.
    pub fn spine_child(&self) -> Option<&Scan> {
        match self {
            Scan::Array(scan) => scan.input.as_deref(),
            Scan::Sample(scan) => Some(&scan.input_scan),
            Scan::Filter(scan) => Some(&scan.input),
            Scan::Project(scan) => Some(&scan.input),
            Scan::Aggregate(scan) => Some(&scan.input),
            Scan::Pivot(scan) => Some(&scan.input),
            Scan::Unpivot(scan) => Some(&scan.input),
            Scan::Analytic(scan) => Some(&scan.input),
            Scan::MatchRecognize(scan) => Some(&scan.input),
            Scan::OrderBy(scan) => Some(&scan.input),
            Scan::LimitOffset(scan) => Some(&scan.input),
            Scan::Join(scan) => Some(&scan.left),
            Scan::Tvf(scan) => scan
                .argument_list
                .iter()
                .find_map(|argument| match argument {
                    TvfArgument::Relation(relation) => Some(&*relation.scan),
                    _ => None,
                }),
            Scan::SetOperation(scan) => scan.input_item_list.first().map(|item| &*item.scan),
            Scan::SingleRow
            | Scan::Table(_)
            | Scan::RelationArgument(_)
            | Scan::DifferentialPrivacyAggregate(_)
            | Scan::AggregationThresholdAggregate(_)
            | Scan::Recursive(_)
            | Scan::RecursiveRef(_)
            | Scan::With(_)
            | Scan::WithRef(_)
            | Scan::GraphRef(_)
            | Scan::GraphPattern(_)
            | Scan::GraphNode(_)
            | Scan::GraphEdge(_)
            | Scan::GraphPath(_)
            | Scan::GraphLinear(_)
            | Scan::GraphTable(_)
            | Scan::GraphCall(_) => None,
        }
    }
}

impl SpineNode for Scan {
    fn spine_child(&self) -> Option<&Self> {
        Scan::spine_child(self)
    }
}

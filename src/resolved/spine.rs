use super::{Scan, TvfArgument};
use crate::spine::SpineNode;

/// The link to the input that continues a scan's chain, borrowed as `$scan` is.
macro_rules! link {
    ($scan:expr $(, $mut:tt)?) => {
        match $scan {
            Scan::Array(scan) => IntoIterator::into_iter(&$($mut)? scan.input).next(),
            Scan::Sample(scan) => Some(&$($mut)? scan.input_scan),
            Scan::Filter(scan) => Some(&$($mut)? scan.input),
            Scan::Project(scan) => Some(&$($mut)? scan.input),
            Scan::Aggregate(scan) => Some(&$($mut)? scan.input),
            Scan::Pivot(scan) => Some(&$($mut)? scan.input),
            Scan::Unpivot(scan) => Some(&$($mut)? scan.input),
            Scan::Analytic(scan) => Some(&$($mut)? scan.input),
            Scan::MatchRecognize(scan) => Some(&$($mut)? scan.input),
            Scan::OrderBy(scan) => Some(&$($mut)? scan.input),
            Scan::LimitOffset(scan) => Some(&$($mut)? scan.input),
            Scan::Join(scan) => Some(&$($mut)? scan.left),
            Scan::With(scan) => Some(&$($mut)? scan.query),
            Scan::Tvf(scan) => IntoIterator::into_iter(&$($mut)? scan.argument_list)
                .find_map(|argument| match argument {
                    TvfArgument::Relation(relation) => Some(&$($mut)? relation.scan),
                    _ => None,
                }),
            Scan::SetOperation(scan) => IntoIterator::into_iter(&$($mut)? scan.input_item_list)
                .next()
                .map(|item| &$($mut)? item.scan),
            Scan::SingleRow
            | Scan::Table(_)
            | Scan::RelationArgument(_)
            | Scan::DifferentialPrivacyAggregate(_)
            | Scan::AggregationThresholdAggregate(_)
            | Scan::Recursive(_)
            | Scan::RecursiveRef(_)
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
    };
}

impl Scan {
    /// The input that continues this scan's chain, such as a filter's input or
    /// a join's left input; `None` for a scan that ends one.
    pub fn spine_child(&self) -> Option<&Scan> {
        link!(self).map(|link| &**link)
    }
}

impl SpineNode for Scan {
    fn spine_child(&self) -> Option<&Self> {
        Scan::spine_child(self)
    }

    fn take_spine_child(&mut self) -> Option<Self> {
        link!(self, mut).map(|link| std::mem::replace(&mut **link, Scan::SingleRow))
    }
}

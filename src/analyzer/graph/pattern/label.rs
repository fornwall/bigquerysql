use std::collections::BTreeMap;

use crate::ascii::CaseInsensitiveName;
use crate::ast;
use crate::catalog::PropertyGraph;
use crate::error::Result;
use crate::resolved as r;
use crate::types::GraphElementKind;

#[derive(Default)]
pub(super) struct NamedLabels<'a>(BTreeMap<CaseInsensitiveName<'a>, r::GraphLabelExpr>);

impl<'a> NamedLabels<'a> {
    pub(super) fn for_pattern(
        graph: &dyn PropertyGraph,
        pattern: &'a ast::GraphPattern,
    ) -> Result<Self> {
        Self::merge(pattern.paths.iter().map(|path| Self::for_path(graph, path)))
    }

    fn for_path(graph: &dyn PropertyGraph, path: &'a ast::GraphPathPattern) -> Result<Self> {
        Self::merge(path.factors.iter().map(|factor| match factor {
            ast::GraphPathBase::Node(node) => {
                Self::for_element(graph, Some(&node.filler), GraphElementKind::Node)
            }
            ast::GraphPathBase::Edge(edge) => {
                Self::for_element(graph, edge.filler.as_ref(), GraphElementKind::Edge)
            }
            ast::GraphPathBase::Path(path) => Self::for_path(graph, path),
        }))
    }

    fn for_element(
        graph: &dyn PropertyGraph,
        filler: Option<&'a ast::GraphElementPatternFiller>,
        kind: GraphElementKind,
    ) -> Result<Self> {
        let Some(filler) = filler else {
            return Ok(Self::default());
        };
        let Some(name) = &filler.name else {
            return Ok(Self::default());
        };
        let label = super::element::resolve_label_expr(graph, filler.label.as_ref(), kind)?;
        let mut labels = BTreeMap::new();
        labels.insert(CaseInsensitiveName(&name.name), label);
        Ok(Self(labels))
    }

    fn merge(maps: impl Iterator<Item = Result<Self>>) -> Result<Self> {
        let mut labels = BTreeMap::<_, Vec<_>>::new();
        for map in maps {
            for (name, label) in map?.0 {
                labels.entry(name).or_default().push(label);
            }
        }
        // Inserted one by one: collecting re-sorts the already ordered names, and each
        // `FromIterator` instantiation links its own stable sort.
        let mut merged = BTreeMap::new();
        for (name, mut operands) in labels {
            let label = if operands.len() == 1 {
                operands.pop().expect("one label expression")
            } else {
                r::GraphLabelExpr::Nary {
                    op: r::GraphLabelLogicalOp::And,
                    operand_list: operands,
                    parse_location: None,
                }
            };
            merged.insert(name, label);
        }
        Ok(Self(merged))
    }

    pub(super) fn resolve(
        &self,
        graph: &dyn PropertyGraph,
        filler: Option<&ast::GraphElementPatternFiller>,
        kind: GraphElementKind,
    ) -> Result<r::GraphLabelExpr> {
        match filler.and_then(|filler| filler.name.as_ref()) {
            Some(name) => Ok(self
                .0
                .get(&CaseInsensitiveName(&name.name))
                .expect("every named element has a pattern-scoped label expression")
                .clone()),
            None => {
                let label = filler.and_then(|filler| filler.label.as_ref());
                super::element::resolve_label_expr(graph, label, kind)
            }
        }
    }
}

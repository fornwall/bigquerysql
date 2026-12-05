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
        Ok(Self(BTreeMap::from([(
            CaseInsensitiveName(&name.name),
            label,
        )])))
    }

    fn merge(maps: impl Iterator<Item = Result<Self>>) -> Result<Self> {
        let mut labels = BTreeMap::<_, Vec<_>>::new();
        for map in maps {
            for (name, label) in map?.0 {
                labels.entry(name).or_default().push(label);
            }
        }
        Ok(Self(
            labels
                .into_iter()
                .map(|(name, mut operands)| {
                    let label = if operands.len() == 1 {
                        operands.pop().expect("one label expression")
                    } else {
                        r::GraphLabelExpr::Nary {
                            op: r::GraphLabelLogicalOp::And,
                            operand_list: operands,
                            parse_location: None,
                        }
                    };
                    (name, label)
                })
                .collect(),
        ))
    }

    pub(super) fn resolve(
        &self,
        graph: &dyn PropertyGraph,
        name: Option<&ast::Identifier>,
        filter: Option<&ast::GraphLabelFilter>,
        kind: GraphElementKind,
    ) -> Result<r::GraphLabelExpr> {
        match name {
            Some(name) => Ok(self
                .0
                .get(&CaseInsensitiveName(&name.name))
                .expect("every named element has a pattern-scoped label expression")
                .clone()),
            None => super::element::resolve_label_expr(graph, filter, kind),
        }
    }
}

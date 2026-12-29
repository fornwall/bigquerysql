use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::catalog::PropertyGraph;
use crate::error::Result;
use crate::resolved as r;
use crate::types::GraphElementKind;

/// The label expression of each named element: all of those that the elements of its name have,
/// joined path by path.
pub(super) struct NamedLabels<'a>(Vec<(&'a str, r::GraphLabelExpr)>);

impl<'a> NamedLabels<'a> {
    pub(super) fn for_pattern(
        graph: &PropertyGraph,
        pattern: &'a ast::GraphPattern,
    ) -> Result<Self> {
        let mut labels = Vec::new();
        for path in &pattern.paths {
            labels.append(&mut Self::for_path(graph, path)?.0);
        }
        Ok(Self::joined(labels))
    }

    fn for_path(graph: &PropertyGraph, path: &'a ast::GraphPathPattern) -> Result<Self> {
        let mut labels = Vec::new();
        for factor in &path.factors {
            let (filler, kind) = match factor {
                ast::GraphPathBase::Node(node) => (Some(&node.filler), GraphElementKind::Node),
                ast::GraphPathBase::Edge(edge) => (edge.filler.as_ref(), GraphElementKind::Edge),
                ast::GraphPathBase::Path(path) => {
                    labels.append(&mut Self::for_path(graph, path)?.0);
                    continue;
                }
            };
            if let Some(filler) = filler
                && let Some(name) = &filler.name
            {
                let label = super::element::resolve_label_expr(graph, filler.label.as_ref(), kind)?;
                labels.push((name.as_str(), label));
            }
        }
        Ok(Self::joined(labels))
    }

    fn joined(labels: Vec<(&'a str, r::GraphLabelExpr)>) -> Self {
        let mut joined: Vec<(&str, Vec<r::GraphLabelExpr>)> = Vec::new();
        for (name, label) in labels {
            match joined
                .iter_mut()
                .find(|(seen, _)| seen.eq_ignore_case(name))
            {
                Some((_, labels)) => labels.push(label),
                None => joined.push((name, vec![label])),
            }
        }
        let joined = joined.into_iter().map(|(name, mut labels)| {
            let label = if labels.len() == 1 {
                labels.pop().expect("one label expression")
            } else {
                r::GraphLabelExpr::Nary {
                    op: ast::GraphLabelOp::And,
                    operand_list: labels,
                    parse_location: None,
                }
            };
            (name, label)
        });
        Self(joined.collect())
    }

    pub(super) fn resolve(
        &self,
        graph: &PropertyGraph,
        filler: Option<&ast::GraphElementPatternFiller>,
        kind: GraphElementKind,
    ) -> Result<r::GraphLabelExpr> {
        match filler.and_then(|filler| filler.name.as_ref()) {
            Some(name) => {
                let mut labels = self.0.iter();
                let found = labels.find(|(seen, _)| seen.eq_ignore_case(&name.name));
                let (_, label) = found.expect("every named element of the pattern has a label");
                Ok(label.clone())
            }
            None => {
                let label = filler.and_then(|filler| filler.label.as_ref());
                super::element::resolve_label_expr(graph, label, kind)
            }
        }
    }
}

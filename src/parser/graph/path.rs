use crate::ast::*;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::kw;
use crate::lexer::token::TokenKind;
use crate::parser::Parser;

impl Parser<'_> {
    pub(in crate::parser) fn parse_graph_pattern(&mut self) -> Result<GraphPattern> {
        let start = self.span();
        let mut paths = vec![self.parse_graph_path_pattern()?];
        while self.eat(TokenKind::Comma) {
            let hint = self.parse_optional_hint()?;
            let mut path = self.parse_graph_path_pattern()?;
            if let Some(hint) = hint {
                path.span = hint.span.to(path.span);
                path.hint = Some(Box::new(hint));
            }
            paths.push(path);
        }
        let where_clause = self.parse_at(kw::WHERE, Self::parse_where_clause)?;
        Ok(GraphPattern {
            paths,
            where_clause: where_clause.map(Box::new),
            span: start.to(self.prev_span()),
        })
    }

    fn parse_graph_path_pattern(&mut self) -> Result<GraphPathPattern> {
        let start = self.span();
        let has_name = !self.at_graph_search_prefix() && self.at_graph_identifier();
        let path_name = self.parse_if(has_name, |p| {
            let name = p.parse_identifier()?;
            p.expect(TokenKind::Eq)?;
            Ok(name)
        })?;
        let has_search_prefix = self.at_graph_search_prefix();
        let search_prefix = self.parse_if(has_search_prefix, Self::parse_graph_search_prefix)?;
        let path_mode = self.parse_optional_graph_path_mode();
        if self.eat([kw::PATH, kw::PATHS]) && !self.at_graph_path_factor() {
            return Err(self.expected_graph_path_factor());
        }
        let pattern = self.recurse(Self::parse_graph_path_pattern_expr)?;
        if path_name.is_none() && search_prefix.is_none() && path_mode.is_none() {
            return Ok(pattern);
        }
        let mut pattern = if pattern.parenthesized {
            let span = pattern.span;
            GraphPathPattern::over(vec![GraphPathBase::Path(Box::new(pattern))], span)
        } else {
            pattern
        };
        pattern.span = start.to(pattern.span);
        pattern.path_name = path_name;
        pattern.search_prefix = search_prefix.map(Box::new);
        pattern.path_mode = path_mode;
        Ok(pattern)
    }

    fn at_graph_search_prefix(&self) -> bool {
        self.at([kw::ANY, kw::ALL]) || self.at_graph_search_prefix_with_count()
    }

    fn parse_graph_search_prefix(&mut self) -> Result<GraphPathSearchPrefix> {
        use GraphPathSearchPrefixKind as Kind;
        let start = self.span();
        let is_all = self.eat(kw::ALL);
        let is_any = !is_all && self.eat(kw::ANY);
        let selector = self.eat_choice(&[
            (kw::SHORTEST, (Kind::Shortest, Kind::AllShortest)),
            (kw::CHEAPEST, (Kind::Cheapest, Kind::AllCheapest)),
        ]);
        let kind = match selector {
            Some((_, all)) if is_all => all,
            Some((one_or_counted, _)) => one_or_counted,
            None if is_all => Kind::All,
            None => Kind::Any,
        };
        let has_count = if is_any {
            selector.is_none() && self.int_literal_or_parameter_at(0)
        } else {
            !is_all
        };
        let count = self.parse_if(has_count, |p| {
            Ok(GraphPathSearchPrefixCount {
                count: p.parse_int_literal_or_parameter()?,
                span: start.to(p.prev_span()),
            })
        })?;
        Ok(GraphPathSearchPrefix {
            kind,
            count,
            span: start.to(self.prev_span()),
        })
    }

    fn parse_optional_graph_path_mode(&mut self) -> Option<GraphPathMode> {
        let span = self.span();
        let mode = self.eat_choice(&[
            (kw::WALK, GraphPathModeKind::Walk),
            (kw::TRAIL, GraphPathModeKind::Trail),
            (kw::SIMPLE, GraphPathModeKind::Simple),
            (kw::ACYCLIC, GraphPathModeKind::Acyclic),
        ])?;
        Some(GraphPathMode { mode, span })
    }

    fn parse_graph_path_pattern_expr(&mut self) -> Result<GraphPathPattern> {
        let first = self.parse_graph_path_factor()?;
        let mut path = match first {
            GraphPathBase::Path(inner) => *inner,
            factor => {
                let span = factor.span();
                GraphPathPattern::over(vec![factor], span)
            }
        };
        loop {
            let hint = self.parse_optional_hint()?;
            if !self.at_graph_path_factor() {
                if hint.is_some() {
                    return Err(self.expected_graph_path_factor());
                }
                break;
            }
            let mut factor = self.parse_graph_path_factor()?;
            if path.parenthesized {
                let span = path.span;
                path = GraphPathPattern::over(vec![GraphPathBase::Path(Box::new(path))], span);
            }
            if let Some(hint) = hint {
                factor = self.attach_graph_traversal_hint(&mut path, factor, hint)?;
            }
            path.span = path.span.to(factor.span());
            path.factors.push(factor);
        }
        Ok(path)
    }

    fn attach_graph_traversal_hint(
        &self,
        path: &mut GraphPathPattern,
        factor: GraphPathBase,
        hint: Hint,
    ) -> Result<GraphPathBase> {
        let left_edge = match path.factors.last_mut() {
            Some(GraphPathBase::Edge(edge)) => Some(edge),
            _ => None,
        };
        match (factor, left_edge) {
            (GraphPathBase::Edge(_), Some(_)) => Err(self.error_unprefixed(
                hint.span,
                "Hint cannot be used in between two GraphEdgePatterns",
            )),
            (GraphPathBase::Edge(mut edge), None) => {
                edge.span = hint.span.to(edge.span);
                edge.lhs_hint = Some(GraphLhsHint {
                    span: hint.span,
                    hint: Box::new(hint),
                });
                Ok(GraphPathBase::Edge(edge))
            }
            (factor @ (GraphPathBase::Node(_) | GraphPathBase::Path(_)), Some(left_edge)) => {
                left_edge.span.end = hint.span.end;
                left_edge.rhs_hint = Some(GraphRhsHint {
                    span: hint.span,
                    hint: Box::new(hint),
                });
                Ok(factor)
            }
            (GraphPathBase::Path(mut inner), None) => {
                inner.span = hint.span.to(inner.span);
                inner.hint = Some(Box::new(hint));
                Ok(GraphPathBase::Path(inner))
            }
            (node @ GraphPathBase::Node(_), None) => {
                let span = hint.span.to(node.span());
                let mut wrapper = GraphPathPattern::over(vec![node], span);
                wrapper.hint = Some(Box::new(hint));
                Ok(GraphPathBase::Path(Box::new(wrapper)))
            }
        }
    }

    fn at_graph_path_factor(&self) -> bool {
        self.at([
            TokenKind::LParen,
            TokenKind::Minus,
            TokenKind::Lt,
            TokenKind::Arrow,
        ])
    }

    fn expected_graph_path_factor(&self) -> Error {
        self.expected_one_of(&["(", "-", "<", "->"])
    }

    fn parse_graph_path_factor(&mut self) -> Result<GraphPathBase> {
        let factor = match self.kind() {
            TokenKind::LParen => {
                let lparen = self.bump();
                let hint = self.parse_optional_hint()?;
                if self.at_graph_path_pattern_start() {
                    GraphPathBase::Path(Box::new(
                        self.parse_graph_parenthesized_path_pattern(lparen, hint)?,
                    ))
                } else {
                    GraphPathBase::Node(Box::new(self.parse_graph_node_pattern(lparen, hint)?))
                }
            }
            TokenKind::Minus | TokenKind::Lt | TokenKind::Arrow => {
                GraphPathBase::Edge(Box::new(self.parse_graph_edge_pattern()?))
            }
            _ => return Err(self.unexpected()),
        };
        let Some(quantifier) = self.parse_graph_quantifier()? else {
            return Ok(factor);
        };
        let span = factor.span().to(self.prev_span());
        match factor {
            GraphPathBase::Node(node) => {
                Err(self.error_unprefixed(node.span, "Quantifier cannot be used on a node pattern"))
            }
            edge @ GraphPathBase::Edge(_) => {
                let mut wrapper = GraphPathPattern::over(vec![edge], span);
                wrapper.parenthesized = true;
                wrapper.quantifier = Some(Box::new(quantifier));
                Ok(GraphPathBase::Path(Box::new(wrapper)))
            }
            GraphPathBase::Path(mut inner) => {
                inner.span = span;
                inner.quantifier = Some(Box::new(quantifier));
                Ok(GraphPathBase::Path(inner))
            }
        }
    }

    fn parse_graph_quantifier(&mut self) -> Result<Option<Quantifier>> {
        let start = self.span();
        let quantifier = |kind, span| {
            Ok(Some(Quantifier {
                kind,
                is_reluctant: false,
                span,
            }))
        };
        if self.eat(TokenKind::Star) {
            return quantifier(
                QuantifierKind::Symbol {
                    symbol: QuantifierSymbol::Star,
                },
                start,
            );
        }
        if self.eat(TokenKind::Plus) {
            return quantifier(
                QuantifierKind::Symbol {
                    symbol: QuantifierSymbol::Plus,
                },
                start,
            );
        }
        if !self.eat(TokenKind::LBrace) {
            return Ok(None);
        }
        let lower = self.parse_graph_quantifier_bound()?;
        if !self.eat(TokenKind::Comma) {
            let Some(bound) = lower.bound.filter(|_| self.at(TokenKind::RBrace)) else {
                return Err(self.expected(TokenKind::Comma));
            };
            self.bump();
            let span = bound.span_with_parentheses();
            return quantifier(QuantifierKind::Fixed(bound), span);
        }
        let upper = self.parse_graph_quantifier_bound()?;
        let span = start.to(self.expect(TokenKind::RBrace)?);
        quantifier(QuantifierKind::Bounded { lower, upper }, span)
    }

    fn parse_graph_quantifier_bound(&mut self) -> Result<QuantifierBound> {
        if !self.int_literal_or_parameter_at(0) {
            return Ok(QuantifierBound {
                bound: None,
                span: self.empty_span_after_prev(),
            });
        }
        let bound = self.parse_int_literal_or_parameter()?;
        Ok(QuantifierBound {
            span: bound.span_with_parentheses(),
            bound: Some(bound),
        })
    }

    fn at_graph_path_pattern_start(&self) -> bool {
        self.at_graph_path_factor()
            || self.at([
                kw::ACYCLIC,
                kw::ALL,
                kw::ANY,
                kw::PATH,
                kw::PATHS,
                kw::SIMPLE,
                kw::TRAIL,
                kw::WALK,
            ])
            || (self.at_identifier() && self.at_nth(1, TokenKind::Eq))
            || self.at_graph_search_prefix_with_count()
    }

    fn at_graph_search_prefix_with_count(&self) -> bool {
        self.at([kw::SHORTEST, kw::CHEAPEST]) && self.int_literal_or_parameter_at(1)
    }

    fn parse_graph_parenthesized_path_pattern(
        &mut self,
        lparen: Span,
        hint: Option<Hint>,
    ) -> Result<GraphPathPattern> {
        let inner = self.recurse(Self::parse_graph_path_pattern)?;
        let where_clause = self.parse_at(kw::WHERE, Self::parse_where_clause)?;
        let rparen = self.expect(TokenKind::RParen)?;
        if let Some(hint) = hint {
            return Err(self.error_unprefixed(
                hint.span,
                "Hint cannot be used at beginning of path pattern",
            ));
        }
        let span = lparen.to(rparen);
        let mut pattern = if where_clause.is_some() && inner.parenthesized {
            GraphPathPattern::over(vec![GraphPathBase::Path(Box::new(inner))], span)
        } else {
            inner
        };
        pattern.parenthesized = true;
        if where_clause.is_some() {
            pattern.where_clause = where_clause.map(Box::new);
        }
        pattern.span = span;
        Ok(pattern)
    }
}

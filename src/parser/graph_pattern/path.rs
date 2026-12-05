use crate::ast::{
    GraphPathBase, GraphPathMode, GraphPathModeKind, GraphPathPattern, GraphPathSearchPrefix,
    GraphPathSearchPrefixCount, GraphPathSearchPrefixKind, GraphPattern, Hint, Quantifier,
    QuantifierBound, QuantifierKind, QuantifierSymbol,
};
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::{KeywordId, kw};
use crate::lexer::token::TokenKind;
use crate::parser::Parser;
use crate::parser::expected::Expectation;
use crate::parser::expr::IntLiteralContext;

const PATH_PREFIX_WORDS: &[KeywordId] = &[
    kw!("acyclic"),
    kw!("all"),
    kw!("any"),
    kw!("path"),
    kw!("paths"),
    kw!("simple"),
    kw!("trail"),
    kw!("walk"),
];

const PATH_MODE_WORDS: &[(KeywordId, GraphPathModeKind)] = &[
    (kw!("walk"), GraphPathModeKind::Walk),
    (kw!("trail"), GraphPathModeKind::Trail),
    (kw!("simple"), GraphPathModeKind::Simple),
    (kw!("acyclic"), GraphPathModeKind::Acyclic),
];

impl Parser<'_> {
    pub(in crate::parser) fn parse_graph_pattern(&mut self) -> Result<GraphPattern> {
        let start = self.span();
        let mut paths = vec![self.parse_graph_path_pattern()?];
        while self.eat_token(&TokenKind::Comma) {
            let hint = self.parse_optional_hint()?;
            let mut path = self.parse_graph_path_pattern()?;
            if let Some(hint) = hint {
                path.span = hint.span.to(path.span);
                path.hint = Some(Box::new(hint));
            }
            paths.push(path);
        }
        let where_clause = self.parse_at_reserved(kw!("where"), Self::parse_where_clause)?;
        Ok(GraphPattern {
            paths,
            where_clause: where_clause.map(Box::new),
            span: start.to(self.prev_span()),
        })
    }

    fn parse_graph_path_pattern(&mut self) -> Result<GraphPathPattern> {
        let path_name = if !self.at_graph_search_prefix() && self.at_graph_identifier() {
            let name = self.parse_identifier()?;
            self.expect_token(&TokenKind::Eq)?;
            Some(name)
        } else {
            None
        };
        let search_prefix = self.parse_if(
            self.at_graph_search_prefix(),
            Self::parse_graph_search_prefix,
        )?;
        let path_mode = self.parse_optional_graph_path_mode();
        if self.at_word(kw!("path")) || self.at_word(kw!("paths")) {
            self.bump();
            if !self.at_graph_path_factor() {
                return Err(self.expected_graph_path_factor());
            }
        }
        let pattern = self.recurse(Self::parse_graph_path_pattern_expr)?;
        let Some(start) = path_name
            .as_ref()
            .map(|n| n.span)
            .or_else(|| search_prefix.as_ref().map(|p| p.span))
            .or_else(|| path_mode.as_ref().map(|m| m.span))
        else {
            return Ok(pattern);
        };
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
        self.at_word(kw!("any"))
            || self.at_word(kw!("all"))
            || self.graph_search_prefix_with_count_at(0)
    }

    fn parse_graph_search_prefix(&mut self) -> Result<GraphPathSearchPrefix> {
        let is_any = self.at_word(kw!("any"));
        if !is_any && !self.at_word(kw!("all")) {
            let kind = if self.at_word(kw!("shortest")) {
                GraphPathSearchPrefixKind::Shortest
            } else {
                GraphPathSearchPrefixKind::Cheapest
            };
            let start = self.bump();
            return self.finish_counted_graph_search_prefix(start, kind);
        }
        let start = self.bump();
        for (word, any_kind, all_kind) in [
            (
                kw!("shortest"),
                GraphPathSearchPrefixKind::Shortest,
                GraphPathSearchPrefixKind::AllShortest,
            ),
            (
                kw!("cheapest"),
                GraphPathSearchPrefixKind::Cheapest,
                GraphPathSearchPrefixKind::AllCheapest,
            ),
        ] {
            if self.at_word(word) {
                let end = self.bump();
                return Ok(GraphPathSearchPrefix {
                    kind: if is_any { any_kind } else { all_kind },
                    count: None,
                    span: start.to(end),
                });
            }
        }
        if is_any && self.int_literal_or_parameter_at(0) {
            return self.finish_counted_graph_search_prefix(start, GraphPathSearchPrefixKind::Any);
        }
        let kind = if is_any {
            GraphPathSearchPrefixKind::Any
        } else {
            GraphPathSearchPrefixKind::All
        };
        Ok(GraphPathSearchPrefix {
            kind,
            count: None,
            span: start,
        })
    }

    fn finish_counted_graph_search_prefix(
        &mut self,
        start: Span,
        kind: GraphPathSearchPrefixKind,
    ) -> Result<GraphPathSearchPrefix> {
        let count = self.parse_int_literal_or_parameter(IntLiteralContext::Plain)?;
        let span = start.to(self.prev_span());
        Ok(GraphPathSearchPrefix {
            kind,
            count: Some(GraphPathSearchPrefixCount { count, span }),
            span,
        })
    }

    fn parse_optional_graph_path_mode(&mut self) -> Option<GraphPathMode> {
        let (_, mode) = PATH_MODE_WORDS
            .iter()
            .find(|(word, _)| self.at_word(*word))?;
        Some(GraphPathMode {
            mode: *mode,
            span: self.bump(),
        })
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
                edge.lhs_hint = Some(Box::new(hint));
                Ok(GraphPathBase::Edge(edge))
            }
            (factor @ (GraphPathBase::Node(_) | GraphPathBase::Path(_)), Some(left_edge)) => {
                left_edge.span.end = hint.span.end;
                left_edge.rhs_hint = Some(Box::new(hint));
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
        matches!(
            self.kind(),
            TokenKind::LParen | TokenKind::Minus | TokenKind::Lt | TokenKind::Arrow
        )
    }

    fn expected_graph_path_factor(&self) -> Error {
        self.expected_one_of(&[
            Expectation::Token("("),
            Expectation::Token("-"),
            Expectation::Token("<"),
            Expectation::Token("->"),
        ])
    }

    fn parse_graph_path_factor(&mut self) -> Result<GraphPathBase> {
        let factor = match self.kind() {
            TokenKind::LParen => {
                let lparen = self.bump();
                let hint = self.parse_optional_hint()?;
                if self.graph_path_pattern_starts_at(0) {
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
        self.finish_graph_path_factor(factor)
    }

    fn finish_graph_path_factor(&mut self, factor: GraphPathBase) -> Result<GraphPathBase> {
        if !self.at_graph_quantifier() {
            return Ok(factor);
        }
        let quantifier = self.parse_graph_quantifier()?;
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

    fn at_graph_quantifier(&self) -> bool {
        matches!(
            self.kind(),
            TokenKind::LBrace | TokenKind::Star | TokenKind::Plus
        )
    }

    fn parse_graph_quantifier(&mut self) -> Result<Quantifier> {
        let symbol = match self.kind() {
            TokenKind::Star => Some(QuantifierSymbol::Star),
            TokenKind::Plus => Some(QuantifierSymbol::Plus),
            _ => None,
        };
        if let Some(symbol) = symbol {
            return Ok(Quantifier {
                kind: QuantifierKind::Symbol(symbol),
                is_reluctant: false,
                span: self.bump(),
            });
        }
        let lbrace = self.expect_token(&TokenKind::LBrace)?;
        let lower = self.parse_graph_quantifier_bound()?;
        if !self.eat_token(&TokenKind::Comma) {
            let Some(bound) = lower.bound.filter(|_| self.at_token(&TokenKind::RBrace)) else {
                return Err(self.expected_one_of(&[Expectation::Token(",")]));
            };
            let span = bound.span();
            self.bump();
            return Ok(Quantifier {
                kind: QuantifierKind::Fixed(bound),
                is_reluctant: false,
                span,
            });
        }
        let upper = self.parse_graph_quantifier_bound()?;
        let rbrace = self.expect_token(&TokenKind::RBrace)?;
        Ok(Quantifier {
            kind: QuantifierKind::Bounded { lower, upper },
            is_reluctant: false,
            span: lbrace.to(rbrace),
        })
    }

    fn parse_graph_quantifier_bound(&mut self) -> Result<QuantifierBound> {
        if !self.at_int_literal_or_parameter() {
            return Ok(QuantifierBound {
                bound: None,
                span: self.empty_span_after_prev(),
            });
        }
        let bound = self.parse_int_literal_or_parameter(IntLiteralContext::Plain)?;
        Ok(QuantifierBound {
            span: bound.span(),
            bound: Some(bound),
        })
    }

    fn graph_path_pattern_starts_at(&self, offset: usize) -> bool {
        let prefix_word = || PATH_PREFIX_WORDS.iter().any(|&w| self.peek_word(offset, w));
        match self.peek_kind(offset) {
            Some(TokenKind::LParen | TokenKind::Minus | TokenKind::Lt | TokenKind::Arrow) => true,
            Some(TokenKind::Identifier { .. }) => {
                prefix_word()
                    || self.peek_token(offset + 1, &TokenKind::Eq)
                    || self.graph_search_prefix_with_count_at(offset)
            }
            Some(TokenKind::Keyword(_)) => prefix_word(),
            _ => false,
        }
    }

    fn graph_search_prefix_with_count_at(&self, offset: usize) -> bool {
        (self.peek_unreserved(offset, kw!("shortest"))
            || self.peek_unreserved(offset, kw!("cheapest")))
            && self.int_literal_or_parameter_at(offset + 1)
    }

    fn parse_graph_parenthesized_path_pattern(
        &mut self,
        lparen: Span,
        hint: Option<Hint>,
    ) -> Result<GraphPathPattern> {
        let inner = self.recurse(Self::parse_graph_path_pattern)?;
        let where_clause = self.parse_at_reserved(kw!("where"), Self::parse_where_clause)?;
        let rparen = self.expect_token(&TokenKind::RParen)?;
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

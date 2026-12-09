use crate::analyzer::Analyzer;
use crate::ascii::AsciiCase as _;
use crate::error::{Error, Result, Span};
use crate::options::QueryParameters;
use crate::resolved as r;
use crate::types::Type;

pub(super) enum Reference<'a> {
    Named(&'a str),
    Positional(u32),
}

impl Analyzer<'_> {
    fn undeclared_untyped_parameter(&self, binding: r::ParameterBinding, span: Span) -> r::Expr {
        self.undeclared.record_untyped(&binding, span);
        r::Expr::Parameter {
            binding,
            ty: Type::Int64,
            declaration: r::ParameterDeclaration::UndeclaredUntyped(span),
        }
    }

    pub(super) fn resolve_parameter(
        &self,
        reference: Reference<'_>,
        span: Span,
    ) -> Result<r::Expr> {
        if let Some(body) = self.enclosure.parameterless_body
            && !self.enclosure.query_snapshot
        {
            return Err(Error::parameter_not_allowed(
                Some(span),
                body.query_parameter_error(),
            ));
        }
        let binding = match reference {
            Reference::Named(name) => r::ParameterBinding::Name(name.to_lower()),
            Reference::Positional(position) => r::ParameterBinding::Position(position),
        };
        let ty = match (self.analyze_options.query_parameters(), &reference) {
            (
                QueryParameters::Named(declared) | QueryParameters::UndeclaredNamed(declared),
                Reference::Named(name),
            ) => match declared.get(name).cloned() {
                Some(ty) => ty,
                None if self.analyze_options.query_parameters().allows_undeclared()
                    && !self.enclosure.query_snapshot =>
                {
                    return Ok(self.undeclared_untyped_parameter(binding, span));
                }
                None => {
                    return Err(Error::parameter_not_found(
                        Some(span),
                        format!("Query parameter '{name}' not found"),
                    ));
                }
            },
            (QueryParameters::UndeclaredPositional, Reference::Positional(_))
                if !self.enclosure.query_snapshot =>
            {
                return Ok(self.undeclared_untyped_parameter(binding, span));
            }
            (
                QueryParameters::Named(_)
                | QueryParameters::UndeclaredNamed(_)
                | QueryParameters::UndeclaredPositional,
                Reference::Positional(_),
            ) => {
                return Err(Error::parameter_not_allowed(
                    Some(span),
                    "Positional parameters are not supported",
                ));
            }
            (QueryParameters::Positional(declared), Reference::Positional(position)) => position
                .checked_sub(1)
                .and_then(|index| declared.get(index as usize))
                .cloned()
                .ok_or_else(|| {
                    Error::parameter_not_found(
                        Some(span),
                        format!(
                            "Query parameter number {position} is not defined ({} provided)",
                            declared.len()
                        ),
                    )
                })?,
            (
                QueryParameters::Positional(_) | QueryParameters::UndeclaredPositional,
                Reference::Named(_),
            ) => {
                return Err(Error::parameter_not_allowed(
                    Some(span),
                    "Named parameters are not supported",
                ));
            }
            (QueryParameters::None, _) => {
                return Err(Error::parameter_not_allowed(
                    Some(span),
                    "Parameters are not supported",
                ));
            }
        };

        Ok(r::Expr::Parameter {
            binding,
            ty,
            declaration: r::ParameterDeclaration::Declared,
        })
    }
}

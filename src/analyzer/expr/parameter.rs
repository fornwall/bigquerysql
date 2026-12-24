use crate::analyzer::{Analyzer, POSITIONAL_PARAMETERS};
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::options::QueryParameters;
use crate::resolved::{self as r, ParameterBinding};
use crate::types::Type;

impl Analyzer<'_> {
    /// Resolves a parameter, whose name `binding` holds as the query writes it.
    pub(super) fn resolve_parameter(
        &self,
        mut binding: ParameterBinding,
        span: Span,
    ) -> Result<r::Expr> {
        let not_allowed = |message| Err(invalid!(span, "{message}"));
        let not_found = |message| {
            Err(Error::analysis_of(
                AnalysisKind::ParameterNotFound,
                span,
                message,
            ))
        };
        let before_analysis = self.enclosing.evaluated_before_analysis;
        if let Some(message) = self.enclosing.query_parameter_error
            && !before_analysis
        {
            return not_allowed(message);
        }
        let parameters = self.analyze_options.query_parameters();
        let infers_types = parameters.allows_undeclared() && !before_analysis;
        let declared = match (parameters, &binding) {
            (QueryParameters::None, _) => return not_allowed("Parameters are not supported"),
            (
                QueryParameters::Named(declared) | QueryParameters::UndeclaredNamed(declared),
                ParameterBinding::Name(name),
            ) => match declared.get(name) {
                None if !infers_types => {
                    return not_found(format!("Query parameter '{name}' not found"));
                }
                ty => ty,
            },
            (QueryParameters::Positional(declared), ParameterBinding::Position(position)) => {
                match declared.get((*position as usize).wrapping_sub(1)) {
                    None => {
                        return not_found(format!(
                            "Query parameter number {position} is not defined ({} provided)",
                            declared.len()
                        ));
                    }
                    ty => ty,
                }
            }
            (QueryParameters::UndeclaredPositional, ParameterBinding::Position(_))
                if infers_types =>
            {
                None
            }
            (_, ParameterBinding::Position(_)) => {
                return not_allowed(POSITIONAL_PARAMETERS);
            }
            (_, ParameterBinding::Name(_)) => {
                return not_allowed("Named parameters are not supported");
            }
        };
        if let ParameterBinding::Name(name) = &mut binding {
            name.make_ascii_lowercase();
        }
        let (ty, declaration) = if let Some(ty) = declared {
            (ty.clone(), r::ParameterDeclaration::Declared)
        } else {
            self.undeclared.record_untyped(&binding, span);
            let declaration = r::ParameterDeclaration::UndeclaredUntyped(span);
            (Type::Int64, declaration)
        };
        Ok(r::Expr::Parameter {
            binding,
            ty,
            declaration,
        })
    }
}

use crate::analyzer::{Analyzer, POSITIONAL_PARAMETERS};
use crate::ascii::AsciiCase as _;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::resolved::{self as r, ParameterBinding};
use crate::types::Type;

impl Analyzer<'_> {
    /// Resolves a parameter, whose name `written` holds as the query writes it.
    pub(super) fn resolve_parameter(
        &self,
        written: ParameterBinding,
        span: Span,
    ) -> Result<r::Expr> {
        let before_analysis = self.enclosing.evaluated_before_analysis;
        if let Some(message) = self.enclosing.query_parameter_error
            && !before_analysis
        {
            reject!(span, "{message}");
        }
        let parameters = &self.analyze_options.query_parameters;
        let infers_types = parameters.are_undeclared && !before_analysis;
        let binding = match &written {
            ParameterBinding::Name(_) if parameters.are_positional => {
                reject!(span, "Named parameters are not supported")
            }
            ParameterBinding::Position(_)
                if !parameters.are_positional || (parameters.are_undeclared && before_analysis) =>
            {
                reject!(span, "{POSITIONAL_PARAMETERS}")
            }
            ParameterBinding::Name(name) => ParameterBinding::Name(name.to_lower()),
            ParameterBinding::Position(position) => ParameterBinding::Position(*position),
        };
        let (ty, declaration) = if let Some(declared) = parameters.get(&binding) {
            (declared.ty.clone(), r::ParameterDeclaration::Declared)
        } else if infers_types {
            self.undeclared.record_untyped(&binding, span);
            let declaration = r::ParameterDeclaration::UndeclaredUntyped(span);
            (Type::Int64, declaration)
        } else {
            let message = match written {
                ParameterBinding::Name(name) => format!("Query parameter '{name}' not found"),
                ParameterBinding::Position(position) => format!(
                    "Query parameter number {position} is not defined ({} provided)",
                    parameters.len()
                ),
            };
            let kind = AnalysisKind::ParameterNotFound;
            return Err(Error::analysis_of(kind, span, message));
        };
        Ok(r::Expr::Parameter {
            binding,
            ty,
            declaration,
        })
    }
}

use super::{Analyzer, folded_constant};
use crate::ast;
use crate::ast::visit::Node;
use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::option_setting::{constant_value_set_before_analysis, failed_to_set};
use crate::bigquery::resource::{KmsKeyNameScope, validate_kms_key_name};
use crate::bigquery::tables_before_analysis::{
    failed_to_set_location, invalid_location, location_read_before_analysis,
    unrecognized_location_name,
};
use crate::catalog::Catalog;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::options::AnalyzeOptions;
use crate::resolved as r;

/// Evaluates `entries`, the `kms_key_name` options BigQuery reads from `stmt` before analysis,
/// through the catalog's request option hook.
pub(crate) fn evaluate_kms_keys(
    stmt: &ast::Statement,
    entries: Vec<&ast::OptionsEntry>,
    src: &str,
    catalog: &dyn Catalog,
    analyze_options: &AnalyzeOptions,
) -> Result<Vec<r::Value>> {
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let option_options = catalog.request_option_time_zone().map_or_else(
        || analyze_options.clone(),
        |zone| analyze_options.clone().with_default_time_zone(zone),
    );
    entries
        .into_iter()
        .map(|entry| {
            let mut analyzer = Analyzer::new(catalog, src, Node::Statement(stmt), &option_options);
            let option = analyzer
                .resolve_request_option(entry, OptionTarget::Table)
                .map_err(|error| error.with_source(src))?;
            match crate::catalog::evaluated_request_option(catalog, &option)? {
                value @ (r::Value::String(_) | r::Value::Null) => Ok(value),
                _ => Err(Error::catalog_failure(
                    None,
                    "Request option evaluator returned a non-STRING kms_key_name",
                )),
            }
        })
        .collect()
}

impl Analyzer<'_> {
    pub(super) fn resolve_request_option(
        &mut self,
        entry: &ast::OptionsEntry,
        target: OptionTarget,
    ) -> Result<r::ResolvedOption> {
        let option = self
            .resolve_evaluated_option(entry, target)
            .map_err(|error| request_option_rejection(error, entry, self.analyze_options))?;
        constant_value_set_before_analysis(&option, target)?;
        Ok(option)
    }
}

fn request_option_rejection(
    mut error: Error,
    entry: &ast::OptionsEntry,
    analyze_options: &AnalyzeOptions,
) -> Error {
    if error.analysis_kind() == Some(AnalysisKind::ParameterNotFound)
        && let crate::QueryParameters::Positional(declared) = analyze_options.query_parameters()
    {
        let mut missing = None;
        let mut provided = 0;
        for node in Node::Expr(&entry.value).descendants() {
            if let Some(ast::Expr::PositionalParameter {
                position,
                span: parameter_span,
            }) = node.as_expr()
            {
                if Some(*parameter_span) == error.span() {
                    missing = Some(position);
                }
                if *position as usize <= declared.len() {
                    provided = provided.max(*position);
                }
            }
        }
        if let Some(position) = missing {
            *error.message_mut() =
                format!("Query parameter number {position} is not defined ({provided} provided)");
        }
    }
    let failed_to_set_the_option = format!("; {}", failed_to_set(&entry.name.name));
    if error.analysis_kind().is_some() && !error.message().contains(&failed_to_set_the_option) {
        error.message_mut().push_str(&failed_to_set_the_option);
    }
    error
}

pub(crate) fn validate_kms_keys(values: &[r::Value]) -> Result<()> {
    let Some(r::Value::String(name)) = values.last() else {
        return Ok(());
    };
    if name.is_empty() {
        return Ok(());
    }
    validate_kms_key_name(name, KmsKeyNameScope::Table)
        .map_err(|sentence| Error::invalid_option_value(None, sentence))?;
    Err(Error::unsupported(
        "a well-formed Cloud KMS key name on CREATE TABLE AS SELECT: BigQuery next checks the \
         key's location against the dataset's and then looks the key up in Cloud KMS",
    ))
}

pub(crate) fn read_location_before_analysis(
    stmt: &ast::Statement,
    src: &str,
    catalog: &dyn Catalog,
    analyze_options: &AnalyzeOptions,
) -> Result<()> {
    let Some((entry, target)) = location_read_before_analysis(stmt) else {
        return Ok(());
    };
    if let ast::Expr::Path(path) = &entry.value {
        return Err(Error::name_not_found(
            Some(entry.value.span()),
            unrecognized_location_name(&path.names[0].name),
        )
        .with_source(src));
    }
    let mut analyzer = Analyzer::new(catalog, src, Node::Statement(stmt), analyze_options);
    let option = analyzer
        .resolve_evaluated_option(entry, target)
        .map_err(|error| match error.analysis_kind() {
            Some(AnalysisKind::NameNotFound) => {
                Error::name_not_found(error.span(), failed_to_set_location(error.message()))
            }
            _ => error,
        })
        .map_err(|e| e.with_source(src))?;
    constant_value_set_before_analysis(&option, target)?;
    let Some(value) = folded_constant(&option.value) else {
        return Err(Error::unsupported(
            "a location BigQuery evaluates before it analyzes the statement, written as an \
             expression this analyzer cannot fold",
        ));
    };
    match &*value {
        r::Value::String(text) if crate::service::location::canonical_location(text).is_none() => {
            Err(Error::product_restriction(
                Some(Span::new(stmt.span.start, stmt.span.start)),
                invalid_location(text),
            )
            .with_source(src))
        }
        _ => Ok(()),
    }
}

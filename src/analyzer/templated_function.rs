use crate::ascii::EqIgnoreCase as _;
use std::sync::Arc;

use super::ddl::function::FunctionArgument;
use super::types::{add_cast_or_convert_literal, implicitly_coerces_to};
use super::{Analyzer, functions};
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::function::{Function, UserDefinedFunction};
use crate::resolved as r;
use crate::{
    catalog::{UserDefinedArgumentInfo, UserDefinedArgumentType, UserDefinedFunctionSignature},
    function::ArgumentCardinality,
};

/// The SQL function templates an analyzer resolves through.
#[derive(Default)]
pub(super) struct TemplatedFunctions<'a> {
    /// Name paths of the templates whose bodies are being resolved, outermost first.
    resolving: Vec<Vec<String>>,
    /// The default project of the template body this analyzer resolves.
    pub(super) default_project: Option<&'a str>,
    /// The bodies specialized so far, one per template and argument types.
    specializations: Vec<TemplatedSpecialization>,
}

struct TemplatedSpecialization {
    template: Arc<dyn UserDefinedFunction>,
    signature: UserDefinedFunctionSignature,
    function: Arc<dyn UserDefinedFunction>,
}

impl Analyzer<'_> {
    pub(super) fn resolve_templated_function_call(
        &mut self,
        function: Arc<dyn UserDefinedFunction>,
        name: &str,
        args: Vec<r::Expr>,
        written: &[Option<functions::WrittenName<'_>>],
        argument_spans: &[Span],
        span: Span,
    ) -> Result<r::Expr> {
        let template = function
            .templated_body()
            .expect("the caller selected a SQL template");
        let parameters = &template.signature.arguments;
        let mismatch = |reason: String| {
            let by_name = written.iter().any(Option::is_some);
            let signature = parameters
                .iter()
                .map(|argument| {
                    let ty = match &argument.ty {
                        r::ScalarFunctionSignatureType::Concrete(ty) => ty.short_type_name(),
                        r::ScalarFunctionSignatureType::AnyType => "ANY".to_owned(),
                    };
                    if by_name {
                        format!("[{}=>]{ty}", argument.name)
                    } else {
                        ty
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            Error::no_matching_signature(
                Some(span),
                format!(
                    "{}\n  Signature: {name}({signature})\n    {reason}",
                    functions::message::no_matching_user_defined_call(
                        "function", name, &args, written
                    )
                ),
            )
        };
        let slot_names: Vec<_> = parameters
            .iter()
            .map(|parameter| Some(parameter.name.as_str()))
            .collect();
        if let Some(undeclared) = written
            .iter()
            .flatten()
            .find(|entry| functions::slot_of_declared_name(&slot_names, entry.name).is_none())
        {
            return Err(mismatch(functions::does_not_exist_in_signature(
                undeclared.name,
            )));
        }
        if written.len() < parameters.len() {
            return Err(mismatch(functions::requires_at_least(
                parameters.len(),
                written.len(),
                "",
            )));
        }
        if written.len() > parameters.len() {
            return Err(mismatch(functions::accepts_at_most(
                parameters.len(),
                written.len(),
                "",
            )));
        }
        if functions::misplaced_argument(written).is_some() {
            return Err(Error::unsupported(
                "repeated or misplaced named arguments to a templated SQL function",
            ));
        }
        let written_at = functions::bind_to_slot_names(written, &slot_names).map_err(mismatch)?;
        let mut coerced = Vec::with_capacity(args.len());
        let mut body_arguments = Vec::with_capacity(args.len());
        let mut signature_arguments = Vec::with_capacity(args.len());
        for (index, (parameter, at)) in parameters
            .iter()
            .zip(written_at.iter().copied())
            .enumerate()
        {
            let argument = &args[at];
            let argument = match &parameter.ty {
                r::ScalarFunctionSignatureType::AnyType => argument.clone(),
                r::ScalarFunctionSignatureType::Concrete(ty) => {
                    if !implicitly_coerces_to(argument, ty)? {
                        return Err(mismatch(functions::at_argument(
                            written[at].map(|name| name.name),
                            index,
                            &functions::unable_to_coerce(
                                &argument.ty().short_type_name(),
                                &ty.short_type_name(),
                            ),
                        )));
                    }
                    add_cast_or_convert_literal(argument.clone(), ty, self.fold_env(), None)?
                }
            };
            body_arguments.push(FunctionArgument {
                name: parameter.name.clone(),
                kind: r::ProcedureArgumentKind::Scalar(argument.ty().clone()),
                mode: r::ProcedureArgumentMode::In,
                argument_kind: r::ArgumentKind::Scalar,
            });
            signature_arguments.push(UserDefinedArgumentInfo {
                name: Some(parameter.name.clone()),
                ty: UserDefinedArgumentType::Concrete(argument.ty().clone()),
                cardinality: ArgumentCardinality::Required,
                is_not_aggregate: false,
            });
            coerced.push(argument);
        }
        for ((argument, parameter), at) in coerced.iter().zip(parameters).zip(written_at) {
            functions::reject_sql_argument_annotations(
                argument,
                Some(&parameter.name),
                written[at].map_or(argument_spans[at], |name| name.span),
            )?;
        }
        if self.templated_functions.resolving.iter().any(|path| {
            path.len() == function.name_path().len()
                && path
                    .iter()
                    .zip(function.name_path())
                    .all(|(a, b)| a.eq_ignore_case(b))
        }) {
            return Err(Error::invalid_clause(
                Some(span),
                format!(
                    "The function Templated_SQL_Function:{name} is recursive\nInvalid function {name}"
                ),
            ));
        }
        let specializations = &self.templated_functions.specializations;
        let known = specializations.iter().position(|known| {
            Arc::ptr_eq(&known.template, &function)
                && known.signature.arguments == signature_arguments
        });
        let known = match known {
            Some(known) => known,
            None => {
                let specialization = self.specialize_template(
                    Arc::clone(&function),
                    name,
                    span,
                    &body_arguments,
                    signature_arguments,
                )?;
                let specializations = &mut self.templated_functions.specializations;
                specializations.push(specialization);
                specializations.len() - 1
            }
        };
        let known = &self.templated_functions.specializations[known];
        let signature = r::CallSignature::of(
            coerced
                .iter()
                .zip(parameters)
                .map(|(argument, parameter)| {
                    r::SignatureArgument::required(argument.ty().clone())
                        .named_owned(Some(parameter.name.clone()))
                })
                .collect(),
            &coerced,
        );
        Ok(r::Expr::FunctionCall {
            hint_list: Vec::new(),
            function: Function::UserDefined(Arc::clone(&known.function)),
            written_alias: r::WrittenAlias::Canonical,
            signature,
            args: coerced,
            ty: known.signature.result_type.clone(),
            error_mode: r::ErrorMode::DefaultErrorMode,
            collation_list: Default::default(),
        })
    }

    fn specialize_template(
        &mut self,
        function: Arc<dyn UserDefinedFunction>,
        name: &str,
        span: Span,
        body_arguments: &[FunctionArgument],
        arguments: Vec<UserDefinedArgumentInfo>,
    ) -> Result<TemplatedSpecialization> {
        let template = function
            .templated_body()
            .expect("the caller selected a SQL template");
        let mut analyzer = Analyzer::new(
            self.catalog,
            template.source,
            crate::ast::visit::Node::Expr(template.expression),
            self.analyze_options,
        );
        analyzer.defers_body = true;
        analyzer.templated_functions.default_project = template.default_project;
        if template.default_project.is_none() {
            let callers = &mut analyzer.prefetch.callers;
            callers.clone_from(&self.prefetch.callers);
            callers.extend(self.prefetch.root);
        }
        analyzer.prefetch.root = Some(crate::ast::visit::Node::Expr(template.expression));
        analyzer.recursion = self.recursion.clone();
        analyzer.column_ids.0 = self.column_ids.0;
        let resolving = &mut analyzer.templated_functions.resolving;
        resolving.clone_from(&self.templated_functions.resolving);
        resolving.push(function.name_path().to_vec());
        let body = analyzer
            .resolve_function_body_expression(body_arguments, template.expression)
            .map_err(|error| {
                if error.is_unsupported()
                    || matches!(
                        error.analysis_kind(),
                        Some(AnalysisKind::TableNotFound | AnalysisKind::CatalogFailure)
                    ) && error.object_path().is_some()
                {
                    return error;
                }
                Error::invalid_clause(
                    Some(span),
                    format!(
                        "Invalid function {name}\n{}\nAnalysis of function \
                         Templated_SQL_Function:{name} failed",
                        nested_function_failure(error.message())
                    ),
                )
            })?;
        for node in r::visit::Node::Expr(&body).descendants() {
            match node {
                r::visit::Node::Expr(r::Expr::Constant { constant, .. })
                    if constant.is_script_variable() =>
                {
                    return Err(Error::product_restriction(
                        None,
                        format!(
                            "Invalid reference to script variable {}; in templated function {name}",
                            constant.name_path().last().expect("a constant has a name")
                        ),
                    ));
                }
                r::visit::Node::Expr(r::Expr::SystemVariable { name_path, .. }) => {
                    return Err(Error::product_restriction(
                        None,
                        format!(
                            "Invalid reference to system variable @@{}; in templated function {name}",
                            name_path.join(".")
                        ),
                    ));
                }
                _ => {}
            }
        }
        if body.value_collation().is_specified() {
            return Err(Error::invalid_clause_argument(
                Some(span),
                format!(
                    "Invalid function {name}\nCollation {} in return type of user-defined function body is not allowed",
                    functions::collation_debug(&body.value_collation()),
                ),
            ));
        }
        let body = match &template.signature.result {
            r::ScalarFunctionSignatureType::AnyType => body,
            r::ScalarFunctionSignatureType::Concrete(ty) => analyzer
                .coerce_to_declared_return_type(body, ty, None)
                .map_err(|error| {
                    Error::analysis_of(
                        AnalysisKind::TypeMismatch,
                        Some(span),
                        format!(
                            "Invalid function {name}\nAnalysis of function \
                             Templated_SQL_Function:{name} failed:\n{}",
                            error.message()
                        ),
                    )
                })?,
        };
        self.column_ids.0 = analyzer.column_ids.0;
        let signature = UserDefinedFunctionSignature {
            arguments,
            result_type: body.ty().clone(),
        };
        let specialized = function.specialize_sql_body(signature.clone(), body)?;
        Ok(TemplatedSpecialization {
            template: function,
            signature,
            function: specialized,
        })
    }
}

fn nested_function_failure(message: &str) -> std::borrow::Cow<'_, str> {
    match message.split_once('\n') {
        Some((invalid, failure))
            if invalid.starts_with("Invalid function ")
                && failure.rsplit('\n').next().is_some_and(|last| {
                    last.starts_with("Analysis of function Templated_SQL_Function:")
                }) =>
        {
            format!("{failure}\n{invalid}").into()
        }
        _ => message.into(),
    }
}

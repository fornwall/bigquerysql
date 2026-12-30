//! The rules of `CREATE FUNCTION` and `CREATE TABLE FUNCTION`.

use super::labels::string_pairs;
use super::*;
use crate::ascii::{NameSet, has_identifier_spelling};
use crate::bigquery::nesting_depth::routine_error;
use crate::bigquery::option_setting::unevaluated_option;
use crate::bigquery::routine_language::{
    JAVASCRIPT, PYTHON, REMOTE, SQL, unsupported_aggregate_language, unsupported_language,
};
use crate::catalog::{Column, TableValuedFunctionArgumentKind};

/// What BigQuery rejects of a temporary function before it reads the stored bodies that the
/// function uses.
pub(super) fn temporary_function(function: &r::CreateFunctionStmt) -> Result<()> {
    if !function.is_temp {
        return Ok(());
    }
    let options = &function.option_list;
    reject_if(
        first_option(options, &LANGUAGE_OPTIONS).map(|name| format!("Unknown option: {name}")),
    )?;
    let name = function.name_path.join(".");
    if !name.is_empty() && !has_identifier_spelling(&name) {
        reject!(
            "Unsupported characters in temp function name \"{name}\". Supported characters are \
             (a-z|A-Z|0-9|_)"
        );
    }
    Ok(())
}

/// The language of a temporary or aggregate function, which BigQuery checks before its options.
pub(super) fn temporary_or_aggregate_language(function: &r::CreateFunctionStmt) -> Result<()> {
    let language = function.language.as_str();
    if language == SQL || language == JAVASCRIPT {
        return Ok(());
    }
    if !function.is_temp {
        let error = || unsupported_aggregate_language(language);
        return reject_if(function.is_aggregate.then(error));
    }
    if language == REMOTE {
        return Ok(());
    }
    let message = if language != PYTHON {
        "Only 'js' or 'python' is supported as the 'language' for CREATE [TEMP] FUNCTION."
            .to_string()
    } else if function.is_aggregate {
        unsupported_aggregate_language(PYTHON)
    } else {
        "CREATE TEMP FUNCTION with language \"python\" is not supported".to_string()
    };
    Err(Error::analysis(
        AnalysisKind::ScriptStepRestriction,
        message,
    ))
}

pub(super) fn stored_scalar_language(function: &r::CreateFunctionStmt) -> Result<()> {
    let language = function.language.as_str();
    if function.is_temp
        || function.is_aggregate
        || [SQL, JAVASCRIPT, PYTHON, REMOTE].contains(&language)
    {
        return Ok(());
    }
    reject!("{}", unsupported_language(language))
}

/// A stored SQL function takes no determinism specifier, and a stored JavaScript function only
/// `DETERMINISTIC` or `NOT DETERMINISTIC`.
pub(super) fn stored_function_determinism(function: &r::CreateFunctionStmt) -> Result<()> {
    use ast::DeterminismLevel as D;
    match function.determinism_level {
        D::Unspecified => Ok(()),
        _ if function.language == SQL => {
            reject!("determinism specifier is not available for SQL UDFs")
        }
        _ if function.language == PYTHON => {
            reject!("determinism specifier is not enabled for python UDFs")
        }
        D::Immutable | D::Stable | D::Volatile if function.language == JAVASCRIPT => {
            reject!("Only DETERMINISTIC/NOT DETERMINISTIC are supported determinism specifiers.")
        }
        D::Deterministic | D::NotDeterministic | D::Immutable | D::Stable | D::Volatile => Ok(()),
    }
}

pub(super) fn templated_aggregate_argument(function: &r::CreateFunctionStmt) -> Result<()> {
    let mut arguments = function.signature.arguments.iter();
    if !function.is_aggregate || !arguments.any(|argument| argument.ty.is_none()) {
        return Ok(());
    }
    if function.is_temp {
        reject!("User defined aggregate function does not support template argument");
    }
    reject!("ANY TYPE arguments are not supported for aggregate functions")
}

/// The options of a function that are neither `NULL` nor an empty array, each with its value, or
/// `None` if that is an expression which the catalog did not evaluate.
pub(super) struct GivenOptions<'o>(pub(super) Vec<(&'static str, Option<Cow<'o, r::Value>>)>);

impl GivenOptions<'_> {
    fn value(&self, name: &str) -> Option<Option<&r::Value>> {
        let mut options = self.0.iter();
        let (_, value) = options.find(|(given, _)| *given == name)?;
        Some(value.as_deref())
    }

    /// Rejects the option `name` with `message` if it is given.
    fn refuse(&self, name: &str, message: impl FnOnce() -> String) -> Result<()> {
        match self.value(name) {
            None => Ok(()),
            Some(Some(_)) => reject!("{}", message()),
            Some(None) => Err(unevaluated_option()),
        }
    }
}

/// Checks the option `name`, whose value is not `NULL` but may not have been evaluated.
pub(super) fn option_value(language: &str, name: &str, is_evaluated: bool) -> Result<()> {
    match name {
        "library" if language != SQL => Ok(()),
        "library" | "data_governance_type" | "engine" if !is_evaluated => Err(unevaluated_option()),
        "library" => reject!("Invalid library option for language SQL"),
        _ => Ok(()),
    }
}

/// The options that only a function in a language other than SQL and JavaScript takes, in the
/// order in which BigQuery reads them.
const LANGUAGE_OPTIONS: [&str; 6] = [
    "entry_point",
    "runtime_version",
    "packages",
    "container_memory",
    "container_cpu",
    "container_request_concurrency",
];

/// The first of `names` that `options` hold.
fn first_option<'n>(options: &[r::ResolvedOption], names: &[&'n str]) -> Option<&'n str> {
    names.iter().copied().find(|name| has_option(options, name))
}

/// The options that a stored function needs or may not have because of its language, which
/// BigQuery checks after the value of each option.
pub(super) fn language_options(language: &str, options: &GivenOptions<'_>) -> Result<()> {
    let refuse_all = |names: &[&str], language: &str| {
        names.iter().try_for_each(|name| {
            options.refuse(name, || {
                format!("Invalid {name} option for language {language}")
            })
        })
    };
    match language {
        PYTHON => python_options(options)?,
        REMOTE => {
            let language = "LANGUAGE_UNSPECIFIED";
            refuse_all(&["library"], language)?;
            refuse_all(&LANGUAGE_OPTIONS, language)?;
            if options.value("endpoint").is_none() {
                reject!("\"endpoint\" function OPTIONS is required for remote functions");
            }
            return repeated_context_key(options);
        }
        _ => {
            refuse_all(&LANGUAGE_OPTIONS, language)?;
            options.refuse("max_batching_rows", || {
                "\"max_batching_rows\" function OPTIONS is allowed only for remote or python \
                 functions"
                    .to_string()
            })?;
        }
    }
    ["endpoint", "user_defined_context"]
        .iter()
        .try_for_each(|name| {
            options.refuse(name, || {
                format!("\"{name}\" function OPTIONS is allowed only for remote functions")
            })
        })
}

fn repeated_context_key(options: &GivenOptions<'_>) -> Result<()> {
    let Some(Some(context)) = options.value("user_defined_context") else {
        return Ok(());
    };
    let mut keys = Vec::new();
    for (key, _) in string_pairs(context) {
        if keys.contains(&key) {
            reject!("\"user_defined_context\" function OPTIONS has a duplicate key \"{key}\"");
        }
        keys.push(key);
    }
    Ok(())
}

pub(super) fn remote_connection(function: &r::CreateFunctionStmt) -> Result<()> {
    if function.language == REMOTE && function.connection.is_none() {
        reject!("remote functions require \"with connection\" clause to be present");
    }
    Ok(())
}

fn python_options(options: &GivenOptions<'_>) -> Result<()> {
    let is_empty =
        |value: Option<&r::Value>| matches!(value, Some(r::Value::String(text)) if text.is_empty());
    if options.value("entry_point").is_none_or(is_empty) {
        reject!("Non empty \"entry_point\" function OPTIONS is required for python functions");
    }
    match options.value("runtime_version") {
        None => reject!("\"runtime_version\" function OPTIONS is required for python functions"),
        Some(Some(r::Value::String(version))) if version != "python-3.11" => reject!(
            "\"runtime_version\" function OPTIONS has unsupported value \"{version}\" for python \
             functions. Supported values are: \"python-3.11\""
        ),
        Some(_) => {}
    }
    let libraries = match options.value("library").flatten() {
        Some(r::Value::Array(libraries)) => libraries.as_slice(),
        Some(library) => std::slice::from_ref(library),
        None => &[],
    };
    let mut paths = libraries.iter().filter_map(|library| match library {
        r::Value::String(path) => Some(path),
        _ => None,
    });
    reject_if(paths.find(|path| !path.ends_with(".py")).map(|path| {
        format!(
            "Invalid library: \"{path}\". Expected format is \
             'gs://<bucket_name>/<optional_path>/<library>.py'"
        )
    }))
}

/// What BigQuery asks of a function that its options declare a custom masking routine.
pub(super) fn data_masking(
    function: &r::CreateFunctionStmt,
    options: &GivenOptions<'_>,
) -> Result<()> {
    if options.value("data_governance_type").is_none() {
        return Ok(());
    }
    let arguments = &function.signature.arguments;
    let result = &function.signature.result;
    let problem = match arguments.first().map(|argument| &argument.ty) {
        _ if function.is_aggregate => "Aggregate function is unsupported",
        _ if function.language != SQL => "Language must be SQL",
        _ if arguments.len() > 1 => "At most 1 argument is allowed",
        _ if !function.has_explicit_return_type => "Return type must be explicitly set",
        Some(None) => "Templated arguments (ANY TYPE, ANY STRUCT, ANY ARRAY, etc) is not allowed",
        Some(Some(Type::Struct(_))) => "STRUCT type input is unsupported",
        Some(input) if input != result => "Input and output argument type must be the same",
        _ => {
            let body = function.function_expression.as_ref();
            let mut nodes = body.into_iter().flat_map(r::Expr::descendants);
            match nodes.find_map(|node| unsupported_when_masking(node.as_expr()?)) {
                Some(problem) => return masking_error(&problem),
                None => return Ok(()),
            }
        }
    };
    masking_error(problem)
}

fn masking_error(problem: &str) -> Result<()> {
    reject!("{problem} for function with DATA_MASKING data governance type")
}

fn unsupported_when_masking(expr: &r::Expr) -> Option<String> {
    let function = match expr {
        r::Expr::SubqueryExpr(_) | r::Expr::WithExpr(_) => {
            return Some("Subquery is unsupported".to_string());
        }
        r::Expr::FunctionCall { function, .. } => function,
        _ => return None,
    };
    let name = match function {
        Function::Builtin(
            B::Concat
            | B::CurrentDate
            | B::CurrentDatetime
            | B::CurrentTime
            | B::CurrentTimestamp
            | B::FarmFingerprint
            | B::FromBase32
            | B::FromBase64
            | B::FromHex
            | B::GenerateUuid
            | B::InternalAnd
            | B::InternalCaseNoValue
            | B::InternalCaseWithValue
            | B::InternalConcatOp
            | B::InternalEqual
            | B::InternalGreater
            | B::InternalGreaterOrEqual
            | B::InternalIn
            | B::InternalIsFalse
            | B::InternalIsNull
            | B::InternalIsTrue
            | B::InternalLess
            | B::InternalLessOrEqual
            | B::InternalNot
            | B::InternalNotEqual
            | B::InternalOr
            | B::Length
            | B::Lower
            | B::Lpad
            | B::Ltrim
            | B::Md5
            | B::RegexpExtract
            | B::RegexpReplace
            | B::Replace
            | B::Rpad
            | B::Rtrim
            | B::Sha1
            | B::Sha256
            | B::Sha512
            | B::StartsWith
            | B::Substr
            | B::ToBase32
            | B::ToBase64
            | B::ToHex
            | B::Trim
            | B::Upper,
        ) => return None,
        Function::Builtin(builtin) => builtin.sql_name(),
        Function::UserDefined(_) => function.name().into_owned(),
    };
    Some(format!("Function call '{name}' is unsupported"))
}

/// An argument or result of a function in Python that has no counterpart there.
pub(super) fn python_types(function: &r::CreateFunctionStmt) -> Result<()> {
    if function.language != PYTHON || function.is_aggregate {
        return Ok(());
    }
    for argument in &function.signature.arguments {
        let Some(ty) = &argument.ty else {
            reject!("PYTHON function has unsupported ANY TYPE argument");
        };
        if let Some(ty) = unsupported_in_python(ty) {
            reject!("PYTHON function contains unsupported argument type: TYPE_{ty}");
        }
    }
    let result = function.signature.result.as_ref();
    let unsupported = result.and_then(unsupported_in_python);
    reject_if(
        unsupported
            .map(|ty| format!("PYTHON function contains unsupported return type: TYPE_{ty}")),
    )
}

fn unsupported_in_python(ty: &Type) -> Option<&'static str> {
    match ty {
        Type::Geography => Some("GEOGRAPHY"),
        Type::Interval => Some("INTERVAL"),
        Type::Json => Some("JSON"),
        Type::Range(_) => Some("RANGE"),
        Type::Array(element) => unsupported_in_python(element).map(|_| "ARRAY"),
        Type::Struct(fields) => fields
            .iter()
            .find_map(|field| unsupported_in_python(&field.ty)),
        _ => None,
    }
}

pub(super) fn empty_body(function: &r::CreateFunctionStmt) -> Result<()> {
    let has_body = ![SQL, REMOTE].contains(&function.language.as_str());
    if has_body && !function.is_aggregate && function.code.is_empty() {
        reject!("Empty definition body");
    }
    Ok(())
}

/// The language of a stored table function, then a column that its query returns twice.
pub(super) fn table_function_query(function: &r::CreateTableFunctionStmt) -> Result<()> {
    if function.language != SQL {
        reject!("{}", unsupported_language(&function.language));
    }
    if let Some(columns) = &function.signature.result
        && function.query.is_some()
    {
        let mut seen = NameSet::default();
        let repeated = columns.iter().find(|column| !seen.insert(&column.name));
        reject_if(repeated.map(|column| {
            let name = &column.name;
            format!("Table valued function has a duplicate column: {name}")
        }))?;
    }
    Ok(())
}

/// A `TABLE<...>` that the signature declares needs a name for each of its columns, and distinct
/// ones when compared with case.
pub(super) fn declared_table_columns(function: &r::CreateTableFunctionStmt) -> Result<()> {
    for argument in &function.signature.arguments {
        if let TableValuedFunctionArgumentKind::RelationWithSchema(columns) = &argument.kind {
            unnamed_or_repeated_column(columns)?;
        }
    }
    match &function.signature.result {
        Some(columns) if function.has_explicit_return_schema => unnamed_or_repeated_column(columns),
        _ => Ok(()),
    }
}

fn unnamed_or_repeated_column(columns: &[Column]) -> Result<()> {
    let mut seen = crate::hash::HashSet::default();
    for column in columns {
        let name = &*column.name;
        if name.is_empty() {
            reject!("TABLE column name cannot be empty");
        }
        if !seen.insert(name) {
            reject!("TABLE has multiple columns named \"{name}\"");
        }
    }
    Ok(())
}

pub(super) fn function_depth(function: &r::CreateFunctionStmt) -> Result<()> {
    let signature = &function.signature;
    for argument in &signature.arguments {
        reject_if_too_deep("argument", argument.ty.as_ref())?;
    }
    let result = signature.result.as_ref();
    reject_if_too_deep(
        "return",
        result.filter(|_| function.has_explicit_return_type),
    )
}

pub(super) fn table_function_depth(function: &r::CreateTableFunctionStmt) -> Result<()> {
    let signature = &function.signature;
    for argument in &signature.arguments {
        match &argument.kind {
            TableValuedFunctionArgumentKind::Scalar(ty) => reject_if_too_deep("argument", ty)?,
            TableValuedFunctionArgumentKind::RelationWithSchema(columns) => {
                for column in columns {
                    reject_if_too_deep("argument", &column.ty)?;
                }
            }
            _ => {}
        }
    }
    if let Some(columns) = &signature.result
        && function.has_explicit_return_schema
    {
        for column in columns {
            reject_if_too_deep("return table", &column.ty)?;
        }
    }
    Ok(())
}

fn reject_if_too_deep<'t>(part: &str, ty: impl Into<Option<&'t Type>>) -> Result<()> {
    reject_value_if(ty.into().and_then(|ty| routine_error(part, ty)))
}

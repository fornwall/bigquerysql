use crate::ascii::AsciiCase as _;
use crate::catalog::UserDefinedFunction;
use crate::encoding::temporal::{ZoneOffsetForm, parse_zone_offset};
use crate::hash::HashMap;
use crate::resolved::{ParameterBinding, Value};
use crate::script::variables::Variables;
use crate::types::Type;
use std::sync::Arc;

/// The settings analysis takes besides the SQL and the catalog: query parameters, the default
/// time zone, and the context the statement runs in.
///
/// The default declares no query parameters, uses UTC as the default time zone, as BigQuery
/// does, and analyzes a statement that runs on its own, outside a script or session.
///
/// ```
/// use bigquerysql::{AnalyzeOptions, QueryParameters, SimpleCatalog, Type, analyze_with};
///
/// let options = AnalyzeOptions {
///     query_parameters: QueryParameters::named([("min_total", Type::Numeric)]),
///     ..AnalyzeOptions::default()
/// };
/// let analysis = analyze_with("SELECT @min_total * 2 AS doubled", &SimpleCatalog::new(), &options)?;
/// assert_eq!(analysis.output_columns().unwrap()[0].column.ty, Type::Numeric);
/// # Ok::<(), bigquerysql::Error>(())
/// ```
#[derive(Debug, Clone, Default)]
pub struct AnalyzeOptions {
    /// The query parameters a statement may reference.
    pub query_parameters: QueryParameters,
    /// The time zone that constant conversions between `TIMESTAMP` and civil time use when the SQL
    /// names none, as BigQuery's `@@time_zone` does.
    pub default_time_zone: TimeZone,
    /// The UTC offsets of named time zones such as `America/Los_Angeles`, since the crate has no
    /// time zone database.
    ///
    /// Analysis folds constant conversions between `TIMESTAMP` and civil time, such as
    /// `CAST('2024-01-01 12:00:00' AS TIMESTAMP)`. In UTC or a fixed offset it needs nothing more;
    /// in a named zone, without these offsets, the conversion fails with an
    /// [`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported) error.
    pub time_zone_offsets: Option<Arc<dyn TimeZoneOffsets>>,
    /// The script variables that the statement can read, which the first name of a path that names no
    /// column may be.
    pub variables: Variables,
    /// The functions that the script has created with `CREATE TEMP FUNCTION`, which a call finds
    /// before those of the catalog.
    pub temporary_functions: Vec<Arc<dyn UserDefinedFunction>>,
    /// Whether the statement runs in a multi-statement script or in a session, where
    /// `CREATE TEMP TABLE` and `CREATE TEMP FUNCTION` are allowed.
    pub in_script_or_session: bool,
    /// Whether the script of the statement has a temporary function and runs outside of a session.
    /// BigQuery then creates neither a view nor a function that stays, whether it calls the
    /// temporary one or not.
    pub follows_temporary_function: bool,
    /// Whether the statement is in the body of a procedure that is created in strict mode. BigQuery
    /// does not check the body of a procedure that such a statement creates.
    pub in_procedure_body: bool,
    /// Whether the statement is the stored definition of a view, function or property graph that
    /// another statement reads or calls, rather than a statement that creates one.
    ///
    /// BigQuery leaves some rules for the query of a `CREATE VIEW` and the body of a
    /// `CREATE FUNCTION` or `CREATE TABLE FUNCTION` until the object is read. For a stored
    /// definition, analysis applies them all and offers the views and functions that it uses to
    /// [`Catalog::read_stored_body`](crate::Catalog::read_stored_body). An edge of a property graph
    /// may then have keys of other types than its nodes' keys, as when a table has changed since; it
    /// connects no nodes.
    pub is_stored_definition: bool,
}

impl AnalyzeOptions {
    pub(crate) fn temporary_function(&self, name: &str) -> Option<&Arc<dyn UserDefinedFunction>> {
        let mut functions = self.temporary_functions.iter();
        functions
            .find(|function| matches!(&function.name_path[..], [it] if it.eq_ignore_case(name)))
    }
}

/// A time zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimeZone {
    /// A fixed offset, in seconds east of UTC.
    Fixed(i32),
    /// A zone of a time zone database, such as `America/Los_Angeles`, whose offsets a
    /// [`TimeZoneOffsets`] supplies.
    Named(String),
}

impl Default for TimeZone {
    fn default() -> Self {
        TimeZone::UTC
    }
}

impl TimeZone {
    /// UTC, the default.
    pub const UTC: TimeZone = TimeZone::Fixed(0);

    /// Reads a time zone as BigQuery writes one: `UTC`, a fixed offset such as `+05:30`,
    /// `-8` or `UTC+05`, or any other nonempty text as a zone name, which is not checked
    /// against a time zone database. `None` for empty text or an offset beyond ±14 hours.
    ///
    /// ```
    /// use bigquerysql::TimeZone;
    ///
    /// assert_eq!(TimeZone::parse("+05:30"), Some(TimeZone::Fixed(19_800)));
    /// let stockholm = TimeZone::Named("Europe/Stockholm".to_owned());
    /// assert_eq!(TimeZone::parse("Europe/Stockholm"), Some(stockholm));
    /// assert_eq!(TimeZone::parse("+15:00"), None);
    /// ```
    pub fn parse(text: &str) -> Option<TimeZone> {
        match parse_zone_offset(text) {
            _ if text.is_empty() => None,
            ZoneOffsetForm::OutOfRange => None,
            ZoneOffsetForm::Offset(seconds) => Some(TimeZone::Fixed(seconds)),
            ZoneOffsetForm::NotAnOffset if text == "UTC" => Some(TimeZone::UTC),
            ZoneOffsetForm::NotAnOffset => Some(TimeZone::Named(text.to_owned())),
        }
    }
}

/// The UTC offsets of named time zones, from a time zone database the caller provides; see
/// [`AnalyzeOptions::time_zone_offsets`].
pub trait TimeZoneOffsets: std::fmt::Debug + Send + Sync {
    /// The offset of `zone` at an instant, given in seconds since the Unix epoch: in seconds east
    /// of UTC, or `None` if no zone has the name.
    fn offset_at_instant(&self, zone: &str, seconds_since_epoch: i64) -> Option<i32>;

    /// The offset of `zone` at a civil time, given in seconds since `1970-01-01 00:00:00`
    /// civil time. For a civil time a transition skips or repeats, the offset in effect
    /// before the transition.
    fn pre_transition_offset_at_civil_second(
        &self,
        zone: &str,
        civil_seconds_since_epoch: i64,
    ) -> Option<i32>;
}

/// The query parameters a statement may reference, `@name` or `?`.
///
/// BigQuery requires a request's parameters to be either all named or all positional, each
/// with a type. When the types are not known up front, analysis can infer them from how the
/// statement uses each parameter, and report them through
/// [`Analysis::undeclared_parameters`](crate::Analysis::undeclared_parameters). The default is
/// named, without any.
///
/// ```
/// use bigquerysql::{
///     AnalyzeOptions, QueryParameters, SimpleCatalog, Type, UndeclaredParameter, analyze_with,
/// };
///
/// let options = AnalyzeOptions {
///     query_parameters: QueryParameters::undeclared_named(),
///     ..AnalyzeOptions::default()
/// };
/// let sql = "SELECT @Label || '!' AS shout, @flag AND TRUE AS flagged";
/// let analysis = analyze_with(sql, &SimpleCatalog::new(), &options)?;
/// let inferred = |name: &str, ty| UndeclaredParameter { name: Some(name.to_owned()), ty };
/// assert_eq!(
///     analysis.undeclared_parameters(),
///     [inferred("flag", Type::Bool), inferred("label", Type::String)]
/// );
/// # Ok::<(), bigquerysql::Error>(())
/// ```
#[derive(Debug, Clone, Default)]
pub struct QueryParameters {
    pub(crate) are_positional: bool,
    pub(crate) are_undeclared: bool,
    /// By name in lower case, or by position.
    declared: HashMap<ParameterBinding, QueryParameter>,
}

/// A declared query parameter.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryParameter {
    /// The parameter's type.
    pub ty: Type,
    /// The parameter's value, for the few checks that depend on it, such as those of the count
    /// `IS_FIRST` takes and of the key arguments of the `KEYS` keyset functions.
    pub value: Option<Value>,
}

impl From<Type> for QueryParameter {
    fn from(ty: Type) -> Self {
        QueryParameter { ty, value: None }
    }
}

impl QueryParameters {
    /// Parameters written `@name`, which BigQuery compares ignoring ASCII case; of names that
    /// differ only in it, the last one's parameter is kept.
    pub fn named<N: Into<String>, P: Into<QueryParameter>>(
        parameters: impl IntoIterator<Item = (N, P)>,
    ) -> Self {
        let by_name = |(name, parameter): (N, P)| {
            let name = name.into().to_lower();
            (ParameterBinding::Name(name), parameter.into())
        };
        QueryParameters {
            declared: parameters.into_iter().map(by_name).collect(),
            ..QueryParameters::default()
        }
    }

    /// Parameters written `?`, in the order of their placeholders.
    pub fn positional<P: Into<QueryParameter>>(parameters: impl IntoIterator<Item = P>) -> Self {
        let by_position = |(position, parameter): (u32, P)| {
            (ParameterBinding::Position(position), parameter.into())
        };
        QueryParameters {
            are_positional: true,
            declared: (1..).zip(parameters).map(by_position).collect(),
            ..QueryParameters::default()
        }
    }

    /// Any parameters written `@name`, whose types are inferred.
    pub fn undeclared_named() -> Self {
        QueryParameters {
            are_undeclared: true,
            ..QueryParameters::default()
        }
    }

    /// Any parameters written `?`, whose types are inferred.
    pub fn undeclared_positional() -> Self {
        QueryParameters {
            are_positional: true,
            ..QueryParameters::undeclared_named()
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.declared.len()
    }

    /// The parameter that `binding` names, in lower case.
    pub(crate) fn get(&self, binding: &ParameterBinding) -> Option<&QueryParameter> {
        self.declared.get(binding)
    }

    /// The value of the parameter that `binding` names, in lower case, if it is known.
    pub(crate) fn value(&self, binding: &ParameterBinding) -> Option<&Value> {
        self.get(binding)?.value.as_ref()
    }
}

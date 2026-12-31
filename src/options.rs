use crate::ascii::AsciiCase as _;
use crate::catalog::UserDefinedFunction;
use crate::encoding::temporal::{ZoneOffsetForm, parse_zone_offset};
use crate::hash::HashMap;
use crate::resolved::{ParameterBinding, Value};
use crate::script::variables::Variables;
use crate::types::Type;
use std::sync::Arc;

/// The settings of an analysis, by default of a statement outside a script, without parameters.
#[derive(Debug, Clone, Default)]
pub struct AnalyzeOptions {
    /// The query parameters a statement may reference.
    pub query_parameters: QueryParameters,
    /// The time zone of constant conversions where the SQL names none, as `@@time_zone`.
    pub default_time_zone: TimeZone,
    /// The UTC offsets of named time zones, without which converting a constant in such a zone is
    /// unsupported: the crate has no time zone database.
    pub time_zone_offsets: Option<Arc<dyn TimeZoneOffsets>>,
    /// The script variables that a path which names no column may start with.
    pub variables: Variables,
    /// The functions made by `CREATE TEMP FUNCTION`, found before those of the catalog.
    pub temporary_functions: Vec<Arc<dyn UserDefinedFunction>>,
    /// Whether the statement runs in a script or session, where it may create temporary objects.
    pub in_script_or_session: bool,
    /// Whether the script has a temporary function and runs outside of a session. BigQuery then
    /// creates neither a view nor a function that stays, whether or not it calls the temporary one.
    pub follows_temporary_function: bool,
    /// Whether the statement is in the body of a procedure that is created in strict mode.
    pub in_procedure_body: bool,
    /// Whether the statement is the stored definition of an object that another statement reads.
    /// Analysis then applies the rules that BigQuery leaves until then, and offers the views and
    /// functions in it to [`Catalog::read_stored_body`](crate::Catalog::read_stored_body). An edge
    /// of a property graph may have keys of other types than its nodes' keys, as when a table has
    /// changed since; it connects none.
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
    /// A zone such as `America/Los_Angeles`, whose offsets a [`TimeZoneOffsets`] supplies.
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

    /// Reads `UTC`, a fixed offset such as `+05:30`, `-8` or `UTC+05`, or a zone name, which is not
    /// checked. `None` for empty text or an offset beyond ±14 hours.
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

/// The UTC offsets of named time zones, from a database that the caller provides.
pub trait TimeZoneOffsets: std::fmt::Debug + Send + Sync {
    /// The offset of `zone` in seconds east of UTC at an instant; `None` if no zone has the name.
    fn offset_at_instant(&self, zone: &str, seconds_since_epoch: i64) -> Option<i32>;

    /// The offset of `zone` at a civil time, given in seconds since `1970-01-01 00:00:00`: that
    /// before the transition for a time that one skips or repeats.
    fn pre_transition_offset_at_civil_second(
        &self,
        zone: &str,
        civil_seconds_since_epoch: i64,
    ) -> Option<i32>;
}

/// The query parameters a statement may reference, all `@name` or all `?`. Analysis can infer the
/// types of [undeclared ones](crate::Analysis::undeclared_parameters). The default is named,
/// without any.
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
    /// The parameter's value, for the few checks that depend on it.
    pub value: Option<Value>,
}

impl From<Type> for QueryParameter {
    fn from(ty: Type) -> Self {
        QueryParameter { ty, value: None }
    }
}

impl QueryParameters {
    /// Parameters written `@name`, ignoring ASCII case; of names that are the same so, the last is
    /// kept.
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

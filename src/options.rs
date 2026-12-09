use crate::ascii::AsciiCase as _;
use crate::encoding::temporal::{ZoneOffsetForm, parse_zone_offset};
use crate::resolved::{ParameterBinding, Value};
use crate::types::Type;
use std::collections::BTreeMap;
use std::sync::Arc;

/// The settings analysis takes besides the SQL and the catalog: query parameters, the default
/// time zone, and the context the statement runs in.
///
/// The default declares no query parameters, uses UTC as the default time zone, as BigQuery
/// does, and analyzes a statement that runs on its own, outside a script or session. Each
/// `with_*` method returns the options with one setting changed.
///
/// ```
/// use bigquerysql::{AnalyzeOptions, QueryParameters, SimpleCatalog, Type, analyze_with};
///
/// let options = AnalyzeOptions::default()
///     .with_query_parameters(QueryParameters::named([("min_total", Type::Numeric)]));
/// let analysis = analyze_with("SELECT @min_total * 2 AS doubled", &SimpleCatalog::new(), &options)?;
/// assert_eq!(analysis.output_columns().unwrap()[0].column.ty, Type::Numeric);
/// # Ok::<(), bigquerysql::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct AnalyzeOptions {
    parameters: QueryParameters,
    parameter_values: Option<Arc<BTreeMap<ParameterBinding, Value>>>,
    default_time_zone: TimeZone,
    time_zone_offsets: Option<Arc<dyn TimeZoneOffsets>>,
    temporary_table_holder: TemporaryTableHolder,
    stored_bodies: StoredBodies,
    reads_a_stored_property_graph: bool,
    deferred_procedure_options: bool,
}

/// Which checks analysis applies to the query of a `CREATE VIEW` and the body of a
/// `CREATE FUNCTION` or `CREATE TABLE FUNCTION`: those BigQuery applies when it creates the
/// object, or those it applies each time a statement reads the view or calls the function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoredBodies {
    /// Analyze the statement as BigQuery does when it creates the object: the rules BigQuery
    /// leaves until the view is read or the function is called are not applied to the body,
    /// and the views and functions the body uses are not offered to
    /// [`Catalog::read_stored_body`](crate::Catalog::read_stored_body). This is the default.
    AsCreated,
    /// Analyze the stored statement as BigQuery does when a statement reads the view or calls
    /// the function: every rule applies to the body, and the views and functions it uses are
    /// offered to [`Catalog::read_stored_body`](crate::Catalog::read_stored_body).
    AsRead,
}

/// Whether the statement runs where temporary tables can live: in a multi-statement script or
/// in a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemporaryTableHolder {
    /// The statement runs in a multi-statement script or a session, so
    /// `CREATE TEMP TABLE` is allowed.
    ScriptOrSession,
    /// The statement runs alone, outside a script or a session, so `CREATE TEMP TABLE` is
    /// rejected. This is the default.
    None,
}

impl Default for AnalyzeOptions {
    fn default() -> Self {
        AnalyzeOptions {
            parameters: QueryParameters::default(),
            parameter_values: None,
            default_time_zone: TimeZone::utc(),
            time_zone_offsets: None,
            temporary_table_holder: TemporaryTableHolder::None,
            stored_bodies: StoredBodies::AsCreated,
            reads_a_stored_property_graph: false,
            deferred_procedure_options: false,
        }
    }
}

impl AnalyzeOptions {
    /// Sets whether analysis of a `CREATE PROCEDURE` statement leaves the checks of its
    /// `OPTIONS` out, for the caller to apply later with
    /// [`service::validate_procedure_options`](crate::service::validate_procedure_options).
    ///
    /// BigQuery checks a procedure's options when it runs the `CREATE PROCEDURE` statement,
    /// after it has checked the statements of the procedure's body, so an error in the body is
    /// reported ahead of an error in the options. Analysis does not resolve the body's
    /// statements; a program that does, such as an emulator, defers the option checks with
    /// this setting, checks the body, and then validates the options, to report the same
    /// error BigQuery would. Off by default.
    #[must_use]
    pub fn with_deferred_procedure_options(mut self, deferred: bool) -> Self {
        self.deferred_procedure_options = deferred;
        self
    }

    pub(crate) fn deferred_procedure_options(&self) -> bool {
        self.deferred_procedure_options
    }

    /// Sets which query parameters a statement may reference and their types.
    #[must_use]
    pub fn with_query_parameters(mut self, parameters: QueryParameters) -> Self {
        self.parameters = parameters;
        self
    }

    /// The query parameters a statement may reference and their types.
    pub fn query_parameters(&self) -> &QueryParameters {
        &self.parameters
    }

    /// Supplies the values of query parameters, for the few checks that depend on an argument's
    /// value rather than its type, such as the count `IS_FIRST` takes and the key arguments of
    /// the `KEYS` keyset functions. Names are matched ignoring ASCII case.
    ///
    /// This does not declare the parameters; declare them with
    /// [`with_query_parameters`](Self::with_query_parameters).
    #[must_use]
    pub fn with_query_parameter_values(
        mut self,
        values: impl IntoIterator<Item = (ParameterBinding, Value)>,
    ) -> Self {
        let values = values
            .into_iter()
            .map(|(mut binding, value)| {
                match &mut binding {
                    ParameterBinding::Name(name) => name.make_ascii_lowercase(),
                    ParameterBinding::Position(_) => {}
                }
                (binding, value)
            })
            .collect::<BTreeMap<_, _>>();
        self.parameter_values = (!values.is_empty()).then(|| Arc::new(values));
        self
    }

    /// Looks up a supplied value; named bindings must already be ASCII lowercase.
    pub(crate) fn query_parameter_value(&self, binding: &ParameterBinding) -> Option<&Value> {
        self.parameter_values.as_ref()?.get(binding)
    }

    /// Sets the time zone that constant conversions between `TIMESTAMP` and civil time use when
    /// the SQL names none, as BigQuery's `@@time_zone` does.
    #[must_use]
    pub fn with_default_time_zone(mut self, zone: TimeZone) -> Self {
        self.default_time_zone = zone;
        self
    }

    /// The default time zone; UTC unless set.
    pub fn default_time_zone(&self) -> &TimeZone {
        &self.default_time_zone
    }

    /// Supplies the UTC offsets of named time zones such as `America/Los_Angeles`, since the
    /// crate has no time zone database.
    ///
    /// Analysis folds constant conversions between `TIMESTAMP` and civil time, such as
    /// `CAST('2024-01-01 12:00:00' AS TIMESTAMP)`. In UTC or a fixed offset it needs nothing
    /// more; in a named zone, without these offsets, the conversion fails with an
    /// [`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported) error.
    #[must_use]
    pub fn with_time_zone_offsets(mut self, offsets: Arc<dyn TimeZoneOffsets>) -> Self {
        self.time_zone_offsets = Some(offsets);
        self
    }

    /// Returns the caller-provided named-zone lookup, if configured.
    pub(crate) fn time_zone_offsets(&self) -> Option<&dyn TimeZoneOffsets> {
        self.time_zone_offsets.as_deref()
    }

    /// Sets whether the statement runs in a script or session, where `CREATE TEMP TABLE` is
    /// allowed. The default is a statement that runs on its own.
    #[must_use]
    pub fn with_temporary_table_holder(mut self, holder: TemporaryTableHolder) -> Self {
        self.temporary_table_holder = holder;
        self
    }

    /// Returns the configured temporary-table context.
    pub(crate) fn temporary_table_holder(&self) -> TemporaryTableHolder {
        self.temporary_table_holder
    }

    /// Sets whether a `CREATE VIEW`, `CREATE FUNCTION` or `CREATE TABLE FUNCTION` statement is
    /// analyzed as BigQuery creates the object or as BigQuery reads it back; see
    /// [`StoredBodies`]. The default is [`StoredBodies::AsCreated`].
    #[must_use]
    pub fn with_stored_bodies(mut self, stored_bodies: StoredBodies) -> Self {
        self.stored_bodies = stored_bodies;
        self
    }

    /// Returns the configured phase for stored-body validation.
    pub(crate) fn stored_bodies(&self) -> StoredBodies {
        self.stored_bodies
    }

    /// Reads a stored property graph's definition rather than creating it: an edge whose key type
    /// has drifted from its node's stays a valid graph, and simply matches nothing.
    #[must_use]
    pub(crate) fn reading_a_stored_property_graph(mut self) -> Self {
        self.reads_a_stored_property_graph = true;
        self
    }

    /// Whether this analysis reads a stored property graph's definition.
    pub(crate) fn reads_a_stored_property_graph(&self) -> bool {
        self.reads_a_stored_property_graph
    }
}

/// A time zone: a fixed offset from UTC, or a named zone such as `America/Los_Angeles` whose
/// offsets a [`TimeZoneOffsets`] supplies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeZone(TimeZoneRepr);

#[derive(Debug, Clone, PartialEq, Eq)]
enum TimeZoneRepr {
    Fixed(i32),
    Named(String),
}

impl TimeZone {
    /// UTC.
    pub const fn utc() -> TimeZone {
        TimeZone(TimeZoneRepr::Fixed(0))
    }

    /// Reads a time zone as BigQuery writes one: `UTC`, a fixed offset such as `+05:30`,
    /// `-8` or `UTC+05`, or any other nonempty text as a zone name, which is not checked
    /// against a time zone database. `None` for empty text or an offset beyond ±14 hours.
    ///
    /// ```
    /// use bigquerysql::TimeZone;
    ///
    /// assert_eq!(TimeZone::parse("+05:30").unwrap().fixed_offset_seconds(), Some(19_800));
    /// assert_eq!(TimeZone::parse("Europe/Stockholm").unwrap().name(), Some("Europe/Stockholm"));
    /// assert_eq!(TimeZone::parse("+15:00"), None);
    /// ```
    pub fn parse(text: &str) -> Option<TimeZone> {
        if text.is_empty() {
            return None;
        }
        match parse_zone_offset(text) {
            ZoneOffsetForm::OutOfRange => None,
            ZoneOffsetForm::Offset(seconds) => Some(TimeZone(TimeZoneRepr::Fixed(seconds))),
            ZoneOffsetForm::NotAnOffset if text == "UTC" => Some(TimeZone::utc()),
            ZoneOffsetForm::NotAnOffset => Some(TimeZone(TimeZoneRepr::Named(text.to_owned()))),
        }
    }

    /// The offset in seconds east of UTC of a fixed-offset zone; `None` for a named zone.
    pub fn fixed_offset_seconds(&self) -> Option<i32> {
        match &self.0 {
            TimeZoneRepr::Fixed(seconds) => Some(*seconds),
            TimeZoneRepr::Named(_) => None,
        }
    }

    /// The name of a named zone; `None` for a fixed-offset zone.
    pub fn name(&self) -> Option<&str> {
        match &self.0 {
            TimeZoneRepr::Fixed(_) => None,
            TimeZoneRepr::Named(name) => Some(name),
        }
    }
}

/// The UTC offsets of named time zones, from a time zone database the caller provides; see
/// [`AnalyzeOptions::with_time_zone_offsets`].
pub trait TimeZoneOffsets: std::fmt::Debug + Send + Sync {
    /// The offset of `zone` at an instant, given in seconds since the Unix epoch.
    fn offset_at_instant(&self, zone: &str, seconds_since_epoch: i64) -> ZoneOffset;

    /// The offset of `zone` at a civil time, given in seconds since `1970-01-01 00:00:00`
    /// civil time. For a civil time a transition skips or repeats, the offset in effect
    /// before the transition.
    fn pre_transition_offset_at_civil_second(
        &self,
        zone: &str,
        civil_seconds_since_epoch: i64,
    ) -> ZoneOffset;
}

/// The offset a [`TimeZoneOffsets`] finds for a named zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoneOffset {
    /// The zone's offset in seconds east of UTC.
    SecondsEastOfUtc(i32),
    /// No zone has the name.
    NoSuchZone,
}

/// The query parameters a statement may reference, `@name` or `?`, and their types.
///
/// BigQuery requires a request's parameters to be either all named or all positional, each
/// with a type. When the types are not known up front, analysis can infer them from how the
/// statement uses each parameter, and report them through
/// [`Analysis::undeclared_parameters`](crate::Analysis::undeclared_parameters).
///
/// ```
/// use bigquerysql::{
///     AnalyzeOptions, QueryParameters, SimpleCatalog, Type, UndeclaredParameters, analyze_with,
/// };
///
/// let catalog = SimpleCatalog::new();
/// let options = AnalyzeOptions::default()
///     .with_query_parameters(QueryParameters::undeclared_named([("limit", Type::Int64)]));
/// let analysis = analyze_with(
///     "SELECT @Label || '!' AS shout, @flag AND TRUE AS flagged LIMIT @limit",
///     &catalog,
///     &options,
/// )?;
/// let Some(UndeclaredParameters::Named(inferred)) = analysis.undeclared_parameters() else {
///     panic!("named parameters are inferred by name");
/// };
/// // Names are lowercase; `limit` is declared, so it is not inferred.
/// assert_eq!(inferred.get("label"), Some(&Type::String));
/// assert_eq!(inferred.get("flag"), Some(&Type::Bool));
/// assert_eq!(inferred.get("limit"), None);
/// # Ok::<(), bigquerysql::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryParameters {
    /// Named parameters with these types; a statement that references another name fails
    /// with `Query parameter 'name' not found`. The default, with no parameters declared.
    Named(NamedParameters),
    /// Positional parameters with these types, in the order their `?` placeholders appear.
    Positional(Vec<Type>),
    /// Named parameters, with these types where given and inferred types for the rest.
    UndeclaredNamed(NamedParameters),
    /// Positional parameters with inferred types.
    UndeclaredPositional,
    /// No query parameters: a statement that references one fails.
    None,
}

impl Default for QueryParameters {
    fn default() -> Self {
        QueryParameters::Named(NamedParameters::default())
    }
}

/// The types of named query parameters. Names are compared ignoring ASCII case, as BigQuery
/// compares them, and stored in lowercase.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NamedParameters {
    declared: BTreeMap<String, Type>,
}

impl NamedParameters {
    /// Declares each named parameter with its type; of names that differ only in ASCII case,
    /// the last one's type is kept.
    pub fn new<N: Into<String>>(parameters: impl IntoIterator<Item = (N, Type)>) -> Self {
        NamedParameters {
            declared: parameters
                .into_iter()
                .map(|(name, ty)| (name.into().to_lower(), ty))
                .collect(),
        }
    }

    /// The type of the parameter `name`, ignoring ASCII case.
    pub fn get(&self, name: &str) -> Option<&Type> {
        self.declared.get(crate::ascii::lower(name).as_str())
    }

    /// The parameters and their types, by lowercase name in sorted order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Type)> {
        self.declared.iter().map(|(name, ty)| (name.as_str(), ty))
    }

    /// The number of parameters.
    pub fn len(&self) -> usize {
        self.declared.len()
    }

    /// Whether no parameter is declared.
    pub fn is_empty(&self) -> bool {
        self.declared.is_empty()
    }
}

impl QueryParameters {
    /// [`Named`](Self::Named) parameters with these names and types.
    pub fn named<N: Into<String>>(parameters: impl IntoIterator<Item = (N, Type)>) -> Self {
        QueryParameters::Named(NamedParameters::new(parameters))
    }

    /// [`Positional`](Self::Positional) parameters with these types, in placeholder order.
    pub fn positional(parameters: impl IntoIterator<Item = Type>) -> Self {
        QueryParameters::Positional(parameters.into_iter().collect())
    }

    /// [`UndeclaredNamed`](Self::UndeclaredNamed) parameters: these names have these types,
    /// and any other name gets an inferred type.
    pub fn undeclared_named<N: Into<String>>(
        declared: impl IntoIterator<Item = (N, Type)>,
    ) -> Self {
        QueryParameters::UndeclaredNamed(NamedParameters::new(declared))
    }

    /// Reports whether undeclared parameter types may be inferred.
    pub(crate) fn allows_undeclared(&self) -> bool {
        matches!(
            self,
            QueryParameters::UndeclaredNamed(_) | QueryParameters::UndeclaredPositional
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialect::ErrorExt as _;

    #[test]
    fn named_parameters_fold_to_lowercase_and_a_redeclaration_keeps_the_last_type() {
        let QueryParameters::Named(declared) = QueryParameters::named([
            ("MixedCase", Type::Int64),
            ("ALLCAPS", Type::String),
            ("already", Type::Bool),
        ]) else {
            panic!("named() builds the named variant");
        };
        assert_eq!(
            declared.iter().map(|(name, _)| name).collect::<Vec<_>>(),
            ["allcaps", "already", "mixedcase"]
        );

        let QueryParameters::Named(redeclared) =
            QueryParameters::named([("p", Type::Int64), ("P", Type::String)])
        else {
            unreachable!()
        };
        assert_eq!(redeclared.len(), 1);
        assert_eq!(redeclared.get("p"), Some(&Type::String));
    }

    #[test]
    fn a_mixed_case_declaration_resolves_however_it_is_built() {
        let catalog = crate::SimpleCatalog::new();
        for built in [
            QueryParameters::named([("P", Type::Int64)]),
            QueryParameters::Named(NamedParameters::new([("P", Type::Int64)])),
        ] {
            let QueryParameters::Named(declared) = &built else {
                unreachable!()
            };
            assert_eq!(declared.iter().collect::<Vec<_>>(), [("p", &Type::Int64)]);
            assert_eq!(declared.get("P"), Some(&Type::Int64));
            assert_eq!(declared.get("p"), Some(&Type::Int64));
            assert_eq!(declared.get("q"), None);

            let options = AnalyzeOptions::default().with_query_parameters(built);
            for sql in ["SELECT @p", "SELECT @P"] {
                let statement = crate::analyze_with(sql, &catalog, &options)
                    .unwrap_or_else(|e| panic!("{sql}: {}", e.upstream_string()))
                    .into_statement();
                assert!(statement.debug_string().contains("Parameter(@p) [INT64]"));
            }
            assert_eq!(
                crate::analyze_with("SELECT @q", &catalog, &options)
                    .unwrap_err()
                    .upstream_string(),
                "ERROR: Query parameter 'q' not found [at 1:8]"
            );
        }
    }

    #[test]
    fn a_time_zone_is_an_offset_a_name_or_nothing() {
        for (text, seconds) in [
            ("UTC", 0),
            ("+00:00", 0),
            ("-00:00", 0),
            ("+05:30", 5 * 3600 + 1800),
            ("+0530", 5 * 3600 + 1800),
            ("+5:30", 5 * 3600 + 1800),
            ("+5", 5 * 3600),
            ("-8", -8 * 3600),
            ("UTC+05", 5 * 3600),
            ("UTC-08:00", -8 * 3600),
            ("+14:00", 14 * 3600),
            ("-14:00", -14 * 3600),
        ] {
            assert_eq!(
                TimeZone::parse(text).and_then(|z| z.fixed_offset_seconds()),
                Some(seconds),
                "{text}"
            );
        }
        for text in ["+15:00", "+14:01", "-14:30", "+20", "+05:60"] {
            assert_eq!(TimeZone::parse(text), None, "{text}");
        }
        assert_eq!(TimeZone::parse(""), None);
        for text in ["America/Los_Angeles", "utc", "Bogus/Zone", "UTCX", "Z"] {
            let zone = TimeZone::parse(text).expect("a name is a legal setting");
            assert_eq!(zone.fixed_offset_seconds(), None, "{text}");
            assert_eq!(zone.name(), Some(text), "{text}");
        }
    }
}

use crate::encoding::temporal::{ZoneOffsetForm, parse_zone_offset};
use crate::resolved::{ParameterBinding, Value};
use crate::types::Type;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Configuration for parameters, time zones, and request-specific analysis rules.
///
/// Defaults use UTC, declared named parameters with no declarations, and a lone statement
/// without a script or session to hold temporary tables.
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

/// Selects whether stored SQL bodies are checked when created or when read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoredBodies {
    /// Applies creation-time checks, deferring rules that belong to a later read.
    AsCreated,
    /// Checks stored-body reads through the catalog before applying product rules.
    AsRead,
}

/// Whether a script or session exists to retain temporary tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemporaryTableHolder {
    ScriptOrSession,
    NoneForALoneStatement,
}

impl Default for AnalyzeOptions {
    fn default() -> Self {
        AnalyzeOptions {
            parameters: QueryParameters::default(),
            parameter_values: None,
            default_time_zone: TimeZone::utc(),
            time_zone_offsets: None,
            temporary_table_holder: TemporaryTableHolder::NoneForALoneStatement,
            stored_bodies: StoredBodies::AsCreated,
            reads_a_stored_property_graph: false,
            deferred_procedure_options: false,
        }
    }
}

impl AnalyzeOptions {
    /// Defers procedure option checks to [`crate::service::validate_procedure_options`].
    #[must_use]
    pub fn with_deferred_procedure_options(mut self, deferred: bool) -> Self {
        self.deferred_procedure_options = deferred;
        self
    }

    pub(crate) fn deferred_procedure_options(&self) -> bool {
        self.deferred_procedure_options
    }

    /// Sets the parameter mode and declared parameter types.
    #[must_use]
    pub fn with_query_parameters(mut self, parameters: QueryParameters) -> Self {
        self.parameters = parameters;
        self
    }

    /// Returns the parameter mode and declarations used for resolution.
    pub fn query_parameters(&self) -> &QueryParameters {
        &self.parameters
    }

    /// Supplies values for analysis-time evaluation, normalizing named bindings to ASCII lowercase.
    ///
    /// This does not declare parameter types; configure those with [`Self::with_query_parameters`].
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
    pub fn query_parameter_value(&self, binding: &ParameterBinding) -> Option<&Value> {
        self.parameter_values.as_ref()?.get(binding)
    }

    /// Sets the default zone used for time-zone-dependent literal conversions.
    #[must_use]
    pub fn with_default_time_zone(mut self, zone: TimeZone) -> Self {
        self.default_time_zone = zone;
        self
    }

    /// Returns the default time zone.
    pub fn default_time_zone(&self) -> &TimeZone {
        &self.default_time_zone
    }

    /// Provides named-zone offset lookup without adding a time-zone database dependency.
    #[must_use]
    pub fn with_time_zone_offsets(mut self, offsets: Arc<dyn TimeZoneOffsets>) -> Self {
        self.time_zone_offsets = Some(offsets);
        self
    }

    /// Returns the caller-provided named-zone lookup, if configured.
    pub fn time_zone_offsets(&self) -> Option<&dyn TimeZoneOffsets> {
        self.time_zone_offsets.as_deref()
    }

    /// Sets whether analysis runs within a script or session that can retain temporary tables.
    #[must_use]
    pub fn with_temporary_table_holder(mut self, holder: TemporaryTableHolder) -> Self {
        self.temporary_table_holder = holder;
        self
    }

    /// Returns the configured temporary-table context.
    pub fn temporary_table_holder(&self) -> TemporaryTableHolder {
        self.temporary_table_holder
    }

    /// Selects creation-time or read-time validation of stored SQL bodies.
    #[must_use]
    pub fn with_stored_bodies(mut self, stored_bodies: StoredBodies) -> Self {
        self.stored_bodies = stored_bodies;
        self
    }

    /// Returns the configured phase for stored-body validation.
    pub fn stored_bodies(&self) -> StoredBodies {
        self.stored_bodies
    }

    /// Reads a stored property graph's definition rather than creating it: an edge whose key type
    /// has drifted from its node's stays a valid graph, and simply matches nothing.
    #[must_use]
    pub fn reading_a_stored_property_graph(mut self) -> Self {
        self.reads_a_stored_property_graph = true;
        self
    }

    /// Whether this analysis reads a stored property graph's definition.
    pub fn reads_a_stored_property_graph(&self) -> bool {
        self.reads_a_stored_property_graph
    }
}

/// A fixed UTC offset or a zone name interpreted by [`TimeZoneOffsets`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeZone(TimeZoneRepr);

#[derive(Debug, Clone, PartialEq, Eq)]
enum TimeZoneRepr {
    Fixed(i32),
    Named(String),
}

impl TimeZone {
    /// Returns the zero-offset UTC zone.
    pub const fn utc() -> TimeZone {
        TimeZone(TimeZoneRepr::Fixed(0))
    }

    /// Parses a fixed offset or stores a nonempty zone name.
    ///
    /// Named zones are not validated against a time-zone database here.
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

    /// Returns seconds east of UTC for fixed offsets, or `None` for named zones.
    pub fn fixed_offset_seconds(&self) -> Option<i32> {
        match &self.0 {
            TimeZoneRepr::Fixed(seconds) => Some(*seconds),
            TimeZoneRepr::Named(_) => None,
        }
    }

    /// Returns the stored zone name, or `None` for fixed offsets.
    pub fn name(&self) -> Option<&str> {
        match &self.0 {
            TimeZoneRepr::Fixed(_) => None,
            TimeZoneRepr::Named(name) => Some(name),
        }
    }
}

/// Caller-provided offset lookup for named time zones.
pub trait TimeZoneOffsets: std::fmt::Debug + Send + Sync {
    /// Finds the zone offset at an instant measured in seconds since the Unix epoch.
    fn offset_at_instant(&self, zone: &str, seconds_since_epoch: i64) -> ZoneOffset;

    /// Resolves a local civil second, using the pre-transition offset for a gap or overlap.
    fn pre_transition_offset_at_civil_second(
        &self,
        zone: &str,
        civil_seconds_since_epoch: i64,
    ) -> ZoneOffset;
}

/// A named-zone lookup result, distinguishing an offset from an unknown zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoneOffset {
    SecondsEastOfUtc(i32),
    NoSuchZone,
}

/// Parameter binding mode and declarations for analysis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryParameters {
    /// Allows only the declared named parameters.
    Named(NamedParameters),
    /// Declares positional parameter types in placeholder order.
    Positional(Vec<Type>),
    /// Allows named parameters and infers types for names not declared here.
    UndeclaredNamed(NamedParameters),
    /// Infers positional parameter types from their uses.
    UndeclaredPositional,
    /// Disallows query parameters.
    None,
}

impl Default for QueryParameters {
    fn default() -> Self {
        QueryParameters::Named(NamedParameters::default())
    }
}

/// Named parameter types with ASCII-case-insensitive lookup.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NamedParameters {
    declared: BTreeMap<String, Type>,
}

impl NamedParameters {
    /// Builds declarations, keeping the last type for each case-insensitive name.
    pub fn new<N: Into<String>>(parameters: impl IntoIterator<Item = (N, Type)>) -> Self {
        NamedParameters {
            declared: parameters
                .into_iter()
                .map(|(name, ty)| (name.into().to_ascii_lowercase(), ty))
                .collect(),
        }
    }

    /// Looks up a name without regard to ASCII case.
    pub fn get(&self, name: &str) -> Option<&Type> {
        self.declared.get(crate::ascii::lower(name).as_str())
    }

    /// Iterates declarations in sorted, normalized-name order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Type)> {
        self.declared.iter().map(|(name, ty)| (name.as_str(), ty))
    }

    /// Returns the number of distinct normalized names.
    pub fn len(&self) -> usize {
        self.declared.len()
    }

    /// Reports whether there are no declarations.
    pub fn is_empty(&self) -> bool {
        self.declared.is_empty()
    }
}

impl QueryParameters {
    /// Declares named parameters and rejects undeclared names.
    pub fn named<N: Into<String>>(parameters: impl IntoIterator<Item = (N, Type)>) -> Self {
        QueryParameters::Named(NamedParameters::new(parameters))
    }

    /// Declares positional parameter types in placeholder order.
    pub fn positional(parameters: impl IntoIterator<Item = Type>) -> Self {
        QueryParameters::Positional(parameters.into_iter().collect())
    }

    /// Declares known named types while permitting inference for other names.
    pub fn undeclared_named<N: Into<String>>(
        declared: impl IntoIterator<Item = (N, Type)>,
    ) -> Self {
        QueryParameters::UndeclaredNamed(NamedParameters::new(declared))
    }

    /// Reports whether undeclared parameter types may be inferred.
    pub fn allows_undeclared(&self) -> bool {
        matches!(
            self,
            QueryParameters::UndeclaredNamed(_) | QueryParameters::UndeclaredPositional
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn the_default_mode_is_named_and_empty() {
        assert_eq!(
            AnalyzeOptions::default().query_parameters(),
            &QueryParameters::Named(NamedParameters::default())
        );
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

    #[test]
    fn the_default_time_zone_is_utc() {
        assert_eq!(
            AnalyzeOptions::default().default_time_zone(),
            &TimeZone::utc(),
            "divergence from upstream GoogleSQL, whose `AnalyzerOptions` constructor loads \
             America/Los_Angeles (`analyzer_options.cc`). BigQuery's default is UTC, and this \
             front end states BigQuery's behaviour rather than upstream's",
        );
        assert_eq!(AnalyzeOptions::default().default_time_zone().name(), None);
    }

    #[test]
    fn no_time_zone_offset_resolver_is_supplied_by_default() {
        #[derive(Debug)]
        struct Nowhere;

        impl TimeZoneOffsets for Nowhere {
            fn offset_at_instant(&self, _zone: &str, _seconds_since_epoch: i64) -> ZoneOffset {
                ZoneOffset::NoSuchZone
            }

            fn pre_transition_offset_at_civil_second(
                &self,
                _zone: &str,
                _civil_seconds_since_epoch: i64,
            ) -> ZoneOffset {
                ZoneOffset::NoSuchZone
            }
        }

        assert!(
            AnalyzeOptions::default().time_zone_offsets().is_none(),
            "the crate ships no time-zone database, so a caller that supplies no resolver keeps \
             the behaviour it had before there was one to supply",
        );
        let supplied = AnalyzeOptions::default().with_time_zone_offsets(Arc::new(Nowhere));
        let cloned = supplied.clone();
        for options in [&supplied, &cloned] {
            let resolver = options
                .time_zone_offsets()
                .expect("a supplied resolver is readable back, a clone's included");
            assert_eq!(
                resolver.offset_at_instant("America/Los_Angeles", 0),
                ZoneOffset::NoSuchZone,
            );
            assert_eq!(
                resolver.pre_transition_offset_at_civil_second("America/Los_Angeles", 0),
                ZoneOffset::NoSuchZone,
            );
        }
    }
}

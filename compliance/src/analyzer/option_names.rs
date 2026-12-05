//! Option refusals real_bigquery raises before it reads the rest of a statement, where
//! upstream resolves any option name and records the tree or a later error.

use std::collections::HashSet;

use bigquerysql::ast::{
    AlterKind, CreateModelStatement, CreateScope, Expr, Identifier, OptionsEntry, PathExpression,
    SelectColumn, Statement, StatementKind, ViewKind, visit::Node,
};

use crate::analyzer::corpus::{Case, split_position};
use crate::analyzer::outcome::Evaluation;

const UNKNOWN_OPTION: &str = "ERROR: Unknown option: ";

const MISSING_EXPORT_URI: &str = "ERROR: Option 'uri' is missing or empty.";

const EMPTY_TRAINING_OPTIONS: &str = "ERROR: training options cannot be empty";

/// Recorded errors real_bigquery was measured to raise only after the statement's first
/// option name, each written as an opening and an ending of the sentence.
const RECORDED_ERRORS_AFTER_THE_FIRST_OPTION_NAME: &[(&str, &str)] = &[
    ("ERROR: CREATE TABLE has columns with duplicate name ", ""),
    ("ERROR: CREATE VIEW has columns with duplicate name ", ""),
    (
        "ERROR: CREATE MATERIALIZED VIEW has columns with duplicate name ",
        "",
    ),
    ("ERROR: Query parameter '", "' not found"),
    (
        "ERROR: Unable to determine if ",
        " is a string or expression.  If a string is intended, please enclose it with \
         quotation marks.  If an expression is intended, please enclose it with parentheses.",
    ),
    ("ERROR: Column must have a type", ""),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Schema,
    Object,
}

/// The statement's object path and kind, for the statement shapes real_bigquery was
/// measured to check option names on before any other clause but its catalog lookups.
/// Temporary objects, `WITH CONNECTION`, replicas, clones, copies, and ALTER action lists
/// that do more than set options stay out: each answers something else first or went
/// unmeasured.
fn measured_target(statement: &Statement) -> Option<(&PathExpression, Target)> {
    match &statement.kind {
        StatementKind::Alter(alter) => {
            let target = match alter.kind {
                AlterKind::Schema | AlterKind::ExternalSchema => Target::Schema,
                AlterKind::Table | AlterKind::View | AlterKind::MaterializedView => Target::Object,
                AlterKind::Model => Target::Object,
                AlterKind::Connection
                | AlterKind::ApproxView
                | AlterKind::Database
                | AlterKind::Sequence => return None,
            };
            alter
                .actions
                .actions
                .iter()
                .all(|action| matches!(action, bigquerysql::ast::AlterAction::SetOptions { .. }))
                .then_some((&alter.name, target))
        }
        StatementKind::CreateTable(create) => (create.scope != CreateScope::Temporary
            && create.with_connection.is_none()
            && create.clone_from.is_none()
            && create.copy_from.is_none())
        .then_some((&create.name, Target::Object)),
        StatementKind::CreateView(create) => {
            (matches!(create.kind, ViewKind::View | ViewKind::Materialized)
                && create.scope != CreateScope::Temporary
                && create.replica_source.is_none())
            .then_some((&create.name, Target::Object))
        }
        StatementKind::CreateFunction(create) => (create.scope != CreateScope::Temporary
            && create.connection.is_none()
            && !create.is_remote)
            .then_some((&create.declaration.name, Target::Object)),
        StatementKind::CreateTableFunction(create) => (create.scope != CreateScope::Temporary
            && create.with_connection.is_none())
        .then_some((&create.declaration.name, Target::Object)),
        StatementKind::CreateConnection(create) => Some((&create.name, Target::Object)),
        StatementKind::CreateSchema(create) => Some((&create.name, Target::Schema)),
        _ => None,
    }
}

/// Whether some BigQuery catalog can hold an object at `path`: a schema is
/// `[project.]dataset` and anything else `[[project.]dataset.]name`, its project well
/// formed. real_bigquery answers a longer path or a malformed project with a catalog or
/// project-ID refusal before it reads an option.
fn a_catalog_bigquery_can_hold(path: &PathExpression, target: Target) -> bool {
    let segments: Vec<&str> = path
        .names
        .iter()
        .flat_map(|name| name.as_str().split('.'))
        .collect();
    let longest = match target {
        Target::Schema => 2,
        Target::Object => 3,
    };
    if segments.iter().any(|segment| segment.is_empty()) || segments.len() > longest {
        return false;
    }
    segments.len() < longest
        || segments[0]
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn first_option_entry(statement: &Statement) -> Option<&OptionsEntry> {
    Node::Statement(statement)
        .descendants()
        .filter_map(|node| match node {
            Node::OptionsEntry(entry) => Some(entry),
            _ => None,
        })
        .min_by_key(|entry| entry.name.span.start)
}

fn recording_admits_an_unknown_option(recorded: &str, name: &str) -> bool {
    if !recorded.starts_with("ERROR: ") {
        return recorded.contains(&format!("+-{name} := "));
    }
    let (sentence, _) = split_position(recorded.trim_end());
    RECORDED_ERRORS_AFTER_THE_FIRST_OPTION_NAME
        .iter()
        .any(|(opening, ending)| {
            sentence.len() >= opening.len() + ending.len()
                && sentence.starts_with(opening)
                && sentence.ends_with(ending)
        })
}

/// We refused the statement's first option name as real_bigquery does, measured on a
/// fixture-qualified form of each shape `measured_target` admits, while upstream resolves
/// any option name and records a tree carrying the option or a measured later error.
pub(super) fn unknown_option_bigquery_raises_first(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<String> {
    let (ours, position) = split_position(evaluation.actual.trim_end());
    let name = ours.strip_prefix(UNKNOWN_OPTION)?;
    let position = position?;
    let statement = bigquerysql::parse(&case.sql).ok()?;
    let (path, target) = measured_target(&statement)?;
    if !a_catalog_bigquery_can_hold(path, target) {
        return None;
    }
    let first = first_option_entry(&statement)?;
    let at = bigquerysql::Position::in_source(&case.sql, first.name.span.start);
    if first.name.as_str() != name
        || position != format!("{}:{}", at.line, at.column)
        || !recording_admits_an_unknown_option(&evaluation.expected, name)
    {
        return None;
    }
    Some(format!(
        "we answered with the service's own refusal of the statement's first option name — \
         Unknown option: {name} — real_bigquery checks option names before it resolves a \
         query body, column type or option value, measured by dry runs of fixture-qualified \
         forms against bigquerytest-503519 on 2026-11-08 (its own catalog lookups of the \
         target's project and dataset come first, which this harness's sample catalog does \
         not model for DDL targets); upstream accepts any option name at every configuration",
    ))
}

/// We refused an EXPORT DATA that writes no `uri` option as real_bigquery does before it
/// reads any other option or the query, while upstream resolves the statement.
pub(super) fn missing_export_uri_bigquery_raises_first(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<String> {
    if evaluation.actual.trim_end() != MISSING_EXPORT_URI {
        return None;
    }
    let statement = bigquerysql::parse(&case.sql).ok()?;
    let StatementKind::ExportData(export) = &statement.kind else {
        return None;
    };
    let writes_a_uri = export
        .options
        .iter()
        .flat_map(|options| &options.entries)
        .any(|entry| entry.name.as_str().eq_ignore_ascii_case("uri"));
    (export.with_connection.is_none() && !writes_a_uri).then(|| {
        "we answered with the service's own refusal — Option 'uri' is missing or empty. — \
         which real_bigquery raises for an EXPORT DATA without WITH CONNECTION before it reads \
         any other option or the query, missing tables, columns, functions and types included, \
         measured by dry runs against bigquerytest-503519 on 2026-11-08; upstream requires no \
         option at any configuration"
            .to_string()
    })
}

/// We refused a CREATE MODEL that writes no option as real_bigquery does after it looks up
/// the model's dataset and the tables its queries read and before anything else, while
/// upstream requires no option. A temporary model stays out: real_bigquery answers a lone
/// one with `Use of CREATE TEMPORARY MODEL requires a script or session`, a rule bigquerysql
/// does not model; so does a name no catalog can hold (`Invalid dataset ID ...`) and a body
/// reading a property graph, whose lookup comes first and whose found case went unmeasured.
pub(super) fn missing_training_options_bigquery_raises_first(
    case: &Case,
    evaluation: &Evaluation,
) -> Option<String> {
    if evaluation.actual.trim_end() != EMPTY_TRAINING_OPTIONS {
        return None;
    }
    let statement = bigquerysql::parse(&case.sql).ok()?;
    let StatementKind::CreateModel(create) = &statement.kind else {
        return None;
    };
    let writes_no_option = create
        .options
        .as_ref()
        .is_none_or(|options| options.entries.is_empty());
    let reads_a_property_graph = Node::Statement(&statement).descendants().any(|node| {
        matches!(
            node,
            Node::GraphTableQuery(_) | Node::GqlGraphPatternQuery(_) | Node::GqlLinearOpsQuery(_)
        )
    });
    (writes_no_option
        && create.scope != CreateScope::Temporary
        && !(create.is_remote && create.with_connection.is_some())
        && !reads_a_property_graph
        && !transform_calls_a_function_or_repeats_a_name(create)
        && !repeats_an_aliased_query_name(create)
        && a_catalog_bigquery_can_hold(&create.name, Target::Object))
    .then(|| {
        "we answered with the service's own refusal — training options cannot be empty — \
         which real_bigquery raises for a CREATE MODEL without OPTIONS or with an empty list \
         ahead of INPUT/OUTPUT, TRANSFORM, WITH CONNECTION, REMOTE and aliased-query clause \
         refusals and of the query's own names, measured by dry runs against \
         bigquerytest-503519 on 2026-11-07 and 2026-11-08; upstream requires no option at any \
         configuration"
            .to_string()
    })
}

/// real_bigquery refuses a TRANSFORM list calling an aggregate or analytic function
/// (`Functions 'SUM' are not supported in TRANSFORM clause`) or repeating an output name
/// (`Duplicate column names in the TRANSFORM clause are not supported. Found duplicate: A`)
/// ahead of the training options, measured 2026-11-08; any call stays out, scalar ones
/// included, since the port declines them all.
fn transform_calls_a_function_or_repeats_a_name(create: &CreateModelStatement) -> bool {
    let Some(transform) = &create.transform else {
        return false;
    };
    let calls_a_function = Node::TransformClause(transform).descendants().any(|node| {
        matches!(
            node,
            Node::Expr(Expr::FunctionCall { .. } | Expr::AnalyticFunctionCall { .. })
        )
    });
    let mut names = HashSet::new();
    let repeats_a_name = transform
        .select_list
        .iter()
        .filter_map(|column| {
            let SelectColumn::Expr { expr, alias, .. } = column else {
                return None;
            };
            match (alias, expr) {
                (Some(alias), _) => Some(alias.name.as_str()),
                (None, Expr::Path(path)) => path.names.last().map(Identifier::as_str),
                (None, _) => None,
            }
        })
        .any(|name| !names.insert(name.to_ascii_lowercase()));
    calls_a_function || repeats_a_name
}

/// real_bigquery refuses a repeated alias in an aliased query list before anything else,
/// `Duplicate alias d for aliased query list at [1:50]`, measured 2026-11-08.
fn repeats_an_aliased_query_name(create: &CreateModelStatement) -> bool {
    let mut aliases = HashSet::new();
    create
        .queries
        .iter()
        .flat_map(|list| &list.queries)
        .any(|aliased| !aliases.insert(aliased.name.as_str().to_ascii_lowercase()))
}

/// A duplicate-option gate recorded on a statement whose first option name real_bigquery
/// refuses cannot change the service's answer, which names that option before any
/// repetition: `alter table sq_scratch.sweep set options (x = NULL, x = 2)` answers
/// `Unknown option: x`.
pub(super) fn unknown_option_precedes_duplicate_option_context(
    case: &Case,
    evaluation: &Evaluation,
) -> bool {
    case.config.unreproducible_options.len() == 1
        && case
            .config
            .unreproducible_options
            .contains("disallow_duplicate_options")
        && unknown_option_bigquery_raises_first(case, evaluation).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::outcome::Reason;

    fn case(sql: &str) -> Case {
        Case {
            file: "test".to_string(),
            sql: sql.to_string(),
            substitution: None,
            occurrence: 1,
            mode: crate::analyzer::corpus::Mode::Statement,
            config: crate::analyzer::corpus::Config::default(),
            expected: None,
            recorded_group: true,
        }
    }

    fn evaluation(expected: &str, actual: &str) -> Evaluation {
        Evaluation {
            reason: Some(Reason::NoTree),
            expected: expected.to_string(),
            actual: actual.to_string(),
        }
    }

    fn unknown_option_fires(sql: &str, recorded: &str, ours: &str) -> bool {
        unknown_option_bigquery_raises_first(&case(sql), &evaluation(recorded, ours)).is_some()
    }

    const SET_X: &str = "AlterTableSetOptionsStmt\n+-name_path=a.T\n+-option_list=\n  \
                         +-x := Literal(type=INT64, value=5)\n";

    /// Our refusal of option `name` at its first spelling `name =` in a one-line `sql`.
    fn refusal_at(sql: &str, name: &str) -> String {
        let column = sql
            .find(&format!("{name} ="))
            .expect("the option is written")
            + 1;
        format!("{UNKNOWN_OPTION}{name} [at 1:{column}]")
    }

    #[test]
    fn the_first_option_name_is_excused_over_every_measured_target() {
        for sql in [
            "alter table a.T set options (x = 5)",
            "alter view if exists T set options (x = 5, y = 6)",
            "alter materialized view ds.T set options (x = 5)",
            "alter model ds.T set options (x = 5)",
            "alter schema s set options (), set options (x = 5)",
            "alter external schema s set options (x = 5), set options (y = 6)",
            "create table `bigquerytest-503519`.ds.t (a int64 options (x = 5)) options (y = 1)",
            "create table t like s partition by k cluster by k options (x = 5) as select * from s",
            "create view v options (x = 5) as select 1 a",
            "create materialized view ds.v options (x = 5) as select 1 a",
            "create function ds.f() as (1) options (x = 5)",
            "create aggregate function ds.f(a int64) as (sum(a)) options (x = 5)",
            "create table function ds.f() options (x = 5) as select 1 a",
            "CREATE CONNECTION foo.bar.baz OPTIONS (x = 1)",
            "create schema `proj-1`.s options (x = 5)",
        ] {
            assert!(
                unknown_option_fires(sql, SET_X, &refusal_at(sql, "x")),
                "{sql}"
            );
        }
    }

    #[test]
    fn a_later_option_a_shape_bigquery_answers_first_or_a_foreign_recording_is_not_excused() {
        let fires = |sql: &str, ours: &str| unknown_option_fires(sql, SET_X, ours);
        let sql = "alter table a.T set options (x = 5)";
        let ours = refusal_at(sql, "x");
        assert!(fires(sql, &ours));
        assert!(!fires(sql, "ERROR: Unknown option: x"));
        assert!(!fires(sql, &ours.replace(":30]", ":31]")));
        assert!(!fires(sql, &ours.replace("option: x", "option: y")));
        let sql = "alter table a.T set options (description = 'd', x = 5)";
        assert!(!fires(sql, &refusal_at(sql, "x")));
        for sql in [
            "alter table a.b.c.T set options (x = 5)",
            "alter table myProject.b.T set options (x = 5)",
            "alter schema a.b.T set options (x = 5)",
            "create schema myProject.s options (x = 5)",
            "alter table T add column c int64, set options (x = 5)",
            "alter connection c set options (x = 5)",
            "create temp table T options (x = 5) as select 1 a",
            "create table T (a int64) with connection c options (x = 5)",
            "create table T clone S options (x = 5)",
            "create temp view T options (x = 5) as select 1 a",
            "create materialized view T options (x = 5) as replica of S",
            "create temp function f() as (1) options (x = 5)",
            "create function ds.f() remote with connection c options (x = 5)",
            "create external schema s with connection c options (x = 5)",
            "create procedure ds.p() options (x = 5) begin end",
            "create model ds.m options (x = 5) as select 1 a",
            "@{h=1} create view v options (x = 5) as select 1 a",
        ] {
            assert!(bigquerysql::parse(sql).is_ok(), "{sql}");
            assert!(!fires(sql, &refusal_at(sql, "x")), "{sql}");
        }
    }

    #[test]
    fn only_a_recording_that_resolves_the_option_or_a_measured_later_error_is_excused() {
        let sql = "create view v options (x = 5) as select 1 a";
        let ours = &refusal_at(sql, "x");
        assert!(unknown_option_fires(sql, SET_X, ours));
        assert!(!unknown_option_fires(
            sql,
            &SET_X.replace("+-x := ", "+-y := "),
            ours
        ));
        for recorded in [
            "ERROR: CREATE VIEW has columns with duplicate name Aaa [at 3:4]",
            "ERROR: Query parameter 'bad_param' not found [at 2:23]",
            "ERROR: Column must have a type [at 1:19]",
            "ERROR: Unable to determine if TestConstantString is a string or expression.  If a \
             string is intended, please enclose it with quotation marks.  If an expression is \
             intended, please enclose it with parentheses. [at 2:43]",
        ] {
            assert!(unknown_option_fires(sql, recorded, ours), "{recorded}");
        }
        for recorded in [
            "ERROR: Table not found: NoSuchTable [at 1:47]",
            "ERROR: Unrecognized name: a [at 2:11]",
            "ERROR: Duplicate option specified for 'x' [at 1:31]",
            "ERROR: Query parameter 'bad_param' was not declared [at 2:23]",
        ] {
            assert!(!unknown_option_fires(sql, recorded, ours), "{recorded}");
        }
    }

    #[test]
    fn missing_training_options_are_excused_only_on_a_model_writing_no_option() {
        let fires = |sql: &str, ours: &str| {
            missing_training_options_bigquery_raises_first(
                &case(sql),
                &evaluation("CreateModelStmt\n+-name_path=m\n", ours),
            )
            .is_some()
        };
        for sql in [
            "create model m as select 1 a",
            "create model m options () as select 1 a",
            "create or replace model m input (a int64) output (b int64)",
            "create model m remote",
            "create model m with connection c as select 1 a",
            "create model m transform (c, 1 as d) as select 1 c",
            "create model m transform (c + 1, c * 2) as select 1 c",
            "create model m as (d as (select 1 a), e as (select 2 b))",
        ] {
            assert!(fires(sql, EMPTY_TRAINING_OPTIONS), "{sql}");
        }
        assert!(!fires(
            "create model m as select 1 a",
            "ERROR: training options cannot be empty [at 1:1]"
        ));
        assert!(!fires(
            "create model m as select 1 a",
            "ERROR: unsupported option x"
        ));
        for sql in [
            "create model m options (model_type = 'linear_reg') as select 1 a",
            "create temp model m as select 1 a",
            "create model m remote with connection c",
            "@{h=1} create model m as select 1 a",
            "create table m as select 1 a",
            "create model a.b.`c.d`.kk as select 1 c",
            "create model myProject.ds.m as select 1 c",
            "create model m as graph g match (a) return 1 as x",
            "create model m as select * from graph_table(g match (a) columns (1 as x))",
            "create model m transform (sum(c) as t) as select 1 c",
            "create model m transform (sum(c) over (order by c) as t) as select 1 c",
            "create model m transform (concat(c, 'x') as t) as select 'a' c",
            "create model m transform (c a, 2 A) as select 1 c",
            "create model m transform (c, C) as select 1 c",
            "create model m as (d as (select 1 a), D as (select 2 b))",
        ] {
            assert!(bigquerysql::parse(sql).is_ok(), "{sql}");
            assert!(!fires(sql, EMPTY_TRAINING_OPTIONS), "{sql}");
        }
    }

    #[test]
    fn a_missing_export_uri_is_excused_only_where_no_uri_or_connection_is_written() {
        let fires = |sql: &str, ours: &str| {
            missing_export_uri_bigquery_raises_first(
                &case(sql),
                &evaluation("ERROR: Table not found: xxx [at 1:30]", ours),
            )
            .is_some()
        };
        assert!(fires("export data as select 1 a", MISSING_EXPORT_URI));
        assert!(fires(
            "export data options (a = b, format = sstable) as select 1 a",
            MISSING_EXPORT_URI
        ));
        assert!(!fires(
            "export data as select 1 a",
            "ERROR: Option 'uri' is missing or empty. [at 1:1]"
        ));
        assert!(!fires(
            "export data as select 1 a",
            "ERROR: Option 'format' is missing or empty."
        ));
        for sql in [
            "export data options (uri = '') as select 1 a",
            "export data options (URI = 1) as select 1 a",
            "export data with connection c options (a = 1) as select 1 a",
            "export model m options (a = 1)",
            "@{h=1} export data as select 1 a",
        ] {
            assert!(bigquerysql::parse(sql).is_ok(), "{sql}");
            assert!(!fires(sql, MISSING_EXPORT_URI), "{sql}");
        }
    }
}

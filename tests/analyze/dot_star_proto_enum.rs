use super::{assert_analysis_error, assert_upstream_replies_with_evidence, err, resolved};

#[test]
fn dot_star_expands_a_range_variable_to_its_columns() {
    let dump = resolved("SELECT t.* FROM (SELECT 1 AS a, 'x' AS b) AS t");
    for shape in ["a := ", "b := "] {
        assert!(dump.contains(shape), "missing {shape}:\n{dump}");
    }

    let except = resolved("SELECT t.* EXCEPT (a) FROM (SELECT 1 AS a, 'x' AS b) AS t");
    assert!(!except.contains("a := "), "{except}");
    assert!(except.contains("b := "), "{except}");

    let replaced = resolved("SELECT t.* REPLACE ('y' AS b) FROM (SELECT 1 AS a, 'x' AS b) AS t");
    assert!(
        replaced.contains("b#3 := Literal(String(\"y\")) [STRING]"),
        "{replaced}"
    );
}

#[test]
fn dot_star_expands_a_struct_value_through_get_struct_field() {
    let dump = resolved("SELECT s.* FROM (SELECT STRUCT(1 AS a, 2 AS b) AS s)");
    assert!(
        dump.contains(
            "a#2 := GetStructField(ColumnRef($subquery1.s#1) [STRUCT<a INT64, b INT64>], 0) \
             [INT64]"
        ),
        "{dump}"
    );

    let computed = resolved("SELECT STRUCT(1 AS a, 'x' AS b).*");
    assert!(
        computed.contains("ColumnRef($preproject.$struct#1)")
            && computed.contains("ProjectScan [$preproject.$struct#1]"),
        "a dot-star source that is not a column is computed once, in a $preproject scan \
         below the select's own projection, exactly as upstream records it:\n{computed}"
    );

    let two = resolved("SELECT STRUCT(1 AS a).*, (SELECT AS STRUCT 2 AS b, 3 AS c).*");
    assert!(
        two.contains("ProjectScan [$preproject.$struct#1, $preproject.$struct#5]"),
        "both sources land in one $preproject scan on the select's own spine; a later source's \
         subquery resolving must not steal an earlier source's pending computed column into its \
         own scan chain:\n{two}"
    );
}

#[test]
fn dot_star_rejections_match_the_service_word_for_word() {
    for (sql, want) in [
        (
            "SELECT key.* FROM (SELECT 1 AS key)",
            "Dot-star is not supported for type INT64 at [1:8]",
        ),
        (
            "SELECT arr.* FROM (SELECT [1,2] AS arr)",
            "Dot-star is not supported for type ARRAY<INT64> at [1:8]",
        ),
        (
            "SELECT STRUCT(8 AS a).* EXCEPT (a)",
            "SELECT .* expands to zero columns after applying EXCEPT at [1:8]",
        ),
    ] {
        assert_eq!(
            err(sql).bigquery_string(),
            want,
            "the service's own words for {sql} (dry runs, 2026-07-31; dot-star EXCEPT remeasured 2026-09-15)"
        );
    }
}

#[test]
fn bigquery_rejects_braced_constructors_at_the_analyzer_feature_gate() {
    for sql in [
        "SELECT {a: 1}",
        "SELECT NEW x {a: 1}",
        "SELECT STRUCT {a: 1}",
        "SELECT STRUCT<x INT64> {x: 1}",
        "SELECT UPDATE(x) {a: 1}",
    ] {
        assert_eq!(
            err(sql).upstream_string(),
            "ERROR: Braced constructors are not supported [at 1:8]",
            "{sql}",
        );
    }
    assert_analysis_error(&["SELECT NEW x(1)", "SELECT NEW a.b(1 AS x)"]);
}

#[test]
fn unexpected_braced_suffix_is_an_analysis_error_after_parsing() {
    let sql = "SELECT (STRUCT(1 AS x)){x: 2}";
    bigquerysql::parse(sql).unwrap();
    assert!(matches!(
        err(sql),
        bigquerysql::Error::Analysis {
            kind: bigquerysql::AnalysisKind::InvalidClauseArgument,
            ..
        }
    ));
}

#[test]
fn new_constructs_catalog_proto_fields_and_checks_the_descriptor_contract() {
    let dump = resolved(
        "SELECT NEW TestMessage(1 AS key, label, [1, 2] AS values, \
         'extension' AS (pkg.ext)) FROM t",
    );
    assert!(
        dump.contains("MakeProto(key := Literal(Int64(1)) [INT64]"),
        "{dump}"
    );
    assert!(
        dump.contains("label := ColumnRef(t.label#2) [STRING]"),
        "{dump}"
    );
    assert!(
        dump.contains("values := Literal(Array([Int64(1), Int64(2)])) [ARRAY<INT64>]"),
        "{dump}"
    );
    assert!(
        dump.contains("ext := Literal(String(\"extension\")) [STRING]"),
        "{dump}"
    );
    assert!(dump.contains("[`pkg.TestMessage`]"), "{dump}");

    for (sql, message) in [
        (
            "SELECT NEW TestMessage('x' AS label)",
            "Cannot construct proto pkg.TestMessage because required field key is missing",
        ),
        (
            "SELECT NEW TestMessage(1 AS key, 2 AS KEY)",
            "Constructor has duplicate column name `key`",
        ),
        (
            "SELECT NEW TestMessage(1 AS key, 2 AS nope)",
            "Argument 2 has name nope which is not a field in proto pkg.TestMessage",
        ),
        (
            "SELECT NEW TestMessage(1 + 2, 3 AS key)",
            "Cannot construct proto because argument 1 does not have an alias",
        ),
        (
            "SELECT NEW INT64(1 AS key)",
            "NEW constructors are not allowed for type INT64",
        ),
    ] {
        let error = err(sql);
        assert!(error.message().contains(message), "{sql}: {error:?}");
    }
}

#[test]
fn proto_field_access_retains_regular_extension_and_presence_descriptors() {
    let dump = resolved(
        "SELECT \
         (NEW TestMessage(1 AS key, 'x' AS label)).label, \
         (NEW TestMessage(1 AS key)).has_label, \
         (NEW TestMessage(1 AS key, 'x' AS (pkg.ext))).(pkg.ext)",
    );
    assert!(
        dump.contains("GetProtoField(MakeProto(key := Literal(Int64(1)) [INT64], label := Literal(String(\"x\")) [STRING]) [`pkg.TestMessage`], label) [STRING]"),
        "{dump}"
    );
    assert!(dump.contains(", label, has_bit) [BOOL]"), "{dump}");
    assert!(dump.contains(", ext) [STRING]"), "{dump}");

    let error = err("SELECT (NEW TestMessage(1 AS key)).missing");
    assert!(
        error
            .message()
            .contains("Protocol buffer pkg.TestMessage does not have a field called missing"),
        "{error:?}"
    );
    let error = err("SELECT (NEW TestMessage(1 AS key)).(pkg.missing)");
    assert!(
        error
            .message()
            .contains("Extension pkg.missing not found for protocol buffer pkg.TestMessage"),
        "{error:?}"
    );
    let error = err("SELECT (NEW TestMessage(1 AS key)).has_values");
    assert!(
        error
            .message()
            .contains("field values is repeated, so has_values is not allowed"),
        "{error:?}"
    );
}

#[test]
fn catalog_enum_literals_resolve_from_names_and_numbers() {
    let dump = resolved(
        "SELECT \
         CAST('TESTENUM1' AS TestEnum), \
         CAST(0 AS TestEnum), \
         ARRAY<TestEnum>['TESTENUM0', 1], \
         SAFE_CAST('NO_SUCH_VALUE' AS TestEnum)",
    );
    assert!(
        dump.matches("Literal(Enum(1), has_explicit_type) [`googlesql_test.TestEnum`]")
            .count()
            >= 1,
        "{dump}"
    );
    assert!(
        dump.contains("Literal(Enum(0), has_explicit_type) [`googlesql_test.TestEnum`]"),
        "{dump}"
    );
    assert!(
        dump.contains(
            "Literal(Array([Enum(0), Enum(1)]), has_explicit_type) \
             [ARRAY<`googlesql_test.TestEnum`>]"
        ),
        "{dump}"
    );
    assert!(
        dump.contains("Literal(Null, has_explicit_type) [`googlesql_test.TestEnum`]"),
        "{dump}"
    );
    assert_eq!(
        err("SELECT ARRAY<TestEnum>[2]").bigquery_string(),
        "Could not cast literal 2 to type googlesql_test.TestEnum at [1:24]",
        "an enum number the descriptor does not hold is upstream's own coercion failure, placed at \
         the array element the written type coerces, and the target is spelled unbackticked. \
         BigQuery has no proto enums, so upstream is the only reference for this row"
    );

    let invalid = resolved("SELECT CAST('testenum1' AS TestEnum)");
    assert!(
        invalid
            .contains("Cast(Literal(String(\"testenum1\")) [STRING]) [`googlesql_test.TestEnum`]"),
        "{invalid}"
    );
}

#[test]
fn bigquery_rejects_replace_fields_at_the_analyzer_feature_gate() {
    for sql in [
        "SELECT REPLACE_FIELDS(p, 1 AS a)",
        "SELECT REPLACE_FIELDS(p, 1 AS a.b, 2 AS c.(d.e))",
        "SELECT REPLACE_FIELDS(p, 1 AS (a.b).c)",
        "SELECT REPLACE_FIELDS(p, 1 AS a[OFFSET(0)])",
    ] {
        assert_eq!(
            err(sql).upstream_string(),
            "ERROR: REPLACE_FIELDS() is not supported [at 1:8]",
            "{sql}",
        );
    }
}

#[test]
fn an_extension_names_its_message_in_parts_and_never_its_whole_name_as_one_identifier() {
    for sql in [
        "SELECT p.(pkg.ext) FROM protos",
        "SELECT p.(`pkg`.ext) FROM protos",
        "SELECT p.(pkg.Holder.scoped) FROM protos",
        "SELECT p.(`pkg.Holder`.scoped) FROM protos",
    ] {
        assert!(
            resolved(sql).contains("GetProtoField"),
            "{sql} names an extension the way upstream's FindExtensionFieldDescriptor accepts: \
             every identifier written separately, or the declaring message quoted whole and the \
             field name written apart from it"
        );
    }

    assert_upstream_replies_with_evidence(
        &[
            (
                "SELECT p.(`pkg.ext`) FROM protos",
                "ERROR: Specifying the fully qualified extension name as a quoted identifier is \
                 disallowed: `pkg.ext` [at 1:11]",
            ),
            (
                "SELECT p.(`pkg.Holder.scoped`) FROM protos",
                "ERROR: Specifying the fully qualified extension name as a quoted identifier is \
                 disallowed: `pkg.Holder.scoped` [at 1:11]",
            ),
            (
                "SELECT (NEW TestMessage(1 AS key, 'x' AS (`pkg.ext`))).key",
                "ERROR: Specifying the fully qualified extension name as a quoted identifier is \
                 disallowed: `pkg.ext` [at 1:43]",
            ),
        ],
        "upstream refuses the whole extension name written as one quoted identifier, in this \
         sentence and at the path's own position: `googlesql-frontend` under `CATALOG_SAMPLE` \
         answers `Specifying the fully qualified extension name as a quoted identifier is \
         disallowed: `googlesql_test.int_top_level_extension` [at 1:21]` for SELECT \
         KitchenSink.(`googlesql_test.int_top_level_extension`) FROM TestTable",
    );
}

use super::{assert_service_replies, assert_upstream_replies, err, resolved};
use bigquerysql::AnalysisKind;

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

    // A dot-star source that is not a column is computed once, in a $preproject scan below the
    // select's own projection.
    let computed = resolved("SELECT STRUCT(1 AS a, 'x' AS b).*");
    assert!(
        computed.contains("ColumnRef($preproject.$struct#1)")
            && computed.contains("ProjectScan [$preproject.$struct#1]"),
        "{computed}"
    );

    // A later source's subquery must not take an earlier source's pending column into its own
    // scan chain, so both land in one $preproject scan.
    let two = resolved("SELECT STRUCT(1 AS a).*, (SELECT AS STRUCT 2 AS b, 3 AS c).*");
    assert!(
        two.contains("ProjectScan [$preproject.$struct#1, $preproject.$struct#5]"),
        "{two}"
    );
}

#[test]
fn dot_star_rejections_match_bigquery() {
    assert_service_replies(&[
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
    ]);
}

#[test]
fn braced_constructors_are_refused_at_the_feature_gate() {
    assert_upstream_replies(&[
        (
            "SELECT {a: 1}",
            "ERROR: Braced constructors are not supported [at 1:8]",
        ),
        (
            "SELECT NEW x {a: 1}",
            "ERROR: Braced constructors are not supported [at 1:8]",
        ),
        (
            "SELECT STRUCT {a: 1}",
            "ERROR: Braced constructors are not supported [at 1:8]",
        ),
        (
            "SELECT STRUCT<x INT64> {x: 1}",
            "ERROR: Braced constructors are not supported [at 1:8]",
        ),
        (
            "SELECT UPDATE(x) {a: 1}",
            "ERROR: Braced constructors are not supported [at 1:8]",
        ),
        ("SELECT NEW x(1)", "ERROR: Type not found: x [at 1:12]"),
        (
            "SELECT NEW a.b(1 AS x)",
            "ERROR: Type not found: a.b [at 1:12]",
        ),
    ]);
}

#[test]
fn an_unexpected_braced_suffix_is_refused_after_parsing() {
    let sql = "SELECT (STRUCT(1 AS x)){x: 2}";
    bigquerysql::parse(sql).unwrap();
    assert_upstream_replies(&[(
        sql,
        "ERROR: Syntax error: Unexpected braced constructor [at 1:24]",
    )]);
    assert_eq!(
        err(sql).analysis_kind(),
        Some(AnalysisKind::InvalidClauseArgument)
    );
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

    assert_upstream_replies(&[
        (
            "SELECT NEW TestMessage('x' AS label)",
            "ERROR: Cannot construct proto pkg.TestMessage because required field key is \
             missing [at 1:12]",
        ),
        (
            "SELECT NEW TestMessage(1 AS key, 2 AS KEY)",
            "ERROR: Constructor has duplicate column name `key` so constructing proto field \
             pkg.TestMessage.key is ambiguous [at 1:34]",
        ),
        (
            "SELECT NEW TestMessage(1 AS key, 2 AS nope)",
            "ERROR: Argument 2 has name nope which is not a field in proto pkg.TestMessage \
             [at 1:34]",
        ),
        (
            "SELECT NEW TestMessage(1 + 2, 3 AS key)",
            "ERROR: Cannot construct proto because argument 1 does not have an alias to match \
             to a field name [at 1:24]",
        ),
        (
            "SELECT NEW INT64(1 AS key)",
            "ERROR: NEW constructors are not allowed for type INT64 [at 1:12]",
        ),
    ]);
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

    assert_upstream_replies(&[
        (
            "SELECT (NEW TestMessage(1 AS key)).missing",
            "ERROR: Protocol buffer pkg.TestMessage does not have a field called missing \
             [at 1:36]",
        ),
        (
            "SELECT (NEW TestMessage(1 AS key)).(pkg.missing)",
            "ERROR: Extension pkg.missing not found for protocol buffer pkg.TestMessage \
             [at 1:37]",
        ),
        (
            "SELECT (NEW TestMessage(1 AS key)).has_values",
            "ERROR: Protocol buffer pkg.TestMessage field values is repeated, so has_values is \
             not allowed [at 1:36]",
        ),
    ]);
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
    // An enum number the descriptor lacks fails at the element, its type spelled unbackticked.
    assert_upstream_replies(&[(
        "SELECT ARRAY<TestEnum>[2]",
        "ERROR: Could not cast literal 2 to type googlesql_test.TestEnum [at 1:24]",
    )]);

    let invalid = resolved("SELECT CAST('testenum1' AS TestEnum)");
    assert!(
        invalid
            .contains("Cast(Literal(String(\"testenum1\")) [STRING]) [`googlesql_test.TestEnum`]"),
        "{invalid}"
    );
}

#[test]
fn replace_fields_is_refused_at_the_feature_gate() {
    assert_upstream_replies(&[
        (
            "SELECT REPLACE_FIELDS(p, 1 AS a)",
            "ERROR: REPLACE_FIELDS() is not supported [at 1:8]",
        ),
        (
            "SELECT REPLACE_FIELDS(p, 1 AS a.b, 2 AS c.(d.e))",
            "ERROR: REPLACE_FIELDS() is not supported [at 1:8]",
        ),
        (
            "SELECT REPLACE_FIELDS(p, 1 AS (a.b).c)",
            "ERROR: REPLACE_FIELDS() is not supported [at 1:8]",
        ),
        (
            "SELECT REPLACE_FIELDS(p, 1 AS a[OFFSET(0)])",
            "ERROR: REPLACE_FIELDS() is not supported [at 1:8]",
        ),
    ]);
}

// Every identifier written separately, or the declaring message quoted whole with the field
// apart, names an extension; the whole name as one quoted identifier does not.
#[test]
fn an_extension_path_is_written_in_parts() {
    for sql in [
        "SELECT p.(pkg.ext) FROM protos",
        "SELECT p.(`pkg`.ext) FROM protos",
        "SELECT p.(pkg.Holder.scoped) FROM protos",
        "SELECT p.(`pkg.Holder`.scoped) FROM protos",
    ] {
        let dump = resolved(sql);
        assert!(dump.contains("GetProtoField"), "{sql}:\n{dump}");
    }

    assert_upstream_replies(&[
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
    ]);
}

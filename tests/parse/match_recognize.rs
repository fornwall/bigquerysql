use crate::support::{
    assert_parse_errors, assert_parses, dump, renders_and_drops_on_a_small_stack,
};
use bigquerysql::parse;

fn pattern(p: &str) -> String {
    format!(
        "SELECT * FROM t MATCH_RECOGNIZE(ORDER BY k MEASURES max(v) AS m \
         PATTERN ( {p} ) DEFINE a AS true)"
    )
}

#[test]
fn match_recognize_follows_every_table_operand() {
    const CLAUSE: &str =
        "MATCH_RECOGNIZE(ORDER BY a MEASURES max(A.b) AS m PATTERN (A) DEFINE A AS true)";
    assert_parses(&[
        &format!("SELECT * FROM t {CLAUSE}"),
        &format!("SELECT * FROM t inner_alias {CLAUSE}"),
        &format!("SELECT * FROM tvf() {CLAUSE}"),
        &format!("SELECT * FROM (SELECT * FROM t) AS u {CLAUSE}"),
        &format!("SELECT * FROM (t1 INNER JOIN t2 ON t1.a = t2.b) {CLAUSE}"),
        &format!("SELECT * FROM t1 INNER JOIN t2 {CLAUSE}"),
        &format!("SELECT 1 |> {CLAUSE}"),
        &format!("SELECT * FROM t {CLAUSE} TABLESAMPLE SYSTEM (1 ROWS)"),
        &format!("SELECT * FROM t TABLESAMPLE SYSTEM (1 ROWS) {CLAUSE}"),
        &format!("SELECT * FROM t {CLAUSE} {CLAUSE}"),
    ]);
}

#[test]
fn after_match_skip_takes_both_targets() {
    const HEAD: &str = "SELECT * FROM t MATCH_RECOGNIZE(ORDER BY k MEASURES max(v) AS m ";
    const TAIL: &str = " PATTERN ( a ) DEFINE a AS true)";
    assert_parses(&[
        &format!("{HEAD}AFTER MATCH SKIP PAST LAST ROW{TAIL}"),
        &format!("{HEAD}AFTER MATCH SKIP TO NEXT ROW{TAIL}"),
    ]);
}

#[test]
fn the_pattern_language_parses() {
    assert_parses(
        &[
            "",
            "|",
            "| |a||b| |c|",
            "||||||",
            "( )",
            "( ( ( ) ) )",
            "( ()() | ( ()() ) )",
            "()|()|()a()|()|b| ()() |c| ()",
            "A? (A B)+ `b`* a?? `A`+? (A|b)*?",
            "A{,} (A B){?,} `b`{@p,} a{,1} `A`{,@p} (A|b){?,@p} (a){@q} `b`{?}",
            "A{,}? (A B){?,}? `b`{@p,}? a{,1}? `A`{,@p}? (A|b){?,@p}?",
            "( a? )?",
            "( (a b)? )?",
            "(()?)?",
            "`^` ^ (^`^`)+ | ($)+? $ `$`",
            "^^^$$$^^$$",
            "$ a",
            "$$ a",
        ]
        .map(pattern)
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>(),
    );
}

#[test]
fn a_long_pattern_chain_is_flat_and_a_deep_one_is_the_depth_error() {
    let terms = std::iter::repeat_n("a", 5_000).collect::<Vec<_>>();
    for separator in [" ", "|"] {
        let sql = pattern(&terms.join(separator));
        assert_parses(&[&sql]);

        let dump = dump(&sql);
        assert_eq!(
            dump.matches("RowPatternOperation").count(),
            1,
            "a {separator:?} chain did not flatten",
        );
        assert_eq!(dump.matches("RowPatternVariable").count(), terms.len());

        let stmt = parse(&sql).expect("a long chain parses");
        assert!(stmt == stmt.clone(), "a clone of a long chain differs");
        renders_and_drops_on_a_small_stack(vec![stmt], 5_000 * 10, false);
    }
    assert_parse_errors(&[&pattern(&format!(
        "{}a{}",
        "(".repeat(200),
        ")".repeat(200)
    ))]);
}

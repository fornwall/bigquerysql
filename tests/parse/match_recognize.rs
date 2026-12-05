use crate::support::{
    assert_parse_error_messages, assert_parse_errors, assert_parses, dump,
    renders_and_drops_on_a_small_stack,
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
fn no_table_path_expression_suffix_may_follow_the_clause() {
    const CLAUSE: &str =
        "match_recognize(ORDER BY a MEASURES max(A.b) AS m PATTERN (A) DEFINE A AS true)";
    assert_parse_error_messages(&[
        (
            &format!("select * from t {CLAUSE} as outer_alias PIVOT"),
            "ERROR: Syntax error: Expected end of input but got keyword PIVOT [at 1:112]",
        ),
        (
            &format!("select * from t {CLAUSE} as outer_alias FOR SYSTEM TIME"),
            "ERROR: Syntax error: Expected end of input but got keyword FOR [at 1:112]",
        ),
        (
            &format!("select * from t {CLAUSE} as outer_alias WITH OFFSET"),
            "ERROR: Syntax error: Expected end of input but got keyword WITH [at 1:112]",
        ),
    ]);
}

#[test]
fn the_required_clauses_name_themselves_when_missing() {
    const HEAD: &str = "select * from t match_recognize(";
    assert_parse_error_messages(&[
        (
            &format!("{HEAD}MEASURES max(A.x) AS m PATTERN (A) DEFINE A AS x)"),
            "ERROR: Syntax error: Expected keyword ORDER but got keyword MEASURES [at 1:33]",
        ),
        (
            &format!("{HEAD}ORDER BY c PATTERN (A) DEFINE A AS x)"),
            "ERROR: Syntax error: Expected keyword MEASURES but got keyword PATTERN [at 1:44]",
        ),
        (
            &format!("{HEAD}ORDER BY c MEASURES max(A.x) AS m DEFINE A AS x)"),
            "ERROR: Syntax error: Expected keyword PATTERN but got keyword DEFINE [at 1:67]",
        ),
        (
            &format!("{HEAD}ORDER BY c MEASURES max(A.x) AS m PATTERN (A))"),
            "ERROR: Syntax error: Expected keyword DEFINE but got \")\" [at 1:78]",
        ),
        (
            &format!("{HEAD}ORDER BY c MEASURES max(A.x) AS m PATTERN A DEFINE A AS x)"),
            "ERROR: Syntax error: Expected \"(\" but got identifier \"A\" [at 1:75]",
        ),
        (
            "select * from t match_recognize OPTIONS(a=1) (ORDER BY c)",
            "ERROR: Syntax error: Expected \"(\" but got keyword OPTIONS [at 1:33]",
        ),
        (
            &format!("{HEAD}ORDER BY c MEASURES min(x) m PATTERN (A) DEFINE A AS x)"),
            "ERROR: Syntax error: Expected keyword AS but got identifier \"m\" [at 1:60]",
        ),
        (
            &format!("{HEAD}ORDER BY c MEASURES min(x) AS m PATTERN (A) DEFINE A true)"),
            "ERROR: Syntax error: Expected keyword AS but got keyword TRUE [at 1:86]",
        ),
    ]);
}

#[test]
fn after_match_skip_takes_both_targets_and_names_them_when_wrong() {
    const HEAD: &str = "SELECT * FROM t MATCH_RECOGNIZE(ORDER BY k MEASURES max(v) AS m ";
    const TAIL: &str = " PATTERN ( a ) DEFINE a AS true)";
    assert_parses(&[
        &format!("{HEAD}AFTER MATCH SKIP PAST LAST ROW{TAIL}"),
        &format!("{HEAD}AFTER MATCH SKIP TO NEXT ROW{TAIL}"),
    ]);
    assert_parse_error_messages(&[
        (
            &format!("{HEAD}AFTER MATCH SKIP ALL{TAIL}"),
            "ERROR: Syntax error: Expected keyword PAST or keyword TO but got keyword ALL [at 1:82]",
        ),
        (
            &format!("{HEAD}AFTER MATCH SKIP TO END{TAIL}"),
            "ERROR: Syntax error: Expected keyword NEXT but got keyword END [at 1:85]",
        ),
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
        ]
        .map(pattern)
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>(),
    );

    assert_parse_error_messages(&[
        (
            &pattern("?"),
            "ERROR: Syntax error: Expected \")\" or \"|\" or || but got \"?\" [at 1:75]",
        ),
        (
            &pattern("^+ a"),
            "ERROR: Syntax error: Expected \")\" or \"|\" or || but got \"+\" [at 1:76]",
        ),
        (
            &pattern("(A|+)"),
            "ERROR: Syntax error: Expected \")\" or \"|\" or || but got \"+\" [at 1:78]",
        ),
        (
            &pattern("(A B)+*"),
            "ERROR: Syntax error: Expected \")\" or \"|\" or || but got \"*\" [at 1:81]",
        ),
        (
            &pattern("(A B){3}?"),
            "ERROR: Syntax error: Expected \")\" or \"|\" or || but got \"?\" [at 1:83]",
        ),
        (
            &pattern("(A B)**"),
            "ERROR: Syntax error: Expected \")\" or \"|\" or || but got \"**\" [at 1:80]",
        ),
    ]);
}

#[test]
fn quantifier_bounds_are_literals_or_parameters() {
    let pattern = |p: &str| pattern(&format!("a{p}"));
    assert_parse_error_messages(&[
        (
            &pattern("{}"),
            "ERROR: Syntax error: Expected \",\" but got \"}\" [at 1:77]",
        ),
        (
            &pattern("{a}"),
            "ERROR: Syntax error: Expected \",\" but got identifier \"a\" [at 1:77]",
        ),
        (
            &pattern("{-1}"),
            "ERROR: Syntax error: Expected \",\" but got \"-\" [at 1:77]",
        ),
        (
            &pattern("{1+1}"),
            "ERROR: Syntax error: Expected \",\" but got \"+\" [at 1:78]",
        ),
        (
            &pattern("{1,2,3}"),
            "ERROR: Syntax error: Expected \"}\" but got \",\" [at 1:80]",
        ),
    ]);
}

#[test]
fn an_anchor_is_a_bare_dollar_and_a_macro_token_is_not_one() {
    assert_parses(&[&pattern("$ a"), &pattern("$$ a"), &pattern("^^^$$$^^$$")]);
    assert_parse_error_messages(&[
        (
            &pattern("$a"),
            "ERROR: Syntax error: Expected \")\" or \"|\" or || but got \"$a\" [at 1:75]",
        ),
        (
            &pattern("$1"),
            "ERROR: Syntax error: Expected \")\" or \"|\" or || but got \"$1\" [at 1:75]",
        ),
    ]);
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

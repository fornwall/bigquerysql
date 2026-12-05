use crate::nestings::ParseRoot;
use crate::sink::Sink;
use crate::support::{assert_accepts, assert_parses, assert_rejects};
use bigquerysql::ErrorKind;
use bigquerysql::ast::visit::Visitable as _;

#[test]
fn every_script_block_the_script_root_accepts() {
    assert_accepts(
        ParseRoot::Script,
        &[
            "BEGIN",
            "BEGIN TRANSACTION;",
            "BEGIN READ ONLY;",
            "BEGIN SELECT EXCEPTION, ERROR FROM Foo.Bar; END;",
            "CASE WHEN 1 THEN END CASE",
            "WHILE LOOP DO LOOP END LOOP; END WHILE",
            "WHILE DO DO END WHILE;",
            "SELECT Key AS REPEAT FROM KeyValue AS UNTIL;",
            "FOR x IN (WITH d AS (SELECT 1) SELECT * FROM d) DO SELECT x; END FOR;",
        ],
    );
}

#[test]
fn every_script_block_the_parser_accepts() {
    assert_parses(&[
        "CREATE PROCEDURE p() BEGIN FOR x IN ((TABLE t)) DO SELECT 1; END FOR; END",
        "CREATE PROCEDURE p() BEGIN FOR x IN (SELECT 1) DO SELECT 1; END FOR; END",
    ]);
}

#[test]
fn a_long_script_parses_clones_compares_renders_and_drops() {
    use bigquerysql::parse_script;

    let long: String = "SELECT 1;\n".repeat(100_000);
    let script = parse_script(&long).expect("a long script parses");
    assert_eq!(script.statements.len(), 100_000);

    let clone = script.clone();
    assert!(clone == script, "a clone of a long script differs");

    let mut sink = Sink(0);
    std::fmt::write(&mut sink, format_args!("{script:?}")).expect("Debug renders");
    assert!(sink.0 > 0);

    assert_eq!(
        script
            .debug_string(&long)
            .lines()
            .filter(|l| l.contains("QueryStatement"))
            .count(),
        100_000
    );
    drop(clone);
    drop(script);
}

#[test]
fn a_deeply_nested_script_hits_the_depth_guard_instead_of_the_stack() {
    let block = format!(
        "{}SELECT 1;{}",
        "BEGIN ".repeat(10_000),
        " END;".repeat(10_000)
    );
    let if_stmt = format!(
        "{}SELECT 1;{}",
        "IF TRUE THEN ".repeat(10_000),
        " END IF;".repeat(10_000)
    );
    let labelled = format!(
        "{}SELECT 1;{}",
        "l: LOOP ".repeat(10_000),
        " END LOOP;".repeat(10_000)
    );
    assert_rejects(
        ParseRoot::Script,
        ErrorKind::Parse,
        &[&block, &if_stmt, &labelled],
    );
}

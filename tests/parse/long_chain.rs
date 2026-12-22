use crate::nestings::{Parsed, nest, parse_as};
use crate::sink::Sink;
use bigquerysql::ast::visit::Visitable as _;
use bigquerysql::parse;
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hash as _};

/// A start symbol, and SQL whose length does not nest: its chains and lists are read, copied and
/// dropped in loops.
const CHAINS: &str = "\
statement SELECT 1«+1»
statement SELECT 1«<<1»
statement SELECT (1)«[0]»
statement SELECT 1«::INT64»
statement SELECT (x)«.f»
statement SELECT (x)«.(f)»
statement SELECT x«{}»
statement SELECT (x)«.f()»
statement SELECT (x)«.f() OVER ()»
statement SELECT x« IS LABELED a»
statement SELECT x« IS UNKNOWN»
statement SELECT 1 FROM t«, t»
statement SELECT 1« |> WHERE true»
statement SELECT * FROM (SELECT 1« |> WHERE true»)
statement SELECT 1 x« |> JOIN t ON true»
statement select 1 from t group by x«, x»
statement select 1 |> AGGREGATE x«, count(*) ASC» GROUP AND ORDER BY x«, x AS y NULLS FIRST»,
statement SELECT * FROM t MATCH_RECOGNIZE(ORDER BY k MEASURES max(v) AS m PATTERN ( a« a» ) DEFINE a AS true)
statement SELECT * FROM t MATCH_RECOGNIZE(ORDER BY k MEASURES max(v) AS m PATTERN ( a«|a» ) DEFINE a AS true)
statement GRAPH g MATCH (a)«-(a)» RETURN *
statement GRAPH g MATCH (a)«, (a)» RETURN *
statement GRAPH g RETURN 1 AS x« NEXT RETURN 1 AS x»
statement GRAPH g MATCH (a IS L«|L») RETURN *
statement GRAPH g INSERT (a)«-[e]->(a)»
statement GRAPH g INSERT (a)«, (a)»
script SELECT 1;«SELECT 1;»
";

#[test]
fn a_long_chain_needs_no_more_stack_than_a_short_one() {
    std::thread::scope(|scope| {
        for (root, template) in CHAINS.lines().filter_map(|line| line.split_once(' ')) {
            scope.spawn(move || check_chain(root, template));
        }
    });
}

fn check_chain(root: &str, template: &'static str) {
    let parse = |links| parse_as(root, &nest(template, links)).unwrap();
    let tree = parse(50_000);
    tree.hash(&mut DefaultHasher::new());
    assert!(tree == tree.clone(), "{template}");
    let (plain, dumped, pretty) = (parse(10_000), parse(2_000), parse(300));
    let render = move || {
        let mut sink = Sink(0);
        write!(sink, "{plain:?}").unwrap();
        assert!(sink.0 > 10_000 * 20, "{template}");
        if let Parsed::Statement(statement) = &plain {
            assert!(statement.descendants().count() > 10_000, "{template}");
        }
        let dump = dumped.debug_string(&nest(template, 2_000));
        assert!(dump.lines().count() > 2_000, "{template}");
        let mut sink = Sink(0);
        write!(sink, "{pretty:#?}").unwrap();
        assert!(sink.0 > 300 * 20, "{template}");
    };
    let thread = std::thread::Builder::new().stack_size(128 * 1024);
    thread.spawn(render).unwrap().join().unwrap();
}

#[test]
fn a_row_pattern_of_one_operator_is_one_node() {
    for separator in [" ", "|"] {
        let sql = format!(
            "SELECT * FROM t MATCH_RECOGNIZE(ORDER BY k MEASURES max(v) AS m \
             PATTERN ( {} ) DEFINE a AS true)",
            vec!["a"; 5_000].join(separator)
        );
        let tree = parse(&sql).unwrap().debug_string(&sql);
        assert_eq!(tree.matches("RowPatternOperation").count(), 1);
        assert_eq!(tree.matches("RowPatternVariable").count(), 5_000);
    }
}

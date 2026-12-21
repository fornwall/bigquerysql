use bigquerysql::ast::visit::Visitable as _;
use bigquerysql::{Error, ast, parse, parse_expression, parse_script, parse_type};

/// Productions that nest in themselves: a name, the most levels the parser accepts, the start
/// symbol, and SQL for [`nest`].
const NESTINGS: &str = "\
paren 126 statement SELECT «(»1«)»
function_hint 126 statement SELECT «ABS(1) @{h=»1«}»
call_arguments 126 statement SELECT «CONCAT('x', 'y', »'x'«)»
right_add 63 statement SELECT «1 + (»1«)»
right_shift 63 statement SELECT «1 << (»1«)»
right_concat 63 statement SELECT «'x' || (»'x'«)»
right_and 63 statement SELECT «true AND (»true«)»
right_or 63 statement SELECT «true OR (»true«)»
between_low 63 statement SELECT «TRUE BETWEEN (»TRUE«) AND TRUE»
between_high 63 statement SELECT «TRUE BETWEEN FALSE AND (»TRUE«)»
not_between_low 63 statement SELECT «TRUE NOT BETWEEN (»TRUE«) AND TRUE»
in_list 126 statement SELECT «TRUE IN (FALSE, »TRUE«)»
not_in_list 126 statement SELECT «TRUE NOT IN (FALSE, »TRUE«)»
in_subquery 63 statement SELECT «TRUE IN (SELECT »TRUE«)»
in_unnest 63 statement SELECT «TRUE IN UNNEST([»TRUE«])»
in_graph 63 statement SELECT «TRUE IN { GRAPH g RETURN »TRUE« AS c }»
like_operand 63 statement SELECT «'x' LIKE IF(»TRUE«, 'x', 'y')»
quantified_like 63 statement SELECT «CAST('x' LIKE ANY (»'x'«) AS STRING)»
quantified_comparison 126 statement SELECT «TRUE = ANY (FALSE, »TRUE«)»
is_distinct_from 63 statement SELECT «TRUE IS DISTINCT FROM (»TRUE«)»
mixed_hint_subquery 42 statement SELECT «ABS(1) @{h=(SELECT »1«)}»
order_by_subquery 63 statement «SELECT 1 ORDER BY (»SELECT 1«)»
array_constructor 127 statement SELECT «[»«]»
mixed_right_subquery 42 statement SELECT «1 + (SELECT »1«)»
mixed_hint_call 63 statement SELECT «ABS(1) @{h=COALESCE(»1«, 0)}»
mixed_struct_cast 63 statement SELECT «STRUCT(CAST(»1« AS INT64) AS f).f»
struct_tuple 126 statement SELECT «(»1«, 2)»
dot_star_subquery 63 statement «SELECT AS STRUCT (»SELECT AS STRUCT 1 AS x«).*»
star_replace_subquery 126 statement «SELECT * REPLACE(x + 1 AS x) FROM (»SELECT 1 AS x«)»
prefix 126 statement SELECT «NOT »1
expression_root 127 expression «(»1«)»
query_paren 125 statement SELECT «(»SELECT 1«)»
with 126 statement «WITH q AS (»SELECT 1«) SELECT 1»
table_paren 126 statement SELECT * FROM «(»SELECT 1«)»
parenthesized_join 126 statement SELECT * FROM «(»t« JOIN t ON true)»
nested_dml 127 statement UPDATE t SET «(UPDATE t SET »x=1«)»
subpipeline 127 statement SELECT 1 «|> FORK (»«)»
cast_type 125 statement SELECT CAST(x AS «ARRAY<»INT64«>»)
type_root 127 type «ARRAY<»INT64«>»
column_schema 127 statement CREATE TABLE t(c «ARRAY<»INT64«>»)
struct_column 127 statement CREATE TABLE t(c «STRUCT<f »INT64«>»)
struct_column_unnamed 127 statement CREATE TABLE t(c «STRUCT<»INT64«>»)
tvf 125 statement SELECT * FROM f(«TABLE f(»1«)»)
pipe_tvf 125 statement SELECT * FROM t |> CALL f(«TABLE f(»1«)»)
procedure 125 statement CREATE PROCEDURE p() BEGIN «BEGIN »SELECT 1; «END; »END
script 126 script «BEGIN »SELECT 1; «END; »
braced_value 126 statement SELECT «{a:»1«}»
braced_omitted 126 statement SELECT «{a: 1 b »{}«}»
new_braced_omitted 126 statement SELECT NEW T«{a: 1 b »{}«}»
graph_path 64 statement GRAPH g MATCH «(»a«)» RETURN *
graph_label_not 127 statement GRAPH g MATCH (a IS «!»%) RETURN *
graph_label_paren 127 statement GRAPH g MATCH (a IS «(»A«)») RETURN *
row_pattern 126 statement SELECT * FROM t MATCH_RECOGNIZE(ORDER BY k MEASURES max(v) AS m PATTERN ( «(»a«)» ) DEFINE a AS true)
consecutive_on 127 statement SELECT * FROM t« JOIN t»« ON true»
explain 126 statement «EXPLAIN »SELECT 1
alter_replica 128 statement ALTER TABLE t «ALTER REPLICA r »SET OPTIONS()
graph_exists_linear 42 statement GRAPH g MATCH (x WHERE «EXISTS { MATCH (a WHERE »true«) }») RETURN *
graph_exists_pattern 42 statement GRAPH g MATCH (x WHERE «EXISTS { (a WHERE »true«) }») RETURN *
graph_exists_block 42 statement GRAPH g MATCH (x WHERE «EXISTS { MATCH (a WHERE »true«) RETURN 1 AS v NEXT MATCH (b) RETURN 1 AS v }») RETURN *
resolved_graph_linear 42 statement GRAPH g MATCH (x WHERE «EXISTS { MATCH (a# WHERE »true«) }») RETURN 1 AS value
resolved_graph_pattern 42 statement GRAPH g MATCH (x WHERE «EXISTS { (a# WHERE »true«) }») RETURN 1 AS value
resolved_graph_block 42 statement GRAPH g MATCH (x WHERE «EXISTS { MATCH (a# WHERE »true«) RETURN 1 AS v NEXT MATCH (b#) RETURN 1 AS v }») RETURN 1 AS value
resolved_graph_pattern_where 63 statement GRAPH g MATCH (x WHERE «EXISTS { MATCH (a#) WHERE »true« }») RETURN 1 AS value
resolved_graph_path_where 41 statement GRAPH g MATCH (x WHERE «EXISTS { ((a#) WHERE »true«) }») RETURN 1 AS value
resolved_graph_array 42 statement GRAPH g RETURN «ARRAY_LENGTH(ARRAY { MATCH (a#) RETURN »1« AS c })» AS result
graph_array 42 statement SELECT «ARRAY_LENGTH(ARRAY { MATCH (a) RETURN »1« AS c })»
resolved_graph_call_array 31 statement GRAPH g RETURN «ABS(ARRAY_LENGTH(ARRAY { MATCH (a#) RETURN »1« AS c }))» AS result";

#[derive(Clone, Copy)]
pub(crate) struct Nesting {
    pub(crate) name: &'static str,
    pub(crate) depth: usize,
    pub(crate) root: &'static str,
    pub(crate) template: &'static str,
}

pub(crate) fn nestings() -> impl Iterator<Item = Nesting> {
    NESTINGS.lines().map(|line| {
        let mut fields = line.splitn(4, ' ');
        let mut field = || fields.next().expect("a nesting has four fields");
        Nesting {
            name: field(),
            depth: field().parse().expect("the depth is a number"),
            root: field(),
            template: field(),
        }
    })
}

pub(crate) fn nesting(name: &str) -> Nesting {
    nestings()
        .find(|nesting| nesting.name == name)
        .unwrap_or_else(|| panic!("no nesting is named {name}"))
}

impl Nesting {
    pub(crate) fn sql(&self, levels: usize) -> String {
        nest(self.template, levels)
    }

    pub(crate) fn parse(&self, sql: &str) -> Result<Parsed, Error> {
        parse_as(self.root, sql)
    }
}

pub(crate) fn parse_as(root: &str, sql: &str) -> Result<Parsed, Error> {
    Ok(match root {
        "statement" => Parsed::Statement(Box::new(parse(sql)?)),
        "expression" => Parsed::Expression(Box::new(parse_expression(sql)?)),
        "script" => Parsed::Script(Box::new(parse_script(sql)?)),
        "type" => Parsed::Type(Box::new(parse_type(sql)?)),
        _ => panic!("{root} is not a start symbol"),
    })
}

/// Repeats each `«…»` in `template` once a level. A `#` in it is the number of its level, where
/// the first `«…»` opens the levels, the outermost first, and a second closes them.
pub(crate) fn nest(template: &str, levels: usize) -> String {
    let mut sql = String::new();
    for (i, part) in template.split(['«', '»']).enumerate() {
        for n in 0..if i % 2 == 1 { levels } else { 1 } {
            let level = if i == 1 { levels - 1 - n } else { n };
            sql += &part.replace('#', &level.to_string());
        }
    }
    sql
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Parsed {
    Statement(Box<ast::Statement>),
    Expression(Box<ast::Expr>),
    Script(Box<ast::Script>),
    Type(Box<ast::Type>),
}

impl Parsed {
    pub(crate) fn debug_string(&self, sql: &str) -> String {
        match self {
            Self::Statement(node) => node.debug_string(sql),
            Self::Expression(node) => node.debug_string(sql),
            Self::Script(node) => node.debug_string(sql),
            Self::Type(node) => node.debug_string(sql),
        }
    }
}

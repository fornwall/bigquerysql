use crate::support::{assert_parse_errors, assert_parses};

#[test]
fn every_path_the_parser_accepts() {
    assert_parses(&[
        "select * from my-project.ds.t",
        "select * from my-project.ds.t JOIN other-project.ds.u USING (k)",
        "create table x-5-z as select * from a-3-b",
        "create table t like source-project.ds.t",
        "create external table t1-2 options (a=b)",
        "create materialized view p-b-c.d.mv as select 1",
        "alter table foo-bar-123 set options (a=b)",
        "drop snapshot table foo-567-bar.baz",
        "insert into project-987654321.a.b values (1)",
        "delete db-1-2.T where true",
        "update a-100.b.c set x=y",
        "merge into my-project-123.a.t using project-789-abc.b.s on t1 = s1 \
         when matched then delete",
        "select a.*",
        "select a.* except (b) from t",
        "select a.(b)",
        "select a.(b.c).d",
        "update t set a.(b) = 1",
    ]);
}

#[test]
fn every_path_the_parser_refuses() {
    assert_parse_errors(&[(
        "select * from a-b(1)",
        "Syntax error: Expected end of input but got \"(\" at [1:18]",
    )]);
}

#[test]
fn a_path_renders_as_a_value_and_as_syntax() {
    use bigquerysql::ast::visit::{Node, Visitable};
    use bigquerysql::parse;

    let path_of = |sql: &str| {
        parse(sql)
            .expect("should parse")
            .descendants()
            .find_map(Node::as_table_path)
            .expect("a table path")
            .clone()
    };

    let plain = path_of("SELECT * FROM proj.ds.tbl");
    assert_eq!(plain.to_sql(), "proj.ds.tbl");
    assert_eq!(plain.to_string(), "proj.ds.tbl");

    let quoted = path_of("SELECT * FROM `my project`.`select`");
    assert_eq!(quoted.to_sql(), "`my project`.`select`");
    assert_eq!(quoted.to_string(), "my project.select");

    assert_eq!(quoted.names[1].as_str(), "select");
    assert_eq!(quoted.names[1].to_string(), "select");

    let one = path_of("SELECT * FROM t");
    assert_eq!(one.to_sql(), "t");
    assert_eq!(one.to_string(), "t");
}

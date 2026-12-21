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

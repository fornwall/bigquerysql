#[test]
fn a_path_renders_as_a_value_and_as_syntax() {
    use bigquerysql::ast::visit::{Node, Visitable};
    use bigquerysql::parse;

    for (sql, literal, text) in [
        ("SELECT * FROM proj.ds.tbl", "proj.ds.tbl", "proj.ds.tbl"),
        (
            "SELECT * FROM `my project`.`select`",
            "`my project`.`select`",
            "my project.select",
        ),
        ("SELECT * FROM t", "t", "t"),
    ] {
        let tree = parse(sql).expect("should parse");
        let path = tree.descendants().find_map(Node::as_table_path);
        let path = path.expect("a table path");
        assert_eq!(path.to_sql(), literal);
        assert_eq!(path.to_string(), text);
    }
}

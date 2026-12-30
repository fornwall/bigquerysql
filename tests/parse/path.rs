#[test]
fn a_path_renders_as_a_value_and_as_syntax() {
    use bigquerysql::ast::visit::Visitable;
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
        let path = tree.as_node().catalog_paths()[0];
        assert_eq!(path.to_sql(), literal);
        assert_eq!(path.to_string(), text);
    }
}

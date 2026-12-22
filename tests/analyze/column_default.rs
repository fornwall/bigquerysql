/// `case` is a column type and a default value.
pub(crate) fn calling(case: &str) -> String {
    let (ty, default) = case.split_once(' ').expect("a type and a value");
    format!("CREATE TABLE t (a {ty} DEFAULT {default})")
}

/// Repeats each `«…»` in `template` once a level, the first outermost first and the second
/// innermost first. A `#` in it is the number of its level.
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

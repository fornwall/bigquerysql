use crate::bigquery::name_parts;

/// The error for a connection name without a project or location.
pub(crate) fn connection_name_error(name_path: &[String]) -> Option<String> {
    match name_parts(name_path).as_slice() {
        [only] => Some(format!(
            "connection name \"{only}\" cannot be resolved: cannot determine project name or \
             location."
        )),
        _ => None,
    }
}

/// The error for the dataset name `name_path`, of which every part but the last is the project.
pub(crate) fn dataset_name_error(name_path: &[String]) -> Option<String> {
    let parts = name_parts(name_path);
    let (dataset, project) = parts.split_last()?;
    let project = project.join(".");
    let domain_and_id = project.split_once(':');
    if dataset.contains(':') || domain_and_id.is_some_and(|(domain, _)| !domain.contains('.')) {
        return Some(format!(
            "Project name needs to be separated by dot from dataset name, not by colon in \
             Dataset name \"{}\".",
            parts.join(".")
        ));
    }
    if parts.len() == 1 {
        return None;
    }
    let id = domain_and_id.map_or(project.as_str(), |(_, id)| id);
    let is_valid = !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    (!is_valid).then(|| invalid_project_id(&project))
}

fn invalid_project_id(project: &str) -> String {
    format!(
        "Invalid project ID '{project}'. Project IDs must contain 6-63 lowercase letters, digits, \
         or dashes. Some project IDs also include domain name separated by a colon. IDs must \
         start with a letter and may not end with a dash."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_string()).collect()
    }

    fn error(parts: &[&str]) -> String {
        dataset_name_error(&path(parts)).unwrap_or_else(|| panic!("{parts:?} should be rejected"))
    }

    #[test]
    fn only_a_one_part_connection_name_is_rejected() {
        assert_eq!(
            connection_name_error(&path(&["admin_conn_bare"])).as_deref(),
            Some(
                "connection name \"admin_conn_bare\" cannot be resolved: cannot determine project \
                 name or location."
            )
        );
        for parts in [
            &["us", "c"][..],
            &["a", "b", "c", "d"],
            &["zz_not_a_region", "c"],
            &["us.c"],
        ] {
            assert_eq!(
                connection_name_error(&path(parts)),
                None,
                "{parts:?} dry-runs clean against BigQuery (2026-09-16)"
            );
        }
    }

    #[test]
    fn a_dataset_name_reads_every_part_but_the_last_as_the_project() {
        assert_eq!(dataset_name_error(&path(&["ds"])), None);
        assert_eq!(
            error(&["sq_scratch", "zz_ext"]),
            invalid_project_id("sq_scratch"),
            "every part but the last is the project, so a two-part name reads its first part as \
             one and an underscore there is outside the project-id character set"
        );
        assert_eq!(
            dataset_name_error(&path(&["bigquerytest-503519", "zz_ext"])),
            None
        );
        assert_eq!(
            error(&["a", "b", "c"]),
            invalid_project_id("a.b"),
            "`DROP EXTERNAL SCHEMA `a.b.c`` answers this (dry run 2026-09-16)"
        );
        assert_eq!(
            error(&["a.b.c"]),
            invalid_project_id("a.b"),
            "`a.b.c` is one written identifier and three name parts, which is how BigQuery \
             reads it"
        );
    }

    #[test]
    fn only_the_character_set_of_a_project_id_is_enforced_not_the_length_the_message_names() {
        for good in [
            "bigquerytest-503519",
            "google.com:foo",
            "foo",
            "f",
            "1foo",
            "p-",
        ] {
            assert_eq!(
                dataset_name_error(&path(&[good, "bar"])),
                None,
                "`DROP EXTERNAL SCHEMA `{good}.bar`` answers `Not found: Project {good}` (dry \
                 runs 2026-09-17), so the check passed even though the message claims a \
                 6-63 length, a leading letter and no trailing dash"
            );
        }
        for bad in ["a.b", "sq_scratch", "foo_bar", "Foo"] {
            assert_eq!(
                error(&[bad, "bar"]),
                invalid_project_id(bad),
                "{bad} should not be a well-formed project id"
            );
        }
        assert_eq!(
            error(&["a.b", "c"]),
            "Invalid project ID 'a.b'. Project IDs must contain 6-63 lowercase letters, digits, \
             or dashes. Some project IDs also include domain name separated by a colon. IDs must \
             start with a letter and may not end with a dash."
        );
    }

    #[test]
    fn a_domain_is_whatever_carries_a_dot_and_only_the_id_half_is_character_checked() {
        for good in ["GOOGLE.com:foo", "foo_bar.com:baz", "google.com:foo"] {
            assert_eq!(
                dataset_name_error(&path(&[good, "ds"])),
                None,
                "`DROP EXTERNAL SCHEMA `{good}.ds`` answers `Not found: Project {good}` (dry runs \
                 2026-09-17), so an upper-case letter and an underscore pass in the domain half \
                 where neither passes in the id half"
            );
        }
        for bad in [
            "google.com:FOO",
            "google.com:",
            "a.b:c:d",
            "google.com:foo:bar",
        ] {
            assert_eq!(
                error(&[bad, "ds"]),
                invalid_project_id(bad),
                "`DROP EXTERNAL SCHEMA `{bad}.ds`` answers this whole project back (dry runs \
                 2026-09-17); the FIRST colon splits domain from id, so a second colon lands in \
                 the id half and is outside its character set"
            );
        }
    }

    #[test]
    fn a_colon_bigquery_cannot_read_as_a_domain_is_part_of_the_dataset_name() {
        for written in [
            "FOO:bar.ds",
            "foo_bar:baz.ds",
            "google-com:foo.ds",
            ":foo.ds",
            "zz:ds",
            "bigquerytest-503519.zz:ds",
            "a.b.zz:ds",
            "goo.com:foo.zz:ds",
            "a:b.c.ds",
        ] {
            assert_eq!(
                error(&[written]),
                format!(
                    "Project name needs to be separated by dot from dataset name, not by colon \
                     in Dataset name \"{written}\"."
                ),
                "`DROP EXTERNAL SCHEMA `{written}`` answers this (dry runs 2026-09-17). The \
                 sentence quotes the whole written name, a colon in the dataset part answers it \
                 before the project shape is read, and a left side with no dot is not a domain"
            );
        }
    }
}

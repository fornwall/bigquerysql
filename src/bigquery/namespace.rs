use crate::bigquery::ddl_option::OptionTarget;
use crate::bigquery::name_parts;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Namespace {
    CreateConnection,
    AlterConnection,
    CreateExternalSchema,
    AlterExternalSchema,
    UndropSchema,
}

pub(crate) const CREATE_OR_REPLACE_CONNECTION_IS_NOT_SUPPORTED: &str =
    "CREATE OR REPLACE CONNECTION is not supported";

pub(crate) const CONNECTION_GUARDS_ARE_MUTUALLY_EXCLUSIVE: &str =
    "OR REPLACE and IF NOT EXISTS are mutually exclusive for CREATE CONNECTION.";

pub(crate) const EXTERNAL_SCHEMA_REJECTS_OR_REPLACE: &str =
    "OR REPLACE is not allowed with CREATE EXTERNAL SCHEMA.";

pub(crate) const EXTERNAL_SCHEMA_REJECTS_TEMP: &str = "CREATE TEMP EXTERNAL SCHEMA is unsupported";

pub(crate) struct RequiredOption {
    pub(crate) name: &'static str,
    pub(crate) missing: &'static str,
}

impl Namespace {
    #[cfg(test)]
    pub(crate) const ALL: &'static [Namespace] = &[
        Namespace::CreateConnection,
        Namespace::AlterConnection,
        Namespace::CreateExternalSchema,
        Namespace::AlterExternalSchema,
        Namespace::UndropSchema,
    ];

    pub(crate) const fn written(self) -> &'static str {
        match self {
            Namespace::CreateConnection => "CREATE CONNECTION",
            Namespace::AlterConnection => "ALTER CONNECTION",
            Namespace::CreateExternalSchema => "CREATE EXTERNAL SCHEMA",
            Namespace::AlterExternalSchema => "ALTER EXTERNAL SCHEMA",
            Namespace::UndropSchema => "UNDROP SCHEMA",
        }
    }

    pub(crate) const fn option_target(self) -> OptionTarget {
        match self {
            Namespace::CreateConnection => OptionTarget::Connection,
            Namespace::AlterConnection => OptionTarget::AlterConnection,
            Namespace::CreateExternalSchema => OptionTarget::ExternalSchema,
            Namespace::AlterExternalSchema => OptionTarget::AlterExternalSchema,
            Namespace::UndropSchema => OptionTarget::UndropSchema,
        }
    }

    pub(crate) const fn option_list_noun(self) -> &'static str {
        match self {
            Namespace::CreateConnection => "Create Connection",
            Namespace::AlterConnection => "Alter Connection",
            Namespace::CreateExternalSchema => "schema",
            Namespace::AlterExternalSchema => "external schema",
            Namespace::UndropSchema => "UNDROP",
        }
    }

    pub(crate) const fn required_option(self) -> Option<RequiredOption> {
        match self {
            Namespace::CreateConnection => Some(RequiredOption {
                name: "connection_type",
                missing: "CREATE CONNECTION must specify a type",
            }),
            Namespace::CreateExternalSchema => Some(RequiredOption {
                name: "external_source",
                missing: "CREATE EXTERNAL SCHEMA requires the option: external_source",
            }),
            Namespace::AlterConnection
            | Namespace::AlterExternalSchema
            | Namespace::UndropSchema => None,
        }
    }

    pub(crate) const fn repeats_an_option_name(self) -> bool {
        match self {
            Namespace::CreateConnection
            | Namespace::AlterConnection
            | Namespace::CreateExternalSchema
            | Namespace::AlterExternalSchema => true,
            Namespace::UndropSchema => false,
        }
    }
}

pub(crate) fn connection_name_rejection(name_path: &[String]) -> Option<String> {
    match name_parts(name_path).as_slice() {
        [only] => Some(format!(
            "connection name \"{only}\" cannot be resolved: cannot determine project name or \
             location."
        )),
        _ => None,
    }
}

const COLON_IN_A_DATASET_NAME_HEAD: &str =
    "Project name needs to be separated by dot from dataset name, not by colon in Dataset name \"";

pub(crate) fn dataset_namespace_rejection(name_path: &[String]) -> Option<String> {
    let parts = name_parts(name_path);
    let (dataset, project) = parts.split_last()?;
    let a_colon_in_a_dataset_name =
        || format!("{COLON_IN_A_DATASET_NAME_HEAD}{}\".", parts.join("."));
    if dataset.contains(':') {
        return Some(a_colon_in_a_dataset_name());
    }
    if project.is_empty() {
        return None;
    }
    let project = project.join(".");
    let id = match project.split_once(':') {
        Some((domain, _)) if !domain.contains('.') => return Some(a_colon_in_a_dataset_name()),
        Some((_, id)) => id,
        None => project.as_str(),
    };
    (!project_id_is_well_formed(id)).then(|| invalid_project_id(&project))
}

fn invalid_project_id(project: &str) -> String {
    format!(
        "Invalid project ID '{project}'. Project IDs must contain 6-63 lowercase letters, digits, \
         or dashes. Some project IDs also include domain name separated by a colon. IDs must \
         start with a letter and may not end with a dash."
    )
}

fn project_id_is_well_formed(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_string()).collect()
    }

    fn rejection(parts: &[&str]) -> String {
        dataset_namespace_rejection(&path(parts))
            .unwrap_or_else(|| panic!("{parts:?} should be rejected"))
    }

    #[test]
    fn only_the_two_created_namespaces_require_an_option_and_only_undrop_repeats_none() {
        for &namespace in Namespace::ALL {
            assert_eq!(
                namespace.required_option().is_some(),
                matches!(
                    namespace,
                    Namespace::CreateConnection | Namespace::CreateExternalSchema
                ),
                "{} disagrees about requiring an option",
                namespace.written()
            );
            assert_eq!(
                namespace.repeats_an_option_name(),
                namespace != Namespace::UndropSchema,
                "{} disagrees about repeating a name",
                namespace.written()
            );
        }
    }

    #[test]
    fn the_five_option_lists_are_named_five_different_ways() {
        let nouns: Vec<&str> = Namespace::ALL
            .iter()
            .map(|namespace| namespace.option_list_noun())
            .collect();
        assert_eq!(
            nouns,
            vec![
                "Create Connection",
                "Alter Connection",
                "schema",
                "external schema",
                "UNDROP"
            ],
            "dry runs 2026-09-17 read each noun back out of a repeated-option-name sentence: \
             `'description' is specified more than once in Alter Connection OPTIONS` and `... in \
             external schema OPTIONS` are the two this run added"
        );
    }

    #[test]
    fn only_a_one_part_connection_name_is_rejected() {
        assert_eq!(
            connection_name_rejection(&["admin_conn_bare".to_string()]),
            Some(
                "connection name \"admin_conn_bare\" cannot be resolved: cannot determine project \
                 name or location."
                    .to_string()
            )
        );
        for parts in [
            vec!["us".to_string(), "c".to_string()],
            vec![
                "a".to_string(),
                "b".to_string(),
                "c".to_string(),
                "d".to_string(),
            ],
            vec!["zz_not_a_region".to_string(), "c".to_string()],
        ] {
            assert_eq!(
                connection_name_rejection(&parts),
                None,
                "{parts:?} dry-runs clean against BigQuery (2026-09-16)"
            );
        }
    }

    #[test]
    fn a_dataset_namespace_reads_every_part_but_the_last_as_the_project() {
        assert_eq!(dataset_namespace_rejection(&path(&["ds"])), None);
        assert_eq!(
            rejection(&["sq_scratch", "zz_ext"]),
            invalid_project_id("sq_scratch"),
            "every part but the last is the project, so a two-part name reads its first part as \
             one and an underscore there is outside the project-id character set"
        );
        assert_eq!(
            dataset_namespace_rejection(&path(&["bigquerytest-503519", "zz_ext"])),
            None
        );
        assert_eq!(
            rejection(&["a", "b", "c"]),
            invalid_project_id("a.b"),
            "`DROP EXTERNAL SCHEMA `a.b.c`` answers this (dry run 2026-09-16)"
        );
        assert_eq!(
            rejection(&["a.b.c"]),
            invalid_project_id("a.b"),
            "`a.b.c` is one written identifier and three name parts, which is how BigQuery \
             reads it"
        );
        assert_eq!(connection_name_rejection(&path(&["us.c"])), None);
    }

    #[test]
    fn only_the_character_set_of_a_project_id_is_enforced_not_the_length_the_sentence_names() {
        for good in [
            "bigquerytest-503519",
            "google.com:foo",
            "foo",
            "f",
            "1foo",
            "p-",
        ] {
            assert_eq!(
                dataset_namespace_rejection(&path(&[good, "bar"])),
                None,
                "`DROP EXTERNAL SCHEMA `{good}.bar`` answers `Not found: Project {good}` (dry \
                 runs 2026-09-17), so the shape check passed even though the sentence claims a \
                 6-63 length, a leading letter and no trailing dash"
            );
        }
        for bad in ["a.b", "sq_scratch", "foo_bar", "Foo"] {
            assert_eq!(
                rejection(&[bad, "bar"]),
                invalid_project_id(bad),
                "{bad} should not be a well-formed project id"
            );
        }
        assert_eq!(
            rejection(&["a.b", "c"]),
            "Invalid project ID 'a.b'. Project IDs must contain 6-63 lowercase letters, digits, \
             or dashes. Some project IDs also include domain name separated by a colon. IDs must \
             start with a letter and may not end with a dash."
        );
    }

    #[test]
    fn a_domain_is_whatever_carries_a_dot_and_only_the_id_half_is_character_checked() {
        for good in ["GOOGLE.com:foo", "foo_bar.com:baz", "google.com:foo"] {
            assert_eq!(
                dataset_namespace_rejection(&path(&[good, "ds"])),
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
                rejection(&[bad, "ds"]),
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
                rejection(&[written]),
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

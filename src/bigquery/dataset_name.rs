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

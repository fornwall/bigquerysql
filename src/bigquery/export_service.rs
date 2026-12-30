//! The services besides files that `EXPORT DATA` writes rows to.

/// Each `format` option that writes to a service, with what a URI of the service begins with.
const SERVICES: [(&str, &str); 4] = [
    ("alloydb", "https://alloydb.googleapis.com/"),
    ("cloud_bigtable", "https://bigtable.googleapis.com/"),
    ("cloud_pubsub", "https://pubsub.googleapis.com/"),
    ("cloud_spanner", "https://spanner.googleapis.com/"),
];

/// The format that writes to the service of `uri`, or `None` if `uri` is of files.
pub(crate) fn format_of_service(uri: &str) -> Option<&'static str> {
    let mut services = SERVICES.iter();
    let (format, _) = services.find(|(_, begin)| uri.starts_with(begin))?;
    Some(format)
}

/// Why `format` cannot write to `uri`, which is of files, or `None` if `format` writes files.
pub(crate) fn service_expected(format: &str, uri: &str) -> Option<String> {
    Some(match format {
        "alloydb" => format!(
            "URI: `{uri}` is invalid for AlloyDB. Correct format must be: \
             'https://alloydb.googleapis.com/projects/project_id/locations/location_id/clusters/\
             cluster_id/instances/instance_id'"
        ),
        // BigQuery does not close the quote.
        "cloud_bigtable" => format!(
            "URI: {uri} is invalid for Cloud Bigtable. Correct format must be: \
             'https://bigtable.googleapis.com/projects/project_id/instances/instance_id\
             [/appProfiles/app_profile]/tables/table_name"
        ),
        "cloud_pubsub" => "Cloud Pub/Sub export format only support continuous query.".to_owned(),
        "cloud_spanner" => format!(
            "URI: `{uri}` is invalid for Cloud Spanner. Correct format must be: \
             'https://spanner.googleapis.com/projects/project_id/instance/instance_id/databases/\
             database_id'"
        ),
        _ => return None,
    })
}

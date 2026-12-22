use crate::schema::table;
use bigquerysql::SimpleCatalog;

/// A statement that makes `call` in a differentially private SELECT list.
pub(crate) fn call(call: &str) -> String {
    format!(
        "SELECT WITH DIFFERENTIAL_PRIVACY OPTIONS(epsilon=1.0, delta=1e-5, \
         max_groups_contributed=1, privacy_unit_column=uid) {call} \
         FROM UNNEST([STRUCT(1 AS uid, 2.0 AS d)])"
    )
}

pub(crate) fn catalog_with_a_privacy_policy() -> SimpleCatalog {
    let table = |name| table(name, "uid INT64, int64 INT64, string STRING");
    SimpleCatalog::new()
        .with_table(table("dp_v").with_anonymization_user_id_column(["uid"]))
        .with_table(table("t"))
}

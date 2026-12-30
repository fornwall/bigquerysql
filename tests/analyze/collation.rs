use crate::schema::columns;
use crate::stub_function::function;
use bigquerysql::catalog::SimpleFunction;
use bigquerysql::types::Collation;
use bigquerysql::{SimpleCatalog, SimpleTable};

/// The shared fixture with tables whose collations BigQuery cannot declare: `mixed` has the
/// `und:ci` column `u`, the `binary` column `b` and the column `e`, whose collation is empty.
pub(crate) fn catalog() -> SimpleCatalog {
    let named = |name: &str, collation: &str| {
        columns(&format!("{name} STRING"))
            .remove(0)
            .with_collation(Collation::named(collation))
    };
    let mixed = vec![named("u", "und:ci"), named("b", "binary"), named("e", "")];
    super::catalog()
        .with_table(SimpleTable::new("mixed", mixed))
        .with_table(SimpleTable::new("binary_u", vec![named("u", "binary")]))
        .with_function(SimpleFunction {
            group: Some("js"),
            ..function("jsf(x STRING) STRING")
        })
}

use super::catalog_stub::{CatalogAnswers, StubCatalog};
use super::{ACCEPTED, analyzed_against, assert_outcomes_against, rejected_against};
use bigquerysql::ErrorKind;
use bigquerysql::{
    AnalysisKind, Column, SimpleCatalog, SimpleTable, Type,
    catalog::{CatalogError, Table},
};
use std::sync::Arc;

#[test]
fn a_primary_key_breaking_the_contract_stands_the_rule_down() {
    #[derive(Debug)]
    struct Odd {
        columns: Vec<Column>,
        key: Vec<usize>,
    }
    impl Table for Odd {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn name(&self) -> &str {
            "odd"
        }
        fn columns(&self) -> &[Column] {
            &self.columns
        }
        fn primary_key(&self) -> Option<&[usize]> {
            Some(&self.key)
        }
        fn anonymization_user_id_column_name_path(&self) -> Option<&[String]> {
            None
        }
        fn is_partitioned(&self) -> bool {
            false
        }
    }
    struct Only(Arc<Odd>);
    impl CatalogAnswers for Only {
        fn unanswered(&self, _path: &[&str]) -> CatalogError {
            CatalogError::NotFound
        }

        fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
            match path.last() {
                Some(name) if name.eq_ignore_ascii_case("odd") => {
                    Ok(Arc::clone(&self.0) as Arc<dyn Table>)
                }
                _ => Err(self.unanswered(path)),
            }
        }
    }
    for key in [vec![], vec![7], vec![0, 0]] {
        let catalog = StubCatalog(Only(Arc::new(Odd {
            columns: vec![Column::new("k", Type::Int64), Column::new("j", Type::Int64)],
            key,
        })));
        analyzed_against(
            &catalog,
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES odd(k) NOT ENFORCED)",
        );
        analyzed_against(
            &catalog,
            "CREATE TABLE t1 (a INT64, b INT64, FOREIGN KEY (a, b) REFERENCES odd(k, j) NOT \
             ENFORCED)",
        );
    }
}

#[test]
#[should_panic(expected = "a stated primary key has at least one column")]
fn simple_table_refuses_an_empty_primary_key() {
    let _ = SimpleTable::new("t", vec![Column::new("a", Type::Int64)]).with_primary_key(vec![]);
}

#[test]
#[should_panic(expected = "primary key offset out of range")]
fn simple_table_refuses_a_primary_key_offset_past_its_columns() {
    let _ = SimpleTable::new("t", vec![Column::new("a", Type::Int64)]).with_primary_key(vec![1]);
}

#[test]
#[should_panic(expected = "primary key names a column twice")]
fn simple_table_refuses_a_primary_key_naming_a_column_twice() {
    let _ = SimpleTable::new("t", vec![Column::new("a", Type::Int64)]).with_primary_key(vec![0, 0]);
}

#[test]
fn a_foreign_key_column_type_must_support_equality() {
    // INT64 and UINT64 compare without a common supertype.
    let narrow = SimpleCatalog::new().with_table(SimpleTable::new(
        "narrow",
        vec![Column::new("u64", Type::Uint64)],
    ));
    let dump = analyzed_against(
        &narrow,
        "CREATE TABLE tt (x INT64, FOREIGN KEY (x) REFERENCES narrow (u64) NOT ENFORCED)",
    )
    .debug_string();
    assert!(
        dump.contains("foreign_key: [x] REFERENCES narrow [0]"),
        "{dump}"
    );
}

#[test]
fn an_alter_foreign_key_cannot_reference_its_own_table() {
    const SELF_REFERENCE: &str =
        "ALTER TABLE self_ref ADD FOREIGN KEY (x) REFERENCES self_ref(x) NOT ENFORCED";
    let catalog = SimpleCatalog::new()
        .with_table(
            SimpleTable::new("self_ref", vec![Column::new("x", Type::Int64)])
                .with_primary_key(vec![0]),
        )
        .with_table(SimpleTable::new(
            "no_stated_key",
            vec![Column::new("x", Type::Int64)],
        ));
    assert_eq!(
        rejected_against(&catalog, SELF_REFERENCE).kind(),
        ErrorKind::Analysis(AnalysisKind::ProductRestriction)
    );
    // The rule stands down beside a foreign key it cannot judge, and CREATE is outside it.
    assert_outcomes_against(
        &catalog,
        &[
            (
                SELF_REFERENCE,
                "Foreign key constraints cannot reference the table itself.",
            ),
            (
                "ALTER TABLE self_ref \
                 ADD FOREIGN KEY (x) REFERENCES no_stated_key(x) NOT ENFORCED, \
                 ADD FOREIGN KEY (x) REFERENCES self_ref(x) NOT ENFORCED",
                ACCEPTED,
            ),
            (
                "ALTER TABLE self_ref \
                 ADD FOREIGN KEY (x) REFERENCES self_ref(x) NOT ENFORCED, \
                 ADD FOREIGN KEY (x) REFERENCES no_stated_key(x) NOT ENFORCED",
                ACCEPTED,
            ),
            (
                "CREATE TABLE self_ref (x INT64, FOREIGN KEY (x) REFERENCES self_ref(x) NOT \
                 ENFORCED)",
                ACCEPTED,
            ),
        ],
    );
}

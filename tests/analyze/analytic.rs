use crate::schema::table;
use bigquerysql::analyze;

#[test]
fn analytic_select_passes_resolve_each_subquery_once() {
    super::stack_budget::on_the_parser_stack_budget(|| {
        for (correlated, with_binding, grouped) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (true, true, false),
            (false, false, true),
            (false, true, true),
        ] {
            let mut query = if correlated {
                "SELECT x + outer_x FROM t".to_owned()
            } else {
                "SELECT x FROM t".to_owned()
            };
            for depth in 0..=8 {
                let sql = if correlated {
                    format!("SELECT ({query}) FROM UNNEST([0]) AS outer_x")
                } else {
                    query.clone()
                };
                assert_eq!(
                    table_resolutions(&sql),
                    1,
                    "depth {depth}, correlated {correlated}, WITH {with_binding}, grouped {grouped}"
                );
                query = if with_binding {
                    format!(
                        "SELECT WITH (a AS 0, ({query}) + a + ROW_NUMBER() OVER ()) FROM UNNEST([0])"
                    )
                } else {
                    format!("SELECT ({query}) + ROW_NUMBER() OVER () FROM UNNEST([0])")
                };
                if grouped {
                    query.push_str(" AS k GROUP BY k");
                }
            }
        }
        for sql in [
            "SELECT SUM((SELECT x FROM t)) OVER () FROM UNNEST([0])",
            "SELECT ROW_NUMBER() OVER (ORDER BY (SELECT x FROM t)) FROM UNNEST([0])",
            "SELECT IF(1 IN (SELECT x FROM t), 1, 0) + ROW_NUMBER() OVER () FROM UNNEST([0])",
            "SELECT STRUCT((SELECT x FROM t) AS x, ROW_NUMBER() OVER () AS rn).* FROM UNNEST([0])",
            "SELECT (SELECT x FROM t) + ROW_NUMBER() OVER () AS rn FROM UNNEST([0]) QUALIFY rn > 0",
            "SELECT (SELECT x FROM t) + SUM(1) + ROW_NUMBER() OVER () FROM UNNEST([0])",
        ] {
            assert_eq!(table_resolutions(sql), 1, "{sql}");
        }
        assert_eq!(
            table_resolutions(
                "SELECT (SELECT x FROM t) + (SELECT x FROM t) + ROW_NUMBER() OVER () \
                 FROM UNNEST([0]) AS k GROUP BY k"
            ),
            2,
        );
        let mut query = "SELECT x FROM t".to_owned();
        for depth in 0..=8 {
            assert_eq!(table_resolutions(&query), 1, "window key depth {depth}");
            query = format!(
                "SELECT ROW_NUMBER() OVER (ORDER BY ({query})) \
                 FROM UNNEST([0]) AS k GROUP BY k"
            );
        }
    });
}

#[test]
fn grouping_makes_select_passes_revisit_a_subquery() {
    let sql = "SELECT (SELECT x + outer_x FROM t) + ROW_NUMBER() OVER () \
               FROM UNNEST([0]) AS outer_x GROUP BY outer_x";
    assert_eq!(table_resolutions(sql), 2, "{sql}");
}

fn table_resolutions(sql: &str) -> usize {
    use bigquerysql::{
        Catalog,
        catalog::{CatalogError, Table},
    };
    use std::cell::Cell;
    use std::sync::Arc;

    struct CountingCatalog(Cell<usize>);

    impl Catalog for CountingCatalog {
        fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
            assert_eq!(path, ["t"]);
            self.0.set(self.0.get() + 1);
            Ok(Arc::new(table("t", "x INT64")))
        }
    }

    let catalog = CountingCatalog(Cell::new(0));
    let statement = analyze(sql, &catalog).unwrap_or_else(|error| panic!("{sql}: {error}"));
    super::assert_well_formed(sql, statement.statement());
    catalog.0.get()
}

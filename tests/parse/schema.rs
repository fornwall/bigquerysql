use crate::support::assert_parses;

#[test]
fn every_optional_clause_of_the_schema_statements_parses() {
    assert_parses(&[
        "CREATE SCHEMA foo",
        "CREATE SCHEMA IF NOT EXISTS foo.bar OPTIONS()",
        "CREATE SCHEMA foo DEFAULT COLLATE @a",
        "CREATE SCHEMA foo DEFAULT COLLATE @@a",
        "CREATE SCHEMA foo DEFAULT COLLATE ?",
        "CREATE EXTERNAL SCHEMA foo OPTIONS()",
        "CREATE temp EXTERNAL SCHEMA foo WITH CONNECTION bar OPTIONS()",
        "CREATE OR REPLACE EXTERNAL SCHEMA IF NOT EXISTS a.b WITH CONNECTION c OPTIONS(x=1)",
        "create database db",
        "create database db options(option_1=1,option_2='2')",
        "CREATE SEQUENCE foo.bar.baz",
        "CREATE SEQUENCE IF NOT EXISTS s OPTIONS(start_with=0,increment_by=5)",
        "define table x.all(a=1)",
        "define table t1 (a=b+1)",
    ]);
}

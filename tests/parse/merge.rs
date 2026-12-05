use crate::support::assert_parses;

#[test]
fn every_table_path_expression_suffix_reaches_a_merge_source() {
    assert_parses(&[
        "MERGE INTO T USING UNNEST([1]) AS S ON t1 = s1 WHEN MATCHED THEN DELETE",
        "MERGE INTO T USING S WITH OFFSET ON t1 = s1 WHEN MATCHED THEN DELETE",
        "MERGE INTO T USING S FOR SYSTEM TIME AS OF x ON t1 = s1 WHEN MATCHED THEN DELETE",
    ]);
}

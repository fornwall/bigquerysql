use super::{
    ACCEPTED_OUTRIGHT, assert_diverging_replies, assert_messages, assert_service_replies, resolved,
};

const DATA_POLICY_NAME: &str =
    "Data policy name must be in the format: [<project_id>.]region-<location>.<data_policy_id>";

#[test]
fn a_data_policy_name_shape_is_checked_before_its_option_names() {
    // No entity's option set is measured, so its option names go unchecked and the name shape
    // answers where BigQuery refuses the unknown option first.
    assert_diverging_replies(&[
        (
            "CREATE DATA_POLICY dp OPTIONS(x=1)",
            DATA_POLICY_NAME,
            "Unknown option: x at [1:31]",
        ),
        (
            "ALTER DATA_POLICY x SET OPTIONS(a=1)",
            DATA_POLICY_NAME,
            "Unknown option: a at [1:33]",
        ),
    ]);
    assert_messages(&[("DROP DATA_POLICY x", DATA_POLICY_NAME)]);
}

#[test]
fn an_entity_option_value_must_be_constant() {
    assert_service_replies(&[
        (
            "CREATE RESERVATION `p.region-us.r` OPTIONS(slot_capacity=(SELECT 100))",
            "Expected constant expression but found unsupported statement or clause; failed to \
             evaluate 'slot_capacity' in Create Reservation OPTIONS",
        ),
        (
            "ALTER PROJECT SET OPTIONS(`region-us.default_time_zone`=(SELECT 'America/Chicago'))",
            "Expected constant expression but found unsupported statement or clause; failed to \
             evaluate 'region-us.default_time_zone' in project OPTIONS",
        ),
    ]);
    // BigQuery refuses these too, but the noun its sentence names is unmeasured.
    for sql in [
        "ALTER RESERVATION `p.region-us.r` SET OPTIONS(slot_capacity=(SELECT 100))",
        "CREATE DATA_POLICY `p.region-us.dp` OPTIONS(x=(SELECT 1))",
    ] {
        assert!(resolved(sql).contains("EntityStmt"), "for `{sql}`");
    }
}

#[test]
fn an_alter_project_name_is_not_checked_as_a_project_id() {
    // The analyzer holds no project identity to compare the name against.
    let sql = "ALTER PROJECT `smallquery-nonexistent-xyz` \
               SET OPTIONS (`region-us.default_time_zone` = 'America/Chicago')";
    assert_diverging_replies(&[(
        sql,
        ACCEPTED_OUTRIGHT,
        "Unknown project ID: smallquery-nonexistent-xyz",
    )]);
    assert!(resolved(sql).starts_with("AlterEntityStmt smallquery-nonexistent-xyz"));
}

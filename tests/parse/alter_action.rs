use crate::support::assert_one_tree;

#[test]
fn enforced_and_not_enforced_parse_to_one_tree() {
    assert_one_tree(
        &[
            "ALTER TABLE t ALTER CONSTRAINT c     ENFORCED",
            "ALTER TABLE t ALTER CONSTRAINT c NOT ENFORCED",
        ],
        "both spellings are accepted syntax and neither is readable afterwards. Upstream's \
         debug_string prints a bare AlterConstraintEnforcementAction either way, and a dry run on \
         bigquerytest-503519 answered `ALTER TABLE ALTER CONSTRAINT [NOT] ENFORCED is not \
         supported at [1:29]` to both on 2026-08-07 — the literal `[NOT]` is the service refusing \
         to distinguish them. So AlterConstraintKind::Enforcement carries no flag, and restoring \
         one would be a field nothing reads",
    );
}

#[test]
fn every_ported_alter_action_dumps_under_its_own_node_name() {
    for (sql, node) in [
        ("ADD COLUMN c INT64", "AddColumnAction"),
        (
            "ADD COLUMN IF NOT EXISTS c INT64",
            "AddColumnAction(is_if_not_exists)",
        ),
        ("DROP COLUMN c", "DropColumnAction"),
        ("DROP COLUMN IF EXISTS c", "DropColumnAction(is_if_exists)"),
        ("RENAME COLUMN c TO d", "RenameColumnAction"),
        (
            "RENAME COLUMN IF EXISTS c TO d",
            "RenameColumnAction(is_if_exists)",
        ),
        ("RENAME TO u", "RenameToClause"),
        ("ADD CHECK(a>0)", "AddConstraintAction"),
        ("ADD FOREIGN KEY(a) REFERENCES u(b)", "AddConstraintAction"),
        ("ADD PRIMARY KEY(a)", "AddConstraintAction"),
        ("ADD CONSTRAINT c CHECK(a>0)", "AddConstraintAction"),
        (
            "ADD CONSTRAINT IF NOT EXISTS c CHECK(a>0)",
            "AddConstraintAction(is_if_not_exists)",
        ),
        ("DROP CONSTRAINT c", "DropConstraintAction"),
        (
            "DROP CONSTRAINT IF EXISTS c",
            "DropConstraintAction(is_if_exists)",
        ),
        ("DROP PRIMARY KEY", "DropPrimaryKeyAction"),
        (
            "DROP PRIMARY KEY IF EXISTS",
            "DropPrimaryKeyAction(is_if_exists)",
        ),
        (
            "ALTER CONSTRAINT c ENFORCED",
            "AlterConstraintEnforcementAction",
        ),
        (
            "ALTER CONSTRAINT c NOT ENFORCED",
            "AlterConstraintEnforcementAction",
        ),
        (
            "ALTER CONSTRAINT IF EXISTS c ENFORCED",
            "AlterConstraintEnforcementAction(is_if_exists)",
        ),
        (
            "ALTER CONSTRAINT c SET OPTIONS()",
            "AlterConstraintSetOptionsAction",
        ),
        (
            "ALTER COLUMN c SET DATA TYPE STRING",
            "AlterColumnTypeAction",
        ),
        (
            "ALTER COLUMN IF EXISTS c SET DATA TYPE STRING",
            "AlterColumnTypeAction(is_if_exists)",
        ),
        ("ALTER COLUMN c SET OPTIONS()", "AlterColumnOptionsAction"),
        (
            "ALTER COLUMN c DROP NOT NULL",
            "AlterColumnDropNotNullAction",
        ),
        (
            "ALTER COLUMN c SET DEFAULT 1",
            "AlterColumnSetDefaultAction",
        ),
        (
            "ALTER COLUMN c DROP DEFAULT",
            "AlterColumnDropDefaultAction",
        ),
        (
            "ALTER COLUMN c SET GENERATED AS IDENTITY()",
            "AlterColumnSetGeneratedAction",
        ),
        (
            "ALTER COLUMN c DROP GENERATED",
            "AlterColumnDropGeneratedAction",
        ),
        ("SET OPTIONS()", "SetOptionsAction"),
        ("SET DEFAULT COLLATE 'und:ci'", "SetCollateClause"),
        ("REBUILD", "RebuildAction"),
    ] {
        let sql = format!("ALTER TABLE t {sql}");
        let dumped = crate::support::dump(&sql);
        let line = dumped.lines().nth(4).unwrap_or_default().trim_start();
        assert!(
            line.starts_with(node),
            "`{sql}` should dump its action as `{node}`, got `{line}`"
        );
    }
}

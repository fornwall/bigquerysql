use super::{ACCEPTED_OUTRIGHT, assert_service_replies_with_evidence, reply};

#[test]
fn every_target_type_the_service_lacks_is_refused_at_the_statement() {
    assert_service_replies_with_evidence(
        &[
            (
                "DROP INDEX i",
                "Unsupported target type INDEX in DROP statement at [1:1]",
            ),
            (
                "DROP CONSTANT c",
                "Unsupported target type CONSTANT in DROP statement at [1:1]",
            ),
            (
                "DROP DATABASE d",
                "Unsupported target type DATABASE in DROP statement at [1:1]",
            ),
            (
                "DROP SEQUENCE s",
                "Unsupported target type SEQUENCE in DROP statement at [1:1]",
            ),
            (
                "DROP APPROX VIEW v",
                "Unsupported target type APPROX VIEW in DROP statement at [1:1]",
            ),
            (
                "DROP LIVE TABLE lt",
                "Unsupported target type LIVE TABLE in DROP statement at [1:1]",
            ),
        ],
        "dry runs 2026-09-17 and earlier: `DROP INDEX idx_probe`, `DROP CONSTANT \
         sq_scratch.const_probe`, `DROP DATABASE sq_probe_db`, `DROP SEQUENCE \
         sq_scratch.seq_probe`, `DROP APPROX VIEW IF EXISTS sq_scratch.zz_st_av` and `DROP LIVE \
         TABLE IF EXISTS sq_scratch.zz_st_lt` each answer this sentence with the kind spelled as \
         the statement writes it, positioned at the statement rather than at the name",
    );
}

#[test]
fn if_exists_does_not_suppress_the_target_type_refusal() {
    assert_service_replies_with_evidence(
        &[
            (
                "DROP INDEX IF EXISTS i",
                "Unsupported target type INDEX in DROP statement at [1:1]",
            ),
            (
                "DROP SEQUENCE IF EXISTS s",
                "Unsupported target type SEQUENCE in DROP statement at [1:1]",
            ),
        ],
        "dry runs, `DROP INDEX IF EXISTS idx_probe` and `DROP SEQUENCE IF EXISTS zzseq`: the \
         guard moves neither the sentence nor its position",
    );
}

#[test]
fn the_target_type_is_read_before_the_name_and_before_any_catalog_lookup() {
    assert_eq!(
        reply("DROP INDEX a.b.c.d.e"),
        "Unsupported target type INDEX in DROP statement at [1:1]",
        "dry run 2026-09-17, the same statement: a five-part name is not counted first",
    );
    assert_eq!(
        reply("DROP DATABASE `a.b.c`"),
        "Unsupported target type DATABASE in DROP statement at [1:1]",
        "dry run 2026-09-17, the same statement: a project part that `DROP EXTERNAL SCHEMA \
         `a.b.c`` refuses as `Invalid project ID 'a.b'` is not read on a kind the service lacks",
    );
    assert_eq!(
        reply("DROP SEQUENCE zz_no_such_ds.s"),
        "Unsupported target type SEQUENCE in DROP statement at [1:1]",
        "dry run 2026-09-17, `DROP SEQUENCE zz_dp_no_such_ds.s`: no dataset is looked up",
    );
    assert_eq!(
        reply("DROP CONSTANT zz_no_such_ds.c"),
        "Unsupported target type CONSTANT in DROP statement at [1:1]",
        "dry run 2026-09-17, `DROP CONSTANT zz_dp_no_such_ds.c`",
    );
}

#[test]
fn a_hint_is_read_after_the_target_type_and_moves_only_its_position() {
    assert_eq!(
        reply("@{a=1} DROP INDEX i"),
        "Unsupported target type INDEX in DROP statement at [1:8]",
        "dry run 2026-09-17, `@{{a=1}} DROP INDEX zz_dp_ix`: the target type outranks the \
         unpositioned hint refusal smallquery raises after resolution, and the position is the \
         statement's own start rather than the hint's",
    );
}

#[test]
fn a_clause_the_kind_cannot_carry_is_answered_in_the_parser_and_outranks_the_target_type() {
    assert_eq!(
        reply("DROP INDEX i ON t"),
        "DROP INDEX does not support the ON clause at [1:14]",
        "a cached dry run, `DROP INDEX i ON sq_scratch.sweep` -> `DROP INDEX does not support \
         the ON clause at [1:14]`",
    );
    assert_eq!(
        reply("DROP CONSTANT c ON t"),
        "DROP CONSTANT does not support the ON clause at [1:17]",
        "dry run 2026-09-17, `DROP CONSTANT zz_dp_k ON sq_scratch.sweep` -> the same sentence at \
         [1:23], the ON keyword",
    );
    assert_eq!(
        reply("DROP INDEX i CASCADE"),
        "Syntax error: 'CASCADE' is not supported for DROP INDEX at [1:14]",
        "dry run 2026-09-17, `DROP INDEX zz_dp_ix CASCADE` -> the same sentence at [1:21]",
    );
    assert_eq!(
        reply("DROP LIVE TABLE lt RESTRICT"),
        "Syntax error: 'RESTRICT' is not supported for DROP LIVE TABLE at [1:20]",
        "dry runs 2026-09-17, `DROP LIVE TABLE zz_dp_lt CASCADE` and `DROP INDEX zz_dp_ix \
         RESTRICT`: the drop mode is refused for a kind the service lacks just as it is for one \
         it has",
    );
}

#[test]
fn a_parameter_list_is_answered_in_the_parser_and_outranks_the_target_type() {
    assert_eq!(
        reply("DROP INDEX i (x)"),
        "Syntax error: Parameters are only supported for DROP FUNCTION at [1:14]",
        "dry run 2026-09-17, `DROP INDEX dtt_ds.i (x)` -> the same sentence at [1:21], the \
         opening parenthesis",
    );
    assert_eq!(
        reply("DROP SEQUENCE s (x)"),
        "Syntax error: Parameters are only supported for DROP FUNCTION at [1:17]",
        "dry run 2026-09-17, `DROP SEQUENCE dtt_ds.s (x)` -> the same sentence at [1:24]. The \
         ordering is measured over kinds the service lacks -- `DROP CONSTANT zz_dp_k (x)`, \
         `DROP DATABASE zz_dp_db (x)`, `DROP APPROX VIEW zz_dp_av (x)` and `DROP LIVE TABLE \
         zz_dp_lt (x)` answer it too -- so the parameter list outranks the target type rather \
         than merely preceding it on a kind the service has",
    );
    assert_eq!(
        reply("DROP TABLE t (x)"),
        "Syntax error: Unexpected \"(\" at [1:14]",
        "dry run 2026-09-17, `DROP TABLE dtt_ds.t (x)` -> `Syntax error: Unexpected \"(\" at \
         [1:21]`: DROP TABLE has a grammar of its own and never reaches the parameters rule, \
         just as it never reaches the drop-mode one",
    );
}

#[test]
fn every_target_type_the_service_analyzes_still_resolves() {
    assert_service_replies_with_evidence(
        &[
            ("DROP TABLE t", ACCEPTED_OUTRIGHT),
            ("DROP TABLE IF EXISTS t", ACCEPTED_OUTRIGHT),
            ("DROP VIEW v", ACCEPTED_OUTRIGHT),
            ("DROP SCHEMA ds", ACCEPTED_OUTRIGHT),
            ("DROP SCHEMA IF EXISTS ds CASCADE", ACCEPTED_OUTRIGHT),
            ("DROP EXTERNAL TABLE et", ACCEPTED_OUTRIGHT),
            ("DROP EXTERNAL SCHEMA ds", ACCEPTED_OUTRIGHT),
            ("DROP MODEL m", ACCEPTED_OUTRIGHT),
            ("DROP CONNECTION `p.us.c`", ACCEPTED_OUTRIGHT),
            ("DROP PROCEDURE p", ACCEPTED_OUTRIGHT),
            ("DROP PROPERTY GRAPH g", ACCEPTED_OUTRIGHT),
        ],
        "dry runs against bigquerytest-503519, on 2026-09-17 and earlier, each a whole statement \
         of its own over a name nothing holds, and each accepted outright -- the reply names no \
         error at all: `DROP TABLE IF EXISTS sq_scratch.zz_st_nope`, `DROP VIEW IF EXISTS \
         sq_scratch.zz_dp_no_such_view`, `DROP SCHEMA IF EXISTS \
         `bigquerytest-503519`.zzdr_missing_ds`, `DROP EXTERNAL TABLE IF EXISTS \
         sq_scratch.no_such_ext_zz`, `DROP EXTERNAL SCHEMA IF EXISTS admin_ext_drop`, `DROP \
         MODEL IF EXISTS sq_scratch.zz_no_such_model`, `DROP CONNECTION IF EXISTS \
         `bigquerytest-503519.us.zzconn_d``, `DROP PROCEDURE IF EXISTS \
         sq_scratch.p5_nosuch_at_all` and `DROP PROPERTY GRAPH zz_dp_no_such_ds.g`. These nine \
         kinds are the whole of what a bare DROP resolves to here",
    );
}

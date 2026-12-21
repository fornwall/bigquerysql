use super::{assert_cases, catalog, tree};

#[test]
fn a_refusal_behind_an_unevaluated_option_value_is_unsupported() {
    assert_cases(
        |sql| tree(&catalog(), sql),
        "
        CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(kms_key_name = 'x'), b STRING OPTIONS(description = CONCAT('a', 'b')))
          unsupported: a rejection that depends on an option value computed by an expression the catalog did not evaluate
        CREATE TABLE sq_scratch.opt_probe_zz (a STRING OPTIONS(description = CONCAT('a', 'b')), b INT64 OPTIONS(kms_key_name = 'x'))
          Unsupported option 'kms_key_name' in OPTIONS for field b
        CREATE TABLE sq_scratch.opt_probe_zz (a INT64 OPTIONS(kms_key_name = 'x')) OPTIONS(description = CONCAT('a', 'b'))
          unsupported: a rejection that depends on an option value computed by an expression the catalog did not evaluate
        ",
    );
}

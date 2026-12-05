use super::output_types;

#[test]
fn key_chains_return_the_structs_the_encryption_functions_consume() {
    assert_eq!(
        output_types("SELECT KEYS.KEYSET_CHAIN('x', b'x'), DLP_KEY_CHAIN('x', b'x')"),
        [
            "STRUCT<kms_resource_name STRING, first_level_keyset BYTES, second_level_keyset BYTES>",
            "STRUCT<kms_resource_name STRING, wrapped_key BYTES>",
        ]
    );
    assert_eq!(
        output_types(
            "SELECT AEAD.DECRYPT_STRING(KEYS.KEYSET_CHAIN('x', b'x'), b'x', ''), \
             DLP_DETERMINISTIC_ENCRYPT(DLP_KEY_CHAIN('x', b'x'), 'x', '')"
        ),
        ["STRING", "STRING"]
    );
}

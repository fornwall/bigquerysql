use super::{ACCEPTED, assert_outcomes, assert_outcomes_against, udf_stub::StubFunction};
use bigquerysql::{SimpleCatalog, Type, catalog::UserDefinedFunctionSignature};

#[test]
fn a_udf_call_is_refused_by_name_whatever_its_volatility() {
    let udf = |name: &str, volatile| {
        StubFunction::new(
            [name],
            vec![UserDefinedFunctionSignature {
                arguments: Vec::new(),
                result_type: Type::String,
            }],
        )
        .volatile(volatile)
    };
    let catalog = SimpleCatalog::new()
        .with_function(udf("sq_option_deterministic", false))
        .with_function(udf("sq_option_volatile", true));

    let call = |function: &str| {
        format!("CREATE TABLE opt_udf (a INT64) OPTIONS(description = {function}())")
    };
    assert_outcomes_against(
        &catalog,
        &[
            (
                call("sq_option_deterministic"),
                "Found unsupported function call 'sq_option_deterministic'; failed to evaluate \
                 'description' in table OPTIONS",
            ),
            (
                call("sq_option_volatile"),
                "Found unsupported function call 'sq_option_volatile'; failed to evaluate \
                 'description' in table OPTIONS",
            ),
        ],
    );
}

#[test]
fn the_option_evaluator_refuses_calls_by_kind() {
    const BY_NAME: &[(&str, &str)] = &[
        ("AEAD.DECRYPT_BYTES(b'k', b'x', b'y')", "AEAD.DECRYPT_BYTES"),
        (
            "AEAD.DECRYPT_STRING(b'k', b'x', 'y')",
            "AEAD.DECRYPT_STRING",
        ),
        ("AEAD.ENCRYPT(b'k', 'p', 'a')", "AEAD.ENCRYPT"),
        (
            "AEAD.ENVELOPE_DECRYPT_BYTES('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', b'x', b'y', b'z')",
            "AEAD.ENVELOPE_DECRYPT_BYTES",
        ),
        (
            "AEAD.ENVELOPE_DECRYPT_STRING('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', b'x', b'y', 'z')",
            "AEAD.ENVELOPE_DECRYPT_STRING",
        ),
        (
            "AEAD.ENVELOPE_ENCRYPT('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', b'x', 'p', 'a')",
            "AEAD.ENVELOPE_ENCRYPT",
        ),
        (
            "AI.CLASSIFY('hi',['a','b'],examples=>NULL)",
            "BIGQUERYGOOGLESQL:AI.CLASSIFY",
        ),
        ("AI.COUNT_TOKENS('a')", "BIGQUERYGOOGLESQL:AI.COUNT_TOKENS"),
        (
            "AI.EMBED(JSON '1', endpoint => 'text-embedding-005')",
            "BIGQUERYGOOGLESQL:AI.EMBED",
        ),
        ("AI.GENERATE('a')", "BIGQUERYGOOGLESQL:AI.GENERATE"),
        (
            "AI.GENERATE_BOOL('a')",
            "BIGQUERYGOOGLESQL:AI.GENERATE_BOOL",
        ),
        (
            "AI.GENERATE_DOUBLE('a')",
            "BIGQUERYGOOGLESQL:AI.GENERATE_DOUBLE",
        ),
        ("AI.GENERATE_INT('a')", "BIGQUERYGOOGLESQL:AI.GENERATE_INT"),
        ("AI.IF('a')", "BIGQUERYGOOGLESQL:AI.IF"),
        ("AI.SCORE('a')", "BIGQUERYGOOGLESQL:AI.SCORE"),
        (
            "AI.SIMILARITY('a','b',model_params=>JSON '{}')",
            "BIGQUERYGOOGLESQL:AI.SIMILARITY",
        ),
        (
            "AI.TRANSLATE('hi','fr',model=>NULL)",
            "BIGQUERYGOOGLESQL:AI.TRANSLATE",
        ),
        ("ARRAY_INCLUDES_ALL([1], [1])", "ARRAY_INCLUDES_ALL"),
        ("ARRAY_INCLUDES_ANY([1], [1])", "ARRAY_INCLUDES_ANY"),
        ("BAG_OF_WORDS(NULL)", "BIGQUERYGOOGLESQL:BAG_OF_WORDS"),
        (
            "DETERMINISTIC_DECRYPT_BYTES(b'k', b'x', b'y')",
            "DETERMINISTIC_DECRYPT_BYTES",
        ),
        (
            "DETERMINISTIC_DECRYPT_STRING(b'k', b'x', 'y')",
            "DETERMINISTIC_DECRYPT_STRING",
        ),
        (
            "DETERMINISTIC_ENCRYPT(b'k', b'p', b'a')",
            "DETERMINISTIC_ENCRYPT",
        ),
        (
            "DLP_DETERMINISTIC_DECRYPT(DLP_KEY_CHAIN('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', b'x'), 'a', 'b')",
            "BIGQUERYGOOGLESQL:DLP_DETERMINISTIC_DECRYPT",
        ),
        (
            "DLP_DETERMINISTIC_ENCRYPT(DLP_KEY_CHAIN('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', b'x'), 'a', 'b')",
            "BIGQUERYGOOGLESQL:DLP_DETERMINISTIC_ENCRYPT",
        ),
        (
            "DLP_KEY_CHAIN('x', b'x')",
            "BIGQUERYGOOGLESQL:DLP_KEY_CHAIN",
        ),
        (
            "KEYS.ADD_KEY_FROM_RAW_BYTES(b'x', 'AES_CBC_PKCS', b'1234567890123456')",
            "KEYS.ADD_KEY_FROM_RAW_BYTES",
        ),
        (
            "KEYS.KEYSET_CHAIN('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', b'x')",
            "KEYS.KEYSET_CHAIN",
        ),
        ("KEYS.KEYSET_FROM_JSON('a')", "KEYS.KEYSET_FROM_JSON"),
        ("KEYS.KEYSET_LENGTH(b'k')", "KEYS.KEYSET_LENGTH"),
        ("KEYS.KEYSET_TO_JSON(b'k')", "KEYS.KEYSET_TO_JSON"),
        ("KEYS.NEW_KEYSET('AEAD_AES_GCM_256')", "KEYS.NEW_KEYSET"),
        (
            "KEYS.NEW_WRAPPED_KEYSET('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', 'AEAD_AES_GCM_256')",
            "KEYS.NEW_WRAPPED_KEYSET",
        ),
        (
            "KEYS.REWRAP_KEYSET('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', 'gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k2', b'x')",
            "KEYS.REWRAP_KEYSET",
        ),
        (
            "KEYS.ROTATE_KEYSET(b'x', 'AEAD_AES_GCM_256')",
            "KEYS.ROTATE_KEYSET",
        ),
        (
            "KEYS.ROTATE_WRAPPED_KEYSET('gcp-kms://projects/p/locations/us/keyRings/r/cryptoKeys/k', b'x', 'AEAD_AES_GCM_256')",
            "KEYS.ROTATE_WRAPPED_KEYSET",
        ),
        ("LPAD('a', 1)", "LPAD"),
        ("ML.BUCKETIZE(1, [0, 2])", "BIGQUERYGOOGLESQL:ML.BUCKETIZE"),
        (
            "ML.CONVERT_COLOR_SPACE(([1, 1, 3], NULL), 'HSV')",
            "BIGQUERYGOOGLESQL:ML.CONVERT_COLOR_SPACE",
        ),
        (
            "ML.CONVERT_IMAGE_TYPE(NULL)",
            "BIGQUERYGOOGLESQL:ML.CONVERT_IMAGE_TYPE",
        ),
        ("ML.DECODE_IMAGE(b'a')", "BIGQUERYGOOGLESQL:ML.DECODE_IMAGE"),
        (
            "ML.DISTANCE([STRUCT(1 AS k,2 AS v)],[STRUCT(1 AS k,2.0 AS v)])",
            "BIGQUERYGOOGLESQL:ML.DISTANCE",
        ),
        (
            "ML.FEATURE_CROSS(STRUCT('x' AS a_b,'y' AS a,'z' AS b))",
            "BIGQUERYGOOGLESQL:ML.FEATURE_CROSS",
        ),
        (
            "ML.HASH_BUCKETIZE('a',0)",
            "BIGQUERYGOOGLESQL:ML.HASH_BUCKETIZE",
        ),
        ("ML.LP_NORM([1])", "BIGQUERYGOOGLESQL:ML.LP_NORM"),
        ("ML.NGRAMS(NULL)", "BIGQUERYGOOGLESQL:ML.NGRAMS"),
        ("ML.NORMALIZER([1])", "BIGQUERYGOOGLESQL:ML.NORMALIZER"),
        (
            "ML.POLYNOMIAL_EXPAND(STRUCT(1 AS x))",
            "BIGQUERYGOOGLESQL:ML.POLYNOMIAL_EXPAND",
        ),
        (
            "ML.RESIZE_IMAGE(STRUCT([1,1,1] AS dimensions,[1] AS values),NULL,1,FALSE)",
            "BIGQUERYGOOGLESQL:ML.RESIZE_IMAGE",
        ),
        (
            "ML.TFDV_VALIDATE(JSON '{}', JSON '{}')",
            "BIGQUERYGOOGLESQL:ML.TFDV_VALIDATE",
        ),
        (
            "OBJ.FETCH_METADATA(NULL)",
            "BIGQUERYGOOGLESQL:OBJ.FETCH_METADATA",
        ),
        (
            "OBJ.GET_ACCESS_URL(NULL, 'r')",
            "BIGQUERYGOOGLESQL:OBJ.GET_ACCESS_URL",
        ),
        (
            "OBJ.GET_READ_URL(NULL)",
            "BIGQUERYGOOGLESQL:OBJ.GET_READ_URL",
        ),
        ("OBJ.MAKE_REF('a')", "BIGQUERYGOOGLESQL:OBJ.MAKE_REF"),
        ("REGEXP_REPLACE('a', 'a', 'a')", "REGEXP_REPLACE"),
        ("REPEAT('a', 1)", "REPEAT"),
        ("RPAD('a', 1)", "RPAD"),
        ("S2_CELLIDFROMPOINT(NULL)", "S2_CELLIDFROMPOINT"),
        ("S2_COVERINGCELLIDS(NULL)", "S2_COVERINGCELLIDS"),
        ("SEARCH(1, 'x')", "BIGQUERYGOOGLESQL:SEARCH"),
        ("ST_ANGLE(NULL, NULL, NULL)", "ST_ANGLE"),
        ("ST_AREA(NULL)", "ST_AREA"),
        ("ST_ASBINARY(NULL)", "ST_ASBINARY"),
        ("ST_ASGEOJSON(NULL)", "ST_ASGEOJSON"),
        ("ST_ASTEXT(NULL)", "ST_ASTEXT"),
        ("ST_AZIMUTH(NULL, NULL)", "ST_AZIMUTH"),
        ("ST_BOUNDARY(NULL)", "ST_BOUNDARY"),
        ("ST_BOUNDINGBOX(NULL)", "ST_BOUNDINGBOX"),
        (
            "ST_BUFFER(ST_GEOGPOINT(1,2), 100, num_seg_quarter_circle => 8)",
            "ST_BUFFER",
        ),
        (
            "ST_BUFFERWITHTOLERANCE(ST_GEOGPOINT(1,2), 100, 10, use_spheroid => FALSE)",
            "ST_BUFFERWITHTOLERANCE",
        ),
        ("ST_CENTROID(NULL)", "ST_CENTROID"),
        ("ST_CLOSESTPOINT(NULL, NULL)", "ST_CLOSESTPOINT"),
        ("ST_CONTAINS(NULL, NULL)", "ST_CONTAINS"),
        ("ST_CONVEXHULL(NULL)", "ST_CONVEXHULL"),
        ("ST_COVEREDBY(NULL, NULL)", "ST_COVEREDBY"),
        ("ST_COVERS(NULL, NULL)", "ST_COVERS"),
        ("ST_DIFFERENCE(NULL, NULL)", "ST_DIFFERENCE"),
        ("ST_DIMENSION(NULL)", "ST_DIMENSION"),
        ("ST_DISJOINT(NULL, NULL)", "ST_DISJOINT"),
        (
            "ST_DISTANCE(ST_GEOGPOINT(0,0), ST_GEOGPOINT(1,1))",
            "ST_DISTANCE",
        ),
        ("ST_DUMP(NULL)", "ST_DUMP"),
        ("ST_DWITHIN(NULL, NULL, 1.0)", "ST_DWITHIN"),
        ("ST_ENDPOINT(NULL)", "ST_ENDPOINT"),
        ("ST_EQUALS(NULL, NULL)", "ST_EQUALS"),
        ("ST_EXTERIORRING(NULL)", "ST_EXTERIORRING"),
        ("ST_GEOGFROM('a')", "ST_GEOGFROM"),
        ("ST_GEOGFROMGEOJSON('a')", "ST_GEOGFROMGEOJSON"),
        ("ST_GEOGFROMTEXT('a')", "ST_GEOGFROMTEXT"),
        ("ST_GEOGFROMWKB('a')", "ST_GEOGFROMWKB"),
        ("ST_GEOGPOINTFROMGEOHASH('a')", "ST_GEOGPOINTFROMGEOHASH"),
        ("ST_GEOHASH(NULL)", "ST_GEOHASH"),
        ("ST_GEOMETRYTYPE(NULL)", "ST_GEOMETRYTYPE"),
        ("ST_HAUSDORFFDISTANCE(NULL, NULL)", "ST_HAUSDORFFDISTANCE"),
        (
            "ST_HAUSDORFFDWITHIN(NULL, NULL, 1.0)",
            "ST_HAUSDORFFDWITHIN",
        ),
        ("ST_INTERIORRINGS(NULL)", "ST_INTERIORRINGS"),
        ("ST_INTERSECTION(NULL, NULL)", "ST_INTERSECTION"),
        ("ST_INTERSECTS(NULL, NULL)", "ST_INTERSECTS"),
        ("ST_INTERSECTSBOX(NULL, 0, 0, 1, 1)", "ST_INTERSECTSBOX"),
        ("ST_ISCLOSED(NULL)", "ST_ISCLOSED"),
        ("ST_ISCOLLECTION(NULL)", "ST_ISCOLLECTION"),
        ("ST_ISEMPTY(NULL)", "ST_ISEMPTY"),
        ("ST_ISRING(NULL)", "ST_ISRING"),
        ("ST_LENGTH(NULL)", "ST_LENGTH"),
        (
            "ST_LINEINTERPOLATEPOINT(NULL, 0.5)",
            "ST_LINEINTERPOLATEPOINT",
        ),
        ("ST_LINELOCATEPOINT(NULL, NULL)", "ST_LINELOCATEPOINT"),
        ("ST_LINESUBSTRING(NULL, 0.1, 0.5)", "ST_LINESUBSTRING"),
        ("ST_MAKELINE(NULL)", "ST_MAKELINE"),
        ("ST_MAKEPOLYGON(NULL)", "ST_MAKEPOLYGON"),
        ("ST_MAKEPOLYGONORIENTED(NULL)", "ST_MAKEPOLYGONORIENTED"),
        ("ST_MAXDISTANCE(NULL, NULL)", "ST_MAXDISTANCE"),
        ("ST_NPOINTS(NULL)", "ST_NPOINTS"),
        ("ST_NUMGEOMETRIES(NULL)", "ST_NUMGEOMETRIES"),
        ("ST_NUMPOINTS(NULL)", "ST_NUMPOINTS"),
        ("ST_PERIMETER(NULL)", "ST_PERIMETER"),
        ("ST_POINTN(NULL, 1)", "ST_POINTN"),
        (
            "ST_REGIONSTATS(ST_GEOGPOINT(0,0), 'x')",
            "BIGQUERYGOOGLESQL:ST_REGIONSTATS",
        ),
        ("ST_SIMPLIFY(NULL, 1.0)", "ST_SIMPLIFY"),
        ("ST_SNAPTOGRID(NULL, 1.0)", "ST_SNAPTOGRID"),
        ("ST_STARTPOINT(NULL)", "ST_STARTPOINT"),
        ("ST_TOUCHES(NULL, NULL)", "ST_TOUCHES"),
        ("ST_UNION(NULL)", "ST_UNION"),
        ("ST_WITHIN(NULL, NULL)", "ST_WITHIN"),
        ("ST_X(NULL)", "ST_X"),
        ("ST_Y(NULL)", "ST_Y"),
        ("TEXT_ANALYZE('a')", "BIGQUERYGOOGLESQL:TEXT_ANALYZE"),
    ];
    const AS_A_CLAUSE: &[&str] = &[
        "'a' LIKE ALL ('b')",
        "'a' LIKE ALL UNNEST(['b'])",
        "'a' LIKE ANY ('b')",
        "'a' LIKE ANY UNNEST(['b'])",
        "'a' NOT LIKE ALL ('b')",
        "'a' NOT LIKE ALL UNNEST(['b'])",
        "'a' NOT LIKE ANY ('b')",
        "'a' NOT LIKE ANY UNNEST(['b'])",
    ];
    const WHEN_COLLATED: &[(&str, &str)] = &[
        ("GREATEST(COLLATE('a', 'und:ci'), 'b')", "greatest"),
        ("LEAST(COLLATE('a', 'und:ci'), 'b')", "least"),
        ("NULLIF(COLLATE('a', 'und:ci'), 'b')", "nullif"),
        (
            "RANGE_BUCKET(COLLATE('a', 'und:ci'), ['b'])",
            "range_bucket",
        ),
    ];
    const WRITTEN_AS_AN_ALIAS: &[(&str, &str)] = &[
        ("CEILING(1)", "ceiling"),
        ("CHARACTER_LENGTH('a')", "character_length"),
        ("OCTET_LENGTH('a')", "octet_length"),
        ("POWER(1, 1)", "power"),
        ("SUBSTRING('a', 1)", "substring"),
        ("REGEXP_SUBSTR('a', 'a')", "regexp_substr"),
    ];
    const EVALUATED: &[&str] = &[
        "ARRAY_FIRST([1])",
        "ARRAY_SLICE([1], 1, 1)",
        "ARRAY_INCLUDES([1], 1)",
    ];
    const SUFFIX: &str = "; failed to evaluate 'description' in table OPTIONS";
    let sql = |expression: &str| {
        format!(
            "CREATE TABLE opt_call (c STRING) OPTIONS(description = IF(({expression}) IS NULL, \
             'a', 'b'))"
        )
    };
    let cases: Vec<(String, String)> = BY_NAME
        .iter()
        .map(|(expression, name)| {
            (
                sql(expression),
                format!("Found unsupported function call '{name}'{SUFFIX}"),
            )
        })
        .chain(AS_A_CLAUSE.iter().map(|expression| {
            (
                sql(expression),
                format!(
                    "Expected constant expression but found unsupported statement or clause{SUFFIX}"
                ),
            )
        }))
        .chain(WHEN_COLLATED.iter().map(|(expression, name)| {
            (
                sql(expression),
                format!("Collation is not supported for function: {name}{SUFFIX}"),
            )
        }))
        .chain(WRITTEN_AS_AN_ALIAS.iter().map(|(expression, alias)| {
            (
                sql(expression),
                format!("Unsupported built-in function: {alias}{SUFFIX}"),
            )
        }))
        .chain(
            EVALUATED
                .iter()
                .map(|expression| (sql(expression), ACCEPTED.to_owned())),
        )
        .collect();
    let cases: Vec<(&String, &str)> = cases
        .iter()
        .map(|(sql, reply)| (sql, reply.as_str()))
        .collect();
    assert_outcomes(&cases);
}

#[test]
fn no_query_rule_reaches_an_option_value() {
    const VALUES: &[&str] = &[
        "COLLATE('a', 'binary')",
        "IF(ARRAY_INCLUDES([1], 1), 'a', 'b')",
        "IF(STRUCT(1 AS a) IS DISTINCT FROM STRUCT(2 AS a), 'a', 'b')",
        "IF(ARRAY_IS_DISTINCT([1.0, 2.0]), 'a', 'b')",
        "IF(ARRAY_IS_DISTINCT([STRUCT(1 AS a)]), 'a', 'b')",
        "IF(SAFE.ASCII(b'a') = 97, 'a', 'b')",
        "IF(SAFE.JSON_VALUE('{\"a\":1}', '$.a') = '1', 'a', 'b')",
        "IF(COLLATE('a', 'und:ci') IS DISTINCT FROM 'b', 'a', 'b')",
    ];
    const SITES: &[&str] = &[
        "ALTER TABLE KeyValue ADD COLUMN zq_c STRING OPTIONS(description = VALUE)",
        "CREATE TABLE opt_value (c STRING OPTIONS(description = VALUE))",
        "CREATE TABLE opt_value (c STRING) OPTIONS(description = VALUE)",
        "ALTER TABLE KeyValue SET OPTIONS(description = VALUE)",
        "ALTER TABLE KeyValue ALTER COLUMN Key SET OPTIONS(description = VALUE)",
        "CREATE VIEW opt_view OPTIONS(description = VALUE) AS SELECT 1 AS x",
        "CREATE VIEW opt_view (x OPTIONS(description = VALUE)) AS SELECT 1 AS x",
        "CREATE MATERIALIZED VIEW opt_mv OPTIONS(description = VALUE) AS SELECT Key FROM KeyValue",
        "CREATE SCHEMA opt_schema OPTIONS(description = VALUE)",
        "ALTER SCHEMA opt_schema SET OPTIONS(description = VALUE)",
        "CREATE FUNCTION opt_function() AS (1) OPTIONS(description = VALUE)",
        "CREATE TABLE opt_value OPTIONS(description = VALUE) AS SELECT 1 AS x",
    ];
    let cases: Vec<(String, &str)> = SITES
        .iter()
        .flat_map(|site| {
            VALUES
                .iter()
                .map(move |value| (site.replace("VALUE", value), ACCEPTED))
        })
        .collect();
    // A query rule refuses each value in a SELECT.
    assert_outcomes(&cases);
}

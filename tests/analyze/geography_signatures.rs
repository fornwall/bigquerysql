use super::analyzed;
use bigquerysql::resolved as r;

#[test]
fn geography_registry_returns_well_formed_scalar_and_composite_types() {
    for (expression, expected) in [
        (
            "ST_ANGLE(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "FLOAT64",
        ),
        ("ST_ASBINARY(CAST(NULL AS GEOGRAPHY))", "BYTES"),
        ("ST_ASGEOJSON(CAST(NULL AS GEOGRAPHY))", "STRING"),
        ("ST_ASTEXT(CAST(NULL AS GEOGRAPHY))", "STRING"),
        ("ST_GEOMETRYTYPE(CAST(NULL AS GEOGRAPHY))", "STRING"),
        (
            "ST_AZIMUTH(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "FLOAT64",
        ),
        (
            "ST_LINELOCATEPOINT(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "FLOAT64",
        ),
        ("ST_BOUNDARY(CAST(NULL AS GEOGRAPHY))", "GEOGRAPHY"),
        ("ST_CENTROID(CAST(NULL AS GEOGRAPHY))", "GEOGRAPHY"),
        ("ST_CONVEXHULL(CAST(NULL AS GEOGRAPHY))", "GEOGRAPHY"),
        ("ST_ENDPOINT(CAST(NULL AS GEOGRAPHY))", "GEOGRAPHY"),
        ("ST_EXTERIORRING(CAST(NULL AS GEOGRAPHY))", "GEOGRAPHY"),
        ("ST_STARTPOINT(CAST(NULL AS GEOGRAPHY))", "GEOGRAPHY"),
        (
            "ST_BOUNDINGBOX(CAST(NULL AS GEOGRAPHY))",
            "STRUCT<xmin FLOAT64, ymin FLOAT64, xmax FLOAT64, ymax FLOAT64>",
        ),
        ("ST_BUFFER(CAST(NULL AS GEOGRAPHY), 1.0)", "GEOGRAPHY"),
        (
            "ST_BUFFERWITHTOLERANCE(CAST(NULL AS GEOGRAPHY), 1.0, 0.5)",
            "GEOGRAPHY",
        ),
        (
            "ST_CLOSESTPOINT(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "GEOGRAPHY",
        ),
        (
            "ST_CONTAINS(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "BOOL",
        ),
        (
            "ST_COVEREDBY(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "BOOL",
        ),
        (
            "ST_COVERS(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "BOOL",
        ),
        (
            "ST_DISJOINT(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "BOOL",
        ),
        (
            "ST_EQUALS(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "BOOL",
        ),
        (
            "ST_INTERSECTS(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "BOOL",
        ),
        (
            "ST_TOUCHES(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "BOOL",
        ),
        (
            "ST_WITHIN(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "BOOL",
        ),
        (
            "ST_DIFFERENCE(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "GEOGRAPHY",
        ),
        (
            "ST_INTERSECTION(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "GEOGRAPHY",
        ),
        ("ST_DIMENSION(CAST(NULL AS GEOGRAPHY))", "INT64"),
        ("ST_NPOINTS(CAST(NULL AS GEOGRAPHY))", "INT64"),
        ("ST_NUMGEOMETRIES(CAST(NULL AS GEOGRAPHY))", "INT64"),
        ("ST_NUMPOINTS(CAST(NULL AS GEOGRAPHY))", "INT64"),
        (
            "ST_DISTANCE(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "FLOAT64",
        ),
        (
            "ST_MAXDISTANCE(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "FLOAT64",
        ),
        ("ST_DUMP(CAST(NULL AS GEOGRAPHY))", "ARRAY<GEOGRAPHY>"),
        (
            "ST_INTERIORRINGS(CAST(NULL AS GEOGRAPHY))",
            "ARRAY<GEOGRAPHY>",
        ),
        (
            "ST_DWITHIN(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY), 1.0)",
            "BOOL",
        ),
        (
            "ST_HAUSDORFFDWITHIN(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY), 1.0)",
            "BOOL",
        ),
        ("ST_GEOGFROM(CAST(NULL AS STRING))", "GEOGRAPHY"),
        ("ST_GEOGFROMGEOJSON(CAST(NULL AS STRING))", "GEOGRAPHY"),
        ("ST_GEOGFROMWKB(CAST(NULL AS STRING))", "GEOGRAPHY"),
        ("ST_GEOGPOINTFROMGEOHASH(CAST(NULL AS STRING))", "GEOGRAPHY"),
        ("ST_GEOHASH(CAST(NULL AS GEOGRAPHY))", "STRING"),
        (
            "ST_HAUSDORFFDISTANCE(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "FLOAT64",
        ),
        (
            "ST_INTERSECTSBOX(CAST(NULL AS GEOGRAPHY), 0.0, 0.0, 1.0, 1.0)",
            "BOOL",
        ),
        ("ST_ISCLOSED(CAST(NULL AS GEOGRAPHY))", "BOOL"),
        ("ST_ISCOLLECTION(CAST(NULL AS GEOGRAPHY))", "BOOL"),
        ("ST_ISEMPTY(CAST(NULL AS GEOGRAPHY))", "BOOL"),
        ("ST_ISRING(CAST(NULL AS GEOGRAPHY))", "BOOL"),
        ("ST_LENGTH(CAST(NULL AS GEOGRAPHY))", "FLOAT64"),
        ("ST_PERIMETER(CAST(NULL AS GEOGRAPHY))", "FLOAT64"),
        ("ST_X(CAST(NULL AS GEOGRAPHY))", "FLOAT64"),
        ("ST_Y(CAST(NULL AS GEOGRAPHY))", "FLOAT64"),
        (
            "ST_LINEINTERPOLATEPOINT(CAST(NULL AS GEOGRAPHY), 0.5)",
            "GEOGRAPHY",
        ),
        ("ST_SIMPLIFY(CAST(NULL AS GEOGRAPHY), 0.5)", "GEOGRAPHY"),
        ("ST_SNAPTOGRID(CAST(NULL AS GEOGRAPHY), 0.5)", "GEOGRAPHY"),
        (
            "ST_LINESUBSTRING(CAST(NULL AS GEOGRAPHY), 0.2, 0.8)",
            "GEOGRAPHY",
        ),
        (
            "ST_MAKELINE(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "GEOGRAPHY",
        ),
        (
            "ST_UNION(CAST(NULL AS GEOGRAPHY), CAST(NULL AS GEOGRAPHY))",
            "GEOGRAPHY",
        ),
        ("ST_MAKEPOLYGON(CAST(NULL AS GEOGRAPHY))", "GEOGRAPHY"),
        ("ST_MAKEPOLYGONORIENTED(ARRAY<GEOGRAPHY>[])", "GEOGRAPHY"),
        ("ST_POINTN(CAST(NULL AS GEOGRAPHY), 1)", "GEOGRAPHY"),
        (
            "ST_REGIONSTATS(CAST(NULL AS GEOGRAPHY), 'x')",
            "STRUCT<count INT64, min FLOAT64, max FLOAT64, stdDev FLOAT64, sum FLOAT64, mean FLOAT64, area FLOAT64>",
        ),
        ("S2_CELLIDFROMPOINT(CAST(NULL AS GEOGRAPHY))", "INT64"),
        (
            "S2_COVERINGCELLIDS(CAST(NULL AS GEOGRAPHY))",
            "ARRAY<INT64>",
        ),
    ] {
        let sql = format!("SELECT {expression} AS result");
        let r::Statement::Query(query) = analyzed(&sql) else {
            unreachable!()
        };
        assert_eq!(
            query.output_columns[0].column.ty.to_string(),
            expected,
            "{sql}"
        );
    }
}

#[test]
fn nearest_neighbors_carries_the_first_argument_type_through_its_array_result() {
    for (expression, expected) in [
        ("1", "ARRAY<STRUCT<neighbor INT64, distance FLOAT64>>"),
        (
            "STRUCT(1 AS x)",
            "ARRAY<STRUCT<neighbor STRUCT<x INT64>, distance FLOAT64>>",
        ),
    ] {
        let sql = format!(
            "SELECT ST_NEAREST_NEIGHBORS({expression}, ST_GEOGPOINT(0,0), \
             ST_GEOGPOINT(1,1), 2) OVER () FROM UNNEST([1])"
        );
        let r::Statement::Query(query) = analyzed(&sql) else {
            unreachable!()
        };
        assert_eq!(
            query.output_columns[0].column.ty.to_string(),
            expected,
            "{sql}"
        );
    }
}

#[test]
fn named_geography_overloads_store_arguments_in_signature_order() {
    let statement = analyzed("SELECT ST_GEOGFROMWKB(b'', planar => FALSE, oriented => TRUE)");
    let call = r::visit::Node::Statement(&statement)
        .descendants()
        .find_map(|node| {
            let r::Expr::FunctionCall {
                function,
                args,
                signature,
                ..
            } = node.as_expr()?
            else {
                return None;
            };
            (*function
                == bigquerysql::resolved::Function::Builtin(
                    bigquerysql::resolved::BuiltinFunction::StGeogfromwkb,
                ))
            .then_some((args, signature))
        })
        .unwrap();
    assert!(matches!(
        &call.0[1],
        r::Expr::Literal {
            value: r::Value::Bool(true),
            ..
        }
    ));
    assert!(matches!(
        &call.0[2],
        r::Expr::Literal {
            value: r::Value::Bool(false),
            ..
        }
    ));
    let signature = call.1.arguments(call.0);
    assert_eq!(signature[1].name(), Some("oriented"));
    assert_eq!(signature[2].name(), Some("planar"));
    assert_eq!(signature[3].occurrences, 1);
    assert!(matches!(
        &call.0[3],
        r::Expr::Literal {
            value: r::Value::Bool(false),
            ..
        }
    ));
}

#[test]
fn geography_optional_defaults_are_materialized_only_for_the_selected_signature() {
    use bigquerysql::resolved::BuiltinFunction as B;
    for (sql, builtin, skip, expected) in [
        (
            "SELECT S2_CELLIDFROMPOINT(NULL)",
            B::S2Cellidfrompoint,
            1,
            vec![r::Value::Int64(30)],
        ),
        (
            "SELECT S2_COVERINGCELLIDS(NULL)",
            B::S2Coveringcellids,
            1,
            vec![
                r::Value::Int64(0),
                r::Value::Int64(30),
                r::Value::Int64(8),
                r::Value::Float64(0.0),
            ],
        ),
        (
            "SELECT ST_BUFFER(NULL, 1)",
            B::StBuffer,
            2,
            vec![
                r::Value::Float64(8.0),
                r::Value::Bool(false),
                r::Value::String("ROUND".into()),
                r::Value::String("BOTH".into()),
            ],
        ),
        (
            "SELECT ST_BUFFERWITHTOLERANCE(NULL, 1, 0.5)",
            B::StBufferwithtolerance,
            3,
            vec![
                r::Value::Bool(false),
                r::Value::String("ROUND".into()),
                r::Value::String("BOTH".into()),
            ],
        ),
        ("SELECT ST_GEOGFROMWKB(b'')", B::StGeogfromwkb, 1, vec![]),
        (
            "SELECT ST_GEOGFROMWKB(b'', make_valid => TRUE)",
            B::StGeogfromwkb,
            1,
            vec![
                r::Value::Bool(false),
                r::Value::Bool(false),
                r::Value::Bool(true),
            ],
        ),
        (
            "SELECT ST_GEOGFROMTEXT('POINT(0 0)')",
            B::StGeogfromtext,
            1,
            vec![],
        ),
        (
            "SELECT ST_GEOGFROMTEXT('POINT(0 0)', planar => TRUE)",
            B::StGeogfromtext,
            1,
            vec![
                r::Value::Bool(false),
                r::Value::Bool(true),
                r::Value::Bool(false),
            ],
        ),
        (
            "SELECT ST_GEOGFROMGEOJSON('{}')",
            B::StGeogfromgeojson,
            1,
            vec![],
        ),
        (
            "SELECT ST_HAUSDORFFDISTANCE(NULL, NULL)",
            B::StHausdorffdistance,
            2,
            vec![r::Value::Bool(false)],
        ),
        (
            "SELECT ST_HAUSDORFFDWITHIN(NULL, NULL, 1)",
            B::StHausdorffdwithin,
            3,
            vec![r::Value::Bool(false)],
        ),
    ] {
        let statement = analyzed(sql);
        let (args, signature) = r::visit::Node::Statement(&statement)
            .descendants()
            .find_map(|node| {
                let r::Expr::FunctionCall {
                    function,
                    args,
                    signature,
                    ..
                } = node.as_expr()?
                else {
                    return None;
                };
                (*function == bigquerysql::resolved::Function::Builtin(builtin))
                    .then_some((args, signature))
            })
            .unwrap();
        let actual = args[skip..]
            .iter()
            .map(|arg| {
                let r::Expr::Literal {
                    value,
                    has_explicit_type,
                    ..
                } = arg
                else {
                    panic!("{sql}: default must be literal");
                };
                assert!(!has_explicit_type, "{sql}");
                value.clone()
            })
            .collect::<Vec<_>>();
        assert_eq!(actual, expected, "{sql}");
        let concrete = signature.arguments(args);
        for slot in concrete.iter().skip(skip) {
            assert_eq!(slot.occurrences, usize::from(!expected.is_empty()), "{sql}");
        }
    }
}

use crate::support::{assert_parses, assert_script_parses, assert_script_unsupported};

#[test]
fn every_script_the_parser_accepts() {
    assert_parses(&[
        "call schema.myprocedure()",
        "call myprocedure(MODEL my.model)",
        "call myprocedure(CONNECTION DEFAULT)",
        "call myprocedure(CONNECTION my.connection)",
        "call myprocedure(TABLE my.table, (SELECT * FROM my.another_table), mytvf(1, 2))",
        "call myprocedure(@test_param_bool)",
        "call myprocedure(@@sysvar)",
        "CALL fn(?)",
        "CALL fn(@x)",
    ]);
}

#[test]
fn every_script_the_script_root_accepts() {
    assert_script_parses(&[
        "RAISE;",
        "SELECT RAISE, MESSAGE FROM t;",
        "`sel ect`: BEGIN END;",
        "REPEAT until: BEGIN END; UNTIL true END REPEAT;",
        "BEGIN exception: BEGIN END; END;",
        "IF true THEN elseif: BEGIN END; END IF;",
        "BEGIN begin: BEGIN END; END;",
        "BEGIN loop: LOOP END LOOP; END;",
        "LOOP SELECT 1; until: BEGIN END; END LOOP;",
        "align: BEGIN END;",
        "GRAPH g MATCH (a:begin),(a:forum),(a:while),(a:loop),(a:repeat) RETURN a;",
        "SELECT NEW T {begin: 1};",
    ]);
}

#[test]
fn every_script_the_script_root_calls_unported() {
    assert_script_unsupported(&[
        "CREATE PROCEDURE p() BEGIN SELECT 1; END;\nSELECT COUNT() WITHIN (RANGE FROM 1 TO 2) FROM t;",
    ]);
    assert_script_parses(&[
        "SELECT 1;\nALTER PRIVILEGE RESTRICTION ON SELECT ON TABLE t ADD ('a');",
    ]);
}

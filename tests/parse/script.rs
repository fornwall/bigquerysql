use crate::nestings::ParseRoot;
use crate::support::{assert_accepts, assert_parses};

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
    assert_accepts(
        ParseRoot::Script,
        &[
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
            "SELECT 1;\nALTER PRIVILEGE RESTRICTION ON SELECT ON TABLE t ADD ('a');",
        ],
    );
}

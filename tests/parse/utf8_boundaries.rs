use bigquerysql::{
    parse, parse_expression, parse_script, parse_script_statements, parse_statements, parse_type,
};

const CONTEXTS: &[&str] = &[
    "SELECT HOLE",
    "SELECT `HOLE`",
    "SELECT `a\\HOLE`",
    "SELECT `\\HOLE`",
    "SELECT 'HOLE'",
    "SELECT 'a\\HOLE'",
    "SELECT '\\HOLE'",
    "SELECT \"\\HOLE\"",
    "SELECT '''a\\HOLE'''",
    "SELECT \"\"\"\\HOLE\"\"\"",
    "SELECT r'\\HOLE'",
    "SELECT b'\\HOLE'",
    "SELECT rb'\\HOLE'",
    "SELECT br'''\\HOLE'''",
    "SELECT 1HOLE",
    "SELECT 1.5HOLE",
    "SELECT 1e5HOLE",
    "SELECT 0x1HOLE",
    "SELECT 1.5e+2HOLE",
    "SELECT @HOLE",
    "SELECT @@HOLE",
    "SELECT $HOLE",
    "SELECT $$HOLE",
    "SELECT $1HOLE",
    "SELECT aHOLEb",
    "SELECT a.HOLE",
    "SELECT a.`HOLE`",
    "SELECT # HOLE\n1",
    "SELECT -- HOLE\n1",
    "SELECT /* HOLE */ 1",
    "SELECT /* HOLE",
    "SELECT HOLE FROM t",
    "HOLE",
    "SELECT 'a' HOLE 'b'",
    "SELECT \\HOLE",
    "SELECT 1 |> WHERE HOLE",
    "SELECT ~HOLE",
    "SELECT a[HOLE]",
    "SELECT 'unterminated\\HOLE",
    "SELECT `unterminated\\HOLE",
];

const CHARS: &[&str] = &[
    "é",
    "\u{a0}",
    "€",
    "\u{2000}",
    "\u{202f}",
    "\u{205f}",
    "\u{3000}",
    "\u{feff}",
    "𝄞",
    "\u{10ffff}",
    "日本語",
];

/// What fills a hole, with `C` for one of [`CHARS`].
const FILLERS: &[&str] = &[
    "C", "CC", "\\C", "C\\", "aC", "Ca", "\\C\\C", "C'", "C\"", "C`", "\\C'", "\\C`", "\\C\"",
    "C\n", "\\C\r\n", "C0", "_C",
];

fn through_every_entry_point(sql: &str) {
    let _ = parse(sql);
    let _ = parse_script(sql);
    let _ = parse_expression(sql);
    let _ = parse_type(sql);
    let _ = parse_statements(sql).count();
    let _ = parse_script_statements(sql).count();
}

#[test]
fn no_multibyte_input_makes_a_token_end_mid_character() {
    let mut inputs = 0;
    for context in CONTEXTS {
        for (filler, char) in FILLERS
            .iter()
            .flat_map(|f| CHARS.iter().map(move |c| (f, c)))
        {
            let sql = context.replace("HOLE", &filler.replace('C', char));
            for (end, _) in sql.char_indices().skip(1).chain([(sql.len(), ' ')]) {
                through_every_entry_point(&sql[..end]);
                inputs += 1;
            }
        }
    }
    assert!(inputs > 50_000, "the sweep shrank to {inputs} inputs");
}

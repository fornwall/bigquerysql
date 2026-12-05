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

fn payloads() -> Vec<String> {
    let mut out = Vec::new();
    for c in CHARS {
        for shape in [
            (*c).to_string(),
            format!("{c}{c}"),
            format!("\\{c}"),
            format!("{c}\\"),
            format!("a{c}"),
            format!("{c}a"),
            format!("\\{c}\\{c}"),
            format!("{c}'"),
            format!("{c}\""),
            format!("{c}`"),
            format!("\\{c}'"),
            format!("\\{c}`"),
            format!("\\{c}\""),
            format!("{c}\n"),
            format!("\\{c}\r\n"),
            format!("{c}0"),
            format!("_{c}"),
        ] {
            out.push(shape);
        }
    }
    out
}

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
    let payloads = payloads();
    let mut probed = 0usize;
    for ctx in CONTEXTS {
        for payload in &payloads {
            let sql = ctx.replace("HOLE", payload);
            through_every_entry_point(&sql);
            probed += 1;
            for cut in 1..sql.len() {
                if sql.is_char_boundary(cut) {
                    through_every_entry_point(&sql[..cut]);
                    probed += 1;
                }
            }
        }
    }
    assert!(probed > 50_000, "the sweep shrank to {probed} inputs");
}

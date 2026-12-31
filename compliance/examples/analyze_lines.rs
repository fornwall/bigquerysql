#![forbid(unsafe_code)]

use bigquerysql::{ErrorKind, analyze};
use bigquerysql_compliance::corpus::format::{escape_one_line, unescape_one_line};
use bigquerysql_compliance::reference::catalog::read_catalog;

/// The table `sweep` and the graphs `g2` and `g4` of scripts/bq_fixtures.sql.
const CATALOG: &str = "\
table sweep(c_bool BOOL, c_int64 INT64, c_float64 FLOAT64, c_numeric NUMERIC,
    c_bignumeric BIGNUMERIC, c_string STRING, c_bytes BYTES, c_date DATE, c_datetime DATETIME,
    c_time TIME, c_timestamp TIMESTAMP, c_interval INTERVAL, c_json JSON, c_arr_int64 ARRAY<INT64>,
    c_arr_string ARRAY<STRING>, c_arr_float64 ARRAY<FLOAT64>, c_struct STRUCT<x INT64>)
table g_person(id INT64, name STRING)
table pk1_t(id INT64, other INT64)
table g_knows(src INT64, dst INT64, since STRING)
CREATE PROPERTY GRAPH sq_scratch.g2 NODE TABLES (g_person KEY(id) LABEL Person)
CREATE PROPERTY GRAPH sq_scratch.g4
    NODE TABLES (g_person KEY(id) LABEL Person, pk1_t KEY(id) LABEL Other)
    EDGE TABLES (g_knows KEY(src, dst) SOURCE KEY(src) REFERENCES g_person(id)
    DESTINATION KEY(dst) REFERENCES pk1_t(id) LABEL Knows PROPERTIES(since))
";

/// Prints `<sql>\t<verdict>\t<error>` for each line of the file in the first argument.
fn main() {
    let path = std::env::args().nth(1);
    let path = path.expect("usage: analyze_lines <cases>");
    let text = std::fs::read_to_string(&path).expect("read cases");
    let catalog = read_catalog(CATALOG);
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let sql = unescape_one_line(line);
        let (verdict, message) = match analyze(&sql, &catalog) {
            Ok(_) => ("ACCEPTS", String::new()),
            Err(error) => {
                let kind = match error.kind() {
                    ErrorKind::Lex => "LEX",
                    ErrorKind::Parse => "PARSE",
                    ErrorKind::Analysis(_) => "ANALYSIS",
                    ErrorKind::Unsupported => "UNSUPPORTED",
                };
                (kind, error.to_string())
            }
        };
        let (sql, message) = (escape_one_line(&sql), escape_one_line(&message));
        println!("{sql}\t{verdict}\t{message}");
    }
}

use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use bigquerysql::REQUIRED_STACK_SIZE;

/// Every recorded statement, cut before each of its words, with and without a token there
/// that rarely fits.
fn cut_statements() -> Vec<String> {
    let mut cut = Vec::new();
    for entry in std::fs::read_dir("tests/parse").expect("the directory exists") {
        let path = entry.expect("a directory entry").path();
        if path.extension().is_none_or(|extension| extension != "txt") {
            continue;
        }
        let cases = std::fs::read_to_string(&path).expect("a case file is text");
        for sql in cases.lines().filter(|line| !line.starts_with([' ', '#'])) {
            let starts_word = |&(at, c): &(usize, char)| {
                let after_word = sql[..at].ends_with(char::is_alphanumeric);
                !c.is_whitespace() && !(c.is_alphanumeric() && after_word)
            };
            for (at, _) in sql.char_indices().filter(starts_word) {
                cut.push(sql[..at].to_string());
                cut.push(format!("{} ]", &sql[..at]));
            }
        }
    }
    cut
}

#[test]
fn parsing_ends_wherever_a_statement_fails() {
    let (sender, parsing) = channel();
    let parse_all = move || {
        for sql in cut_statements() {
            sender.send(sql.clone()).expect("the test is waiting");
            let _ = bigquerysql::parse_script(&sql);
            let _ = bigquerysql::parse_expression(&sql);
        }
    };
    let parser = std::thread::Builder::new()
        .stack_size(REQUIRED_STACK_SIZE)
        .spawn(parse_all)
        .expect("a thread starts");
    let mut sql = String::new();
    loop {
        match parsing.recv_timeout(Duration::from_secs(5)) {
            Ok(next) => sql = next,
            Err(RecvTimeoutError::Timeout) => panic!("parsing does not end: `{sql}`"),
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    assert!(parser.join().is_ok(), "parsing panics: `{sql}`");
}

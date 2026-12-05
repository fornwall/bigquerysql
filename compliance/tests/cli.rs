#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::process::{Command, Output};

fn run(args: &[impl AsRef<OsStr>]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bigquerysql-compliance"))
        .args(args)
        .env("GOOGLESQL_DIR", "/bigquerysql-compliance-missing-corpus")
        .output()
        .expect("run compliance CLI")
}

#[test]
fn help_succeeds_without_a_corpus() {
    for flag in ["--help", "-h"] {
        let output = run(&[flag]);
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let help = String::from_utf8(output.stdout).expect("UTF-8 help");
        assert!(
            help.starts_with("Usage: bigquerysql-compliance [--update]\n"),
            "{help}"
        );
    }
}

#[test]
fn invalid_arguments_fail_before_loading_the_corpus_or_updating_statuses() {
    for (args, message) in [
        (vec!["--udpate"], "unexpected argument \"--udpate\""),
        (vec!["--update", "parser"], "unexpected argument \"parser\""),
        (vec!["--", "--update"], "unexpected argument \"--\""),
        (vec![""], "unexpected argument \"\""),
    ] {
        let output = run(&args);
        assert!(!output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let error = String::from_utf8(output.stderr).expect("UTF-8 error");
        assert!(error.starts_with("error: "), "{error}");
        assert!(error.contains(message), "{error}");
        assert!(!error.contains("panicked"), "{error}");
    }
}

#[test]
fn a_missing_corpus_is_an_error_that_says_where_to_point() {
    let output = run(&[] as &[&str]);
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let error = String::from_utf8(output.stderr).expect("UTF-8 error");
    assert!(error.starts_with("error: "), "{error}");
    assert!(error.contains("GOOGLESQL_DIR"), "{error}");
    assert!(!error.contains("panicked"), "{error}");
}

#[cfg(unix)]
#[test]
fn invalid_unicode_is_an_argument_error_without_a_panic() {
    use std::os::unix::ffi::OsStrExt;

    let output = run(&[OsStr::from_bytes(b"\xff")]);
    assert!(!output.status.success(), "{output:?}");
    let error = String::from_utf8(output.stderr).expect("UTF-8 error");
    assert!(error.contains("is not valid UTF-8"), "{error}");
    assert!(!error.contains("panicked"), "{error}");
}

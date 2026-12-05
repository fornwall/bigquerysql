use std::ffi::OsString;

pub(crate) const HELP: &str = "Usage: bigquerysql-compliance [--update]

Score the parser and analyzer against the GoogleSQL corpora. Normal runs are
offline.

  --update     Rewrite data/<tier>/cases.txt with this run's statuses and
               reasons, for review.
  -h, --help   Show this help.

Any status or reason change makes a normal run fail, including improvements,
as does a committed file that is not byte for byte what --update writes.
Fetch the corpora first with scripts/fetch-googlesql.sh.";

#[derive(Debug, Default)]
pub(crate) struct Options {
    pub(crate) update: bool,
    pub(crate) help: bool,
}

pub(crate) fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Options, String> {
    let mut options = Options::default();
    for arg in args {
        let arg = arg
            .into_string()
            .map_err(|arg| format!("argument {arg:?} is not valid UTF-8"))?;
        match arg.as_str() {
            "--update" => options.update = true,
            "-h" | "--help" => options.help = true,
            _ => return Err(format!("unexpected argument {arg:?}; use --help for usage")),
        }
    }
    Ok(options)
}

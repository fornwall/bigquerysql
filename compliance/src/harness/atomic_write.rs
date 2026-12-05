use std::fs;
use std::io::{self, Write};
use std::path::Path;

pub fn write(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> io::Result<()> {
    write_before_rename(path.as_ref(), contents.as_ref(), || Ok(()))
}

fn write_before_rename(
    path: &Path,
    contents: &[u8],
    before_rename: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let permissions = match fs::metadata(path) {
        Ok(metadata) => Some(metadata.permissions()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if path.file_name().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} has no file name", path.display()),
        ));
    }
    let mut builder = tempfile::Builder::new();
    builder.prefix(".bigquerysql-compliance-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o666));
    }
    let mut temporary = builder.tempfile_in(path.parent().unwrap_or_else(|| Path::new("")))?;
    temporary.write_all(contents)?;
    let temporary = temporary.into_temp_path();
    if let Some(permissions) = permissions {
        fs::set_permissions(&temporary, permissions)?;
    }
    before_rename()?;
    temporary.persist(path).map_err(|error| error.error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn entries(directory: &Path) -> Vec<OsString> {
        fs::read_dir(directory)
            .expect("read test directory")
            .map(|entry| entry.expect("read directory entry").file_name())
            .collect()
    }

    #[cfg(unix)]
    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("set target mode");
    }

    #[cfg(not(unix))]
    fn set_mode(_path: &Path, _mode: u32) {}

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path)
            .expect("read target mode")
            .permissions()
            .mode()
            & 0o777
    }

    #[cfg(not(unix))]
    fn mode(_path: &Path) -> u32 {
        0o640
    }

    #[test]
    fn success_replaces_exact_bytes_and_preserves_the_mode() {
        let directory = tempfile::tempdir().expect("create test directory");
        let target = directory.path().join("ledger.txt");
        fs::write(&target, b"old\n").expect("seed target");
        set_mode(&target, 0o640);

        write(&target, b"header\nz\na\n").expect("replace target");

        assert_eq!(fs::read(&target).expect("read target"), b"header\nz\na\n");
        assert_eq!(mode(&target), 0o640);
        assert_eq!(entries(directory.path()), [OsString::from("ledger.txt")]);
    }

    #[test]
    fn a_new_target_uses_the_same_permissions_as_an_ordinary_file() {
        let directory = tempfile::tempdir().expect("create test directory");
        let baseline = directory.path().join("ordinary.txt");
        fs::write(&baseline, b"baseline").expect("create ordinary file");
        let target = directory.path().join("ledger.txt");

        write(&target, b"new ledger").expect("create target");

        assert_eq!(fs::read(&target).expect("read target"), b"new ledger");
        assert_eq!(mode(&target), mode(&baseline));
    }

    #[test]
    fn failure_before_rename_preserves_the_target_and_removes_the_temporary() {
        let directory = tempfile::tempdir().expect("create test directory");
        let target = directory.path().join("ledger.txt");
        fs::write(&target, b"settled evidence\n").expect("seed target");
        set_mode(&target, 0o640);

        let error = write_before_rename(&target, b"replacement\n", || {
            Err(io::Error::other("injected before rename"))
        })
        .expect_err("injected failure must escape");

        assert_eq!(error.to_string(), "injected before rename");
        assert_eq!(
            fs::read(&target).expect("read target"),
            b"settled evidence\n"
        );
        assert_eq!(mode(&target), 0o640);
        assert_eq!(entries(directory.path()), [OsString::from("ledger.txt")]);
    }
}

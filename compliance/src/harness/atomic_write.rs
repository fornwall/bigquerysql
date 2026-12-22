use std::fs;
use std::io::{self, Write};
use std::path::Path;

/// Replaces a file as a whole or not at all, and keeps its permissions.
pub fn write(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> io::Result<()> {
    let path = path.as_ref();
    let mut builder = tempfile::Builder::new();
    builder.prefix(".bigquerysql-compliance-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Without the bits of the umask, as for any other new file.
        builder.permissions(fs::Permissions::from_mode(0o666));
    }
    let mut temporary = builder.tempfile_in(path.parent().unwrap_or_else(|| Path::new("")))?;
    temporary.write_all(contents.as_ref())?;
    match fs::metadata(path) {
        Ok(metadata) => fs::set_permissions(temporary.path(), metadata.permissions())?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    temporary.persist(path)?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_file_is_replaced_with_its_permissions_or_left_alone() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().expect("create a directory");
    let path = |name: &str| directory.path().join(name);
    let mode = |name: &str| {
        let metadata = fs::metadata(path(name)).expect("read the mode");
        metadata.permissions().mode() & 0o777
    };
    fs::write(path("old"), "old\n").expect("create a file");
    fs::set_permissions(path("old"), fs::Permissions::from_mode(0o640)).expect("set the mode");
    write(path("old"), "header\nz\na\n").expect("replace the file");
    assert_eq!(
        fs::read(path("old")).expect("read the file"),
        b"header\nz\na\n"
    );
    assert_eq!(mode("old"), 0o640);

    fs::write(path("ordinary"), "").expect("create a file");
    write(path("new"), "new").expect("create the file");
    assert_eq!(fs::read(path("new")).expect("read the file"), b"new");
    assert_eq!(mode("new"), mode("ordinary"));

    // The last step fails for a directory.
    fs::create_dir(path("directory")).expect("create a directory");
    write(path("directory"), "contents").expect_err("a directory is no file");
    let entries = fs::read_dir(directory.path()).expect("read the directory");
    let mut names: Vec<_> = entries
        .map(|entry| entry.expect("read an entry").file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["directory", "new", "old", "ordinary"]);
}

use std::fs;
use std::io;
use std::path::Path;

fn check_modules(root: &Path, relative: &Path) -> io::Result<()> {
    for entry in fs::read_dir(root.join(relative))? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let name = entry.file_name();
        if kind.is_dir() {
            check_modules(root, &relative.join(name))?;
        } else if kind.is_file() && name.as_encoded_bytes().eq_ignore_ascii_case(b"mod.rs") {
            panic!(
                "{}: declare the directory module in a sibling .rs file instead",
                relative.join(name).display()
            );
        }
    }
    Ok(())
}

#[test]
fn rust_directory_modules_use_sibling_files() -> io::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("build-tools lives under crates/");
    let support = Path::new("build-support");
    if fs::symlink_metadata(root.join(support))?.is_dir() {
        check_modules(root, support)?;
    }

    // Scan source trees, not Cargo target directories or generated OUT_DIR files.
    for member in fs::read_dir(root.join("crates"))? {
        let member = member?;
        if !member.file_type()?.is_dir() {
            continue;
        }
        for source in fs::read_dir(member.path())? {
            let source = source?;
            if source.file_type()?.is_dir()
                && matches!(source.file_name().to_str(), Some("src" | "tests" | "examples" | "benches"))
            {
                let relative = Path::new("crates").join(member.file_name()).join(source.file_name());
                check_modules(root, &relative)?;
            }
        }
    }
    Ok(())
}

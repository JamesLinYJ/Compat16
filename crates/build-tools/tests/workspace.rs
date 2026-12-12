use std::{
    fs,
    path::{Path, PathBuf},
};
use toml::{Table, Value};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &Path) -> Table {
    fs::read_to_string(path).unwrap().parse().unwrap()
}

fn crates() -> impl Iterator<Item = PathBuf> {
    fs::read_dir(root().join("crates"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.join("Cargo.toml").is_file())
}

#[test]
fn pinned_compiler_and_crates_share_the_workspace_contract() {
    let manifest = read(&root().join("Cargo.toml"));
    let package = &manifest["workspace"]["package"];
    let toolchain = read(&root().join("rust-toolchain.toml"));
    let pin = toolchain["toolchain"]["channel"].as_str().unwrap();
    let version = package["rust-version"].as_str().unwrap();
    assert_eq!(pin.rsplit_once('.').unwrap().0, version);
    assert_eq!(package["edition"].as_str(), Some("2024"));
    assert!(root().join("Cargo.lock").is_file());
    for dir in crates() {
        let manifest = read(&dir.join("Cargo.toml"));
        for field in ["edition", "rust-version"] {
            let inherited = manifest["package"][field]
                .get("workspace")
                .and_then(Value::as_bool);
            assert_eq!(inherited, Some(true), "{}: {field}", dir.display());
        }
        assert_eq!(
            manifest["lints"]["workspace"].as_bool(),
            Some(true),
            "{}",
            dir.display()
        );
    }
}

fn runtime_dependencies(manifest: &Table) -> impl Iterator<Item = &str> {
    let targets = manifest
        .get("target")
        .and_then(Value::as_table)
        .into_iter()
        .flat_map(|t| t.values())
        .filter_map(Value::as_table);
    std::iter::once(manifest)
        .chain(targets)
        .filter_map(|t| t.get("dependencies")?.as_table())
        .flat_map(|deps| deps.iter())
        .map(|(name, dep)| dep.get("package").and_then(Value::as_str).unwrap_or(name))
}

#[test]
fn guest_crates_do_not_depend_on_native_services_or_windows_bindings() {
    for dir in crates() {
        let manifest = read(&dir.join("Cargo.toml"));
        let name = manifest["package"]["name"].as_str().unwrap();
        if !matches!(
            name,
            "guest-core"
                | "x86-cpu"
                | "devices"
                | "dos-kernel"
                | "dpmi"
                | "formats"
                | "win16-abi"
                | "runtime"
                | "graphics"
                | "xms"
                | "text-codec"
        ) {
            continue;
        }
        for dep in runtime_dependencies(&manifest) {
            assert!(
                !matches!(dep, "host-services" | "windows" | "winapi")
                    && !dep.starts_with("windows-"),
                "{name} imports {dep}"
            );
        }
    }
}

#[test]
fn dependency_scan_includes_target_specific_renames_and_excludes_build_tools() {
    let fixture: Table = r#"
        [dependencies]
        guest-core = "1"
        [target.'cfg(windows)'.dependencies]
        sys = { package = "windows-sys", version = "1" }
        [build-dependencies]
        windows-bindgen = "1"
    "#
    .parse()
    .unwrap();
    assert_eq!(
        runtime_dependencies(&fixture).collect::<Vec<_>>(),
        ["guest-core", "windows-sys"]
    );
}

#[test]
fn source_layout_excludes_directory_roots_and_generated_abi_tables() {
    let mut pending: Vec<_> = crates()
        .flat_map(|dir| [dir.join("src"), dir.join("tests")])
        .filter(|dir| dir.is_dir())
        .collect();
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                pending.push(entry.path());
            } else {
                assert!(
                    !matches!(
                        entry.file_name().to_str(),
                        Some("mod.rs" | "win16_exports.rs" | "win16_bindings.rs")
                    ),
                    "unexpected source file {}",
                    entry.path().display()
                );
            }
        }
    }
}

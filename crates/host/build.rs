use std::{env, fs, path::PathBuf};

#[path = "build/com_names.rs"]
mod com_names;
#[path = "../../build-support/windows_resources.rs"]
mod windows_resources;

const WINDOWS_COM_INTERFACES: &str = include_str!("windows_com_bindings.txt");

fn main() {
    windows_resources::link_resources(&["compat16host"]);
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build/com_names.rs");
    println!("cargo:rerun-if-changed=windows_com_bindings.txt");
    println!("cargo:rerun-if-env-changed=CARGO_CFG_TARGET_OS");

    let target_os = env::var("CARGO_CFG_TARGET_OS")
        .expect("Cargo must set CARGO_CFG_TARGET_OS for the host build script");
    if target_os != "windows" {
        return;
    }

    let out_dir = PathBuf::from(
        env::var_os("OUT_DIR").expect("Cargo must set OUT_DIR for the host build script"),
    );
    // windows-sys supplies the native LZ functions. Only the callable COM
    // interfaces and their callback implementations need a metadata build.
    let com_output = out_dir.join("host_com_bindings.rs");
    let com_path = com_output
        .to_str()
        .expect("Cargo OUT_DIR must be Unicode for COM bindings");
    let (_, sdk) = windows_bindgen::builder()
        .output(out_dir.join("sdk_com_bindings.rs"))
        .implements(["Windows.Win32.IOleClientSite", "Windows.Win32.IAdviseSink"])
        .filters(
            WINDOWS_COM_INTERFACES
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('#')),
        )
        .write_diff();
    fs::write(&com_output, com_names::project(&sdk)).expect("write native COM bindings");
    let com_bridge = format!("#[path = {com_path:?}]\npub(super) mod generated;\n");
    fs::write(out_dir.join("host_com_bindings_module.rs"), com_bridge)
        .expect("write the host COM bindings module bridge");
}

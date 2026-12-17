//! Exercise Add and process teardown through the production Windows host.
use super::{GuestTextCodec, Win16HostAtomName, delete, encode_found_name, find, query_name};
use crate::windows::{ConsolePolicy, WindowsHost};
use runtime::RuntimeHost;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn global_atom_references_survive_the_adding_applications_exit() {
    const NAME_VARIABLE: &str = "COMPAT16_TEST_GLOBAL_ATOM_NAME";
    const TEST: &str =
        "windows::win16_atoms::tests::global_atom_references_survive_the_adding_applications_exit";

    if let Ok(name) = std::env::var(NAME_VARIABLE) {
        let mut host = WindowsHost::new_with_console_policy(
            &std::env::current_dir().unwrap(),
            437,
            1252,
            ConsolePolicy::Inherit,
        )
        .unwrap();
        let atom = host
            .win16_global_add_atom(Win16HostAtomName::String(name.as_bytes()))
            .unwrap();
        assert!(atom >= 0xc000);
        let upper = name.to_ascii_uppercase();
        assert_eq!(
            host.win16_global_add_atom(Win16HostAtomName::String(upper.as_bytes()))
                .unwrap(),
            atom
        );
        return;
    }

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!("Compat16 Global Atom {} {stamp}", std::process::id());
    let codec = GuestTextCodec::new(1252).unwrap();
    let lookup = || find(codec, Win16HostAtomName::String(name.as_bytes())).unwrap();
    assert_eq!(lookup(), 0);

    // Remove only outstanding references to our fresh name on an assertion failure.
    struct Cleanup<'a>(&'a dyn Fn() -> u16);
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            for _ in 0..2 {
                let atom = (self.0)();
                if atom == 0 {
                    break;
                }
                let _ = delete(atom);
            }
        }
    }
    let _cleanup = Cleanup(&lookup);
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", TEST])
        .env(NAME_VARIABLE, &name)
        .status()
        .unwrap();
    assert!(status.success());
    let atom = lookup();
    assert!(atom >= 0xc000, "the other application has already exited");
    let (spelling, copied) = query_name(codec, atom, 256).unwrap().unwrap();
    assert_eq!(&spelling[..usize::from(copied)], name.as_bytes());

    delete(atom).unwrap();
    assert_eq!(lookup(), atom);
    delete(atom).unwrap();
    assert_eq!(lookup(), 0);
}

#[test]
fn confirmed_global_atom_encoding_failure_has_no_guest_write() {
    let codec = GuestTextCodec::new(65001).unwrap();
    assert_eq!(
        encode_found_name(codec, &[0xd800], 16).unwrap(),
        (vec![], 0)
    );
    // A valid character that requires two UTF-8 bytes leaves room only for NUL.
    assert_eq!(
        encode_found_name(codec, &[0x00e9], 2).unwrap(),
        (vec![0], 0)
    );
}

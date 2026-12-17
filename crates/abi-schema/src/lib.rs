//! Shared schema for attributes recorded on guest export declarations.
//!
//! Architecture constraints remain separate metadata and are not encoded in
//! this bit field.

#![forbid(unsafe_code)]

pub mod manifest;

use bitflags::bitflags;

bitflags! {
    /// Named export attributes with stable numeric values used by generated
    /// declaration tables.
    #[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
    pub struct ExportAttributes: u16 {
        const NO_RELAY = 1;
        const NONAME = 2;
        const RET16 = 4;
        const RET64 = 8;
        const REGISTER = 16;
        const PRIVATE = 32;
        const ORDINAL = 64;
        const STACK_PROLOG = 128;
        const LEGACY_I386 = 256;
        const FORWARDED = 512;
        /// The function has no return value; guest AX/DX remain unspecified.
        const RETVOID = 1024;
    }
}

/// Strip exactly one conventional Win16 suffix from a guest module name.
/// Leave paths, whitespace, case and non-ASCII bytes of the stem intact.
pub fn strip_module_suffix(module: &[u8]) -> &[u8] {
    [b".EXE".as_slice(), b".DLL", b".DRV", b".MOD"]
        .into_iter()
        .find_map(|suffix| {
            let start = module.len().checked_sub(suffix.len())?;
            module[start..]
                .eq_ignore_ascii_case(suffix)
                .then_some(&module[..start])
        })
        .unwrap_or(module)
}

#[test]
fn module_suffixes_preserve_arbitrary_guest_bytes_and_remove_one_extension() {
    for extension in [b".DLL", b".EXE", b".DRV", b".MOD"] {
        for variant in 0..8 {
            let mut suffix = *extension;
            for (i, byte) in suffix[1..].iter_mut().enumerate() {
                if variant & (1 << i) != 0 {
                    byte.make_ascii_lowercase();
                }
            }
            for first in 0..=u8::MAX {
                let stem = [first, b'.', b'd', b'l', b'l'];
                let mut name = stem.to_vec();
                name.extend_from_slice(&suffix);
                assert_eq!(strip_module_suffix(&name), stem);
            }
            assert_eq!(strip_module_suffix(&suffix), b"");
        }
    }
    for name in [
        b"".as_slice(),
        b".M",
        b".MO",
        b"X.MOD ",
        b"X.MODULE",
        b"X.MOD.X",
        b"XMOD",
    ] {
        assert_eq!(strip_module_suffix(name), name);
    }
}

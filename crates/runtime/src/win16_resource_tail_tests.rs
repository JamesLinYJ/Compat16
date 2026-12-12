//! Exercise NE fixups, KERNEL API gates and guest resource handles.
use super::*;

fn resource_image(flags: u16, stored: usize) -> Vec<u8> {
    fn kernel(code: &mut Vec<u8>, fixups: &mut Vec<u8>, ordinal: u8) {
        code.push(0x9a); // CALL FAR, imported by ordinal
        let source = u16::try_from(code.len()).unwrap();
        code.extend([0xff, 0xff, 0, 0]);
        fixups.extend([3, 1]);
        fixups.extend(source.to_le_bytes());
        fixups.extend([1, 0, ordinal, 0]);
    }
    // The exit host captures BX on INT 21h/AH=30h.
    let mark_ax = [0x89, 0xc3, 0xb8, 0, 0x30, 0xcd, 0x21];
    let mut fixups = Vec::new();
    let mut code = vec![0x6a, 0, 0x6a, 0, 0x6a, 18, 0x6a, 0, 0x6a, 10];
    kernel(&mut code, &mut fixups, 60); // FindResource(0, 18, RT_RCDATA)
    code.extend([0x89, 0xc6]); // SI = HRSRC
    code.extend(mark_ax);
    for ordinal in [65, 61, 61] {
        // SizeofResource, LoadResource twice
        code.extend([0x6a, 0, 0x56]);
        kernel(&mut code, &mut fixups, ordinal);
        if ordinal == 61 {
            code.extend([0x89, 0xc7]); // DI = HGLOBAL
        }
        code.extend(mark_ax);
    }
    code.push(0x57);
    kernel(&mut code, &mut fixups, 62); // LockResource
    code.extend([0x09, 0xd0]); // AX |= DX, zero only for a null pointer
    code.extend(mark_ax);
    for _ in 0..2 {
        code.push(0x57);
        kernel(&mut code, &mut fixups, 63); // FreeResource
        code.extend(mark_ax);
    }
    code.extend([0xb8, 0, 0x4c, 0xcd, 0x21]);

    let mut image = super::super::super::test_support::tiny_ne_executable();
    image.resize(0x200, 0);
    let size = u16::try_from(code.len()).unwrap();
    for (offset, word) in [
        (0x44, 0x72),
        (0x5e, 1),
        (0x64, 0x50),
        (0x66, 0x68),
        (0x68, 0x69),
        (0x6a, 0x6b),
        (0x80, 1),
        (0x82, size),
        (0x84, 0x100),
        (0x86, size),
        // One aligned TYPEINFO / NAMEINFO row and a zero type terminator.
        (0x90, 8),
        (0x92, 0x800a),
        (0x94, 1),
        (0x9a, 3),
        (0x9c, 1),
        (0x9e, flags),
        (0xa0, 0x8012),
    ] {
        image[offset..offset + 2].copy_from_slice(&word.to_le_bytes());
    }
    image[0xab..0xb2].copy_from_slice(b"\x06KERNEL");
    image.extend(code);
    image.extend(u16::try_from(fixups.len() / 8).unwrap().to_le_bytes());
    image.extend(fixups);
    assert!(image.len() <= 0x300);
    image.resize(0x300 + stored, 0xa5);
    image
}

#[test]
fn resource_metadata_short_tail_preserves_size_and_fails_on_the_first_required_read() {
    for (flags, stored, deferred) in [
        (0x1c30, 82, true),
        (0x0030, 82, false),
        (0x1c30, 256, false),
    ] {
        let mut runtime =
            Runtime::load(&resource_image(flags, stored), &[], br"C:\TAIL.EXE").unwrap();
        let state = runtime.win16.as_mut().unwrap();
        let owner = state.tasks.current().unwrap();
        state
            .kernel_file_system
            .seed_owner(
                owner,
                Win16CanonicalPath {
                    drive: 2,
                    components: Vec::new(),
                },
            )
            .unwrap();
        let mut host = ExitHost {
            exit_owner: Some(owner),
            ..ExitHost::default()
        };
        assert_eq!(runtime.run(&mut host, 500).unwrap(), 0);
        let [info, size, first, second, pointer, free1, free2] =
            <[u16; 7]>::try_from(host.callback_markers).unwrap();
        assert_eq!((info, size), (0x5a, 256));
        assert_eq!(first != 0, stored == 256 || deferred);
        assert_eq!(second, first);
        assert_eq!(pointer != 0, stored == 256);
        assert_eq!((free1, free2), (0, 0));
    }
}

use formats::{Win16MenuItem, parse_win16_menu};

#[test]
fn word_template_identifies_rc_separators_without_retyping_other_items() {
    use Win16MenuItem::{Item, Separator};

    let mut bytes = vec![0, 0, 0, 0]; // Version 0, no header extension.
    let entries: &[(u16, u16, &[u8])] = &[
        (0, 0, b""), // RC's MENUITEM SEPARATOR.
        (0, 7, b""),
        (0, 0, b"Zero command"),
        (0x0004, 0, b""),  // MF_BITMAP
        (0x0100, 0, b""),  // MF_OWNERDRAW
        (0x0001, 0, b""),  // MF_GRAYED
        (0x0800, 13, b""), // Explicit MF_SEPARATOR.
        (0x0080, 0, b""),  // Last item is an RC separator.
    ];
    for &(flags, id, label) in entries {
        bytes.extend_from_slice(&flags.to_le_bytes());
        bytes.extend_from_slice(&id.to_le_bytes());
        bytes.extend_from_slice(label);
        bytes.push(0);
    }
    assert_eq!(
        parse_win16_menu(&bytes).unwrap().items,
        [
            Separator { flags: 0, id: 0 },
            Item {
                flags: 0,
                id: 7,
                text: vec![]
            },
            Item {
                flags: 0,
                id: 0,
                text: b"Zero command".to_vec()
            },
            Item {
                flags: 0x0004,
                id: 0,
                text: vec![]
            },
            Item {
                flags: 0x0100,
                id: 0,
                text: vec![]
            },
            Item {
                flags: 0x0001,
                id: 0,
                text: vec![]
            },
            Separator {
                flags: 0x0800,
                id: 13
            },
            Separator { flags: 0, id: 0 },
        ]
    );
}

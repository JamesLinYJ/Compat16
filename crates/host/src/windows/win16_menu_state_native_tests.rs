use super::super::super::win16_menu_worker;
use super::{HiddenWindows, on_worker};
use runtime::{
    Win16MenuOperation as Op, Win16MenuResult as Result, Win16MenuTemplate, Win16MenuTemplateItem,
};
use std::collections::BTreeMap;
use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, HBITMAP};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, GetMenuItemInfoW, HMENU, MENUITEMINFOW, MF_BYPOSITION, MF_HILITE, MFT_OWNERDRAW,
    MIIM_CHECKMARKS, MIIM_FTYPE, MIIM_ID, SetMenuItemInfoW, WS_OVERLAPPEDWINDOW,
};

fn command(id: u16) -> Win16MenuTemplateItem {
    Win16MenuTemplateItem::Command {
        flags: 0,
        id,
        text: b"Entry".to_vec(),
    }
}

fn checkmarks(menu: HMENU, position: u32) -> (HBITMAP, HBITMAP) {
    let mut info = MENUITEMINFOW {
        cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_CHECKMARKS,
        ..Default::default()
    };
    // SAFETY: The test owns the menu and the destination structure.
    assert_ne!(unsafe { GetMenuItemInfoW(menu, position, 1, &mut info) }, 0);
    (info.hbmpUnchecked, info.hbmpChecked)
}

#[test]
#[ignore = "requires Windows USER; uses a private hidden window, menu and bitmap"]
fn duplicate_command_text_checkmarks_and_hilite_reach_the_stock_slots() {
    on_worker(|state| {
        let mut windows = HiddenWindows::new(state);
        let (window, _) = windows.create_styled(windows_sys::w!("STATIC"), WS_OVERLAPPEDWINDOW);
        let call = |op| win16_menu_worker::execute(state, op, &BTreeMap::new()).unwrap();
        let template = Win16MenuTemplate {
            items: vec![
                command(71),
                Win16MenuTemplateItem::Popup {
                    flags: 0,
                    text: b"Popup".to_vec(),
                    submenu: Win16MenuTemplate {
                        items: vec![
                            command(71),
                            Win16MenuTemplateItem::Command {
                                flags: 0,
                                id: 71,
                                text: b"Winner".to_vec(),
                            },
                        ],
                    },
                },
            ],
        };
        let Result::Created(Some(root)) = call(Op::CreateFromTemplate { template }) else {
            panic!("create test menu")
        };
        let Result::Menu {
            menu: Some(child), ..
        } = call(Op::GetSubMenu {
            menu: root,
            position: 1,
        })
        else {
            panic!("read nested menu")
        };
        let succeeded = |value| {
            matches!(
                value,
                Result::Boolean {
                    succeeded: true,
                    ..
                }
            )
        };
        assert!(succeeded(call(Op::SetMenu {
            window,
            menu: Some(root)
        })));
        let text = |item, flags, capacity| {
            call(Op::GetMenuString {
                menu: root,
                item,
                flags,
                capacity,
            })
        };
        let pos = MF_BYPOSITION as u16;
        assert_eq!(
            text(71, 0, 5),
            Result::MenuString {
                count: 4,
                buffer: b"Winn\0".to_vec()
            }
        );
        assert_eq!(
            text(71, 0, 0),
            Result::MenuString {
                count: 6,
                buffer: vec![]
            }
        );
        assert_eq!(
            text(0, pos, 8),
            Result::MenuString {
                count: 5,
                buffer: b"Entry\0".to_vec()
            }
        );
        assert_eq!(
            text(72, 0, 8),
            Result::MenuString {
                count: 0,
                buffer: vec![0]
            }
        );

        // SAFETY: CreateBitmap creates a monochrome bitmap; the optional bits are null.
        let bitmap = unsafe { CreateBitmap(2, 2, 1, 1, std::ptr::null()) };
        assert!(!bitmap.is_null());
        let token = runtime::Win16HostGdiObject(1);
        let bitmaps = BTreeMap::from([(token, Some(bitmap as usize))]);
        let set = |item, checked| {
            win16_menu_worker::execute(
                state,
                Op::SetMenuItemBitmaps {
                    menu: root,
                    position: item,
                    flags: 0,
                    unchecked: None,
                    checked,
                },
                &bitmaps,
            )
            .unwrap()
        };
        assert!(succeeded(set(71, Some(token))));
        let native = state.borrow().menus[&root];
        let popup = state.borrow().menus[&child];
        let empty = (std::ptr::null_mut(), std::ptr::null_mut());
        assert_eq!(checkmarks(native, 0), empty);
        assert_eq!(checkmarks(popup, 0), empty);
        assert_eq!(checkmarks(popup, 1), (std::ptr::null_mut(), bitmap));
        assert!(!succeeded(set(72, Some(token))));
        assert!(succeeded(set(71, None)));
        assert_eq!(checkmarks(popup, 1), empty);
        assert_ne!(crate::windows::win32_safe::delete_object(bitmap), 0);

        let hilite = |item, flags| {
            call(Op::HiliteItem {
                window,
                menu: root,
                item,
                flags,
            })
        };
        let hilited = |menu, item| {
            let Result::ItemFlags(bits) = call(Op::GetMenuState {
                menu,
                item,
                flags: pos,
            }) else {
                panic!("read item state")
            };
            bits & MF_HILITE as u16 != 0
        };
        assert!(succeeded(hilite(71, MF_HILITE as u16)));
        assert!(hilited(root, 1));
        assert!(!hilited(root, 0));
        assert!(!hilited(child, 1));
        assert!(succeeded(hilite(71, 0)));
        assert!(!hilited(root, 1));
        assert!(succeeded(hilite(72, 0)));
        assert!(succeeded(call(Op::SetMenu { window, menu: None })));
        let owner_draw = MENUITEMINFOW {
            cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE,
            fType: MFT_OWNERDRAW,
            ..Default::default()
        };
        // SAFETY: The test owns the popup and the type buffer.
        assert_ne!(unsafe { SetMenuItemInfoW(popup, 1, 1, &owner_draw) }, 0);
        let empty_label = Result::MenuString {
            count: 0,
            buffer: vec![0],
        };
        assert_eq!(text(71, 0, 8), empty_label);
        assert!(succeeded(call(Op::Destroy { menu: root })));
        assert_eq!(text(71, 0, 8), empty_label);
    });
}

#[test]
#[ignore = "requires Windows USER; only creates the test's own private menus"]
fn menu_state_preserves_previous_bits_and_reverse_duplicate_command_order() {
    on_worker(|state| {
        let call = |op| win16_menu_worker::execute(state, op, &BTreeMap::new()).unwrap();
        let template = Win16MenuTemplate {
            items: vec![
                command(71),
                Win16MenuTemplateItem::Popup {
                    flags: 0,
                    text: b"Popup".to_vec(),
                    submenu: Win16MenuTemplate {
                        items: vec![command(71), command(71)],
                    },
                },
                command(0xffff),
            ],
        };
        let Result::Created(Some(root)) = call(Op::CreateFromTemplate { template }) else {
            panic!("create private test menu")
        };
        let Result::Menu {
            menu: Some(child), ..
        } = call(Op::GetSubMenu {
            menu: root,
            position: 1,
        })
        else {
            panic!("get nested test popup")
        };
        let pos = MF_BYPOSITION as u16;
        let enable = |menu, item, flags| call(Op::EnableItem { menu, item, flags });
        let check = |menu, item, flags| call(Op::CheckItem { menu, item, flags });
        let read = |menu, item| {
            call(Op::GetMenuState {
                menu,
                item,
                flags: pos,
            })
        };
        assert_eq!(read(root, 1), Result::ItemFlags(0x0210));
        let mut previous = 0;
        for setting in [1, 2, 1, 3, 0] {
            assert_eq!(enable(root, 71, setting), Result::ItemFlags(previous));
            assert_eq!(read(root, 0), Result::ItemFlags(0));
            assert_eq!(read(child, 0), Result::ItemFlags(0));
            assert_eq!(read(child, 1), Result::ItemFlags(setting));
            assert_eq!(
                call(Op::GetMenuState {
                    menu: root,
                    item: 71,
                    flags: 0
                }),
                Result::ItemFlags(setting)
            );
            previous = setting;
        }
        assert_eq!(check(root, 71, 8), Result::ItemFlags(0));
        assert_eq!(check(child, 0, pos), Result::ItemFlags(0));
        assert_eq!(check(child, 1, pos), Result::ItemFlags(8));

        // The popup and an external DWORD command share the low word 72;
        // neither is the Win16 command 72. Position can address the popup.
        let native = state.borrow().menus[&root];
        let info = MENUITEMINFOW {
            cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_ID,
            wID: 72,
            ..Default::default()
        };
        // SAFETY: The menu is private to this test and the supplied info and string are live.
        unsafe {
            assert_ne!(SetMenuItemInfoW(native, 1, 1, &info), 0);
            assert_ne!(
                AppendMenuW(native, 0, 0x10048, windows_sys::w!("Native")),
                0
            );
        }
        for missing in [72, 0xffff] {
            assert_eq!(enable(root, missing, 2), Result::ItemFlags(0xffff));
            assert_eq!(check(root, missing, 8), Result::ItemFlags(0xffff));
            assert_eq!(
                call(Op::GetMenuState {
                    menu: root,
                    item: missing,
                    flags: 0
                }),
                Result::ItemFlags(0xffff)
            );
        }
        assert_eq!(enable(root, 1, pos | 3), Result::ItemFlags(0));
        assert_eq!(enable(root, 1, pos), Result::ItemFlags(3));
        assert_eq!(check(root, 2, pos | 8), Result::ItemFlags(0));
        assert_eq!(check(root, 2, pos), Result::ItemFlags(8));
        assert!(matches!(
            call(Op::Destroy { menu: root }),
            Result::Boolean {
                succeeded: true,
                ..
            }
        ));
    });
}

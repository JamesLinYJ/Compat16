//! Exercise public native menu operations on duplicate command IDs in two popups.
use super::{Fixture, Win16WindowOperation, Win16WindowResult};
use runtime::{
    Win16HostMenu, Win16MenuItem, Win16MenuItemContent, Win16MenuItemIdentity,
    Win16MenuOperation as Op, Win16MenuResult as Reply, Win16MenuTemplate, Win16MenuTemplateItem,
};
use win16_abi::exports::menu_abi::{MF_BYPOSITION, MF_GRAYED, MF_POPUP};

fn call(host: &Fixture, op: Op) -> Reply {
    let Win16WindowResult::Menu(reply) = host.complete(Win16WindowOperation::Menu(op)) else {
        panic!("expected a menu reply")
    };
    reply
}

fn item(id: u16) -> Win16MenuItem {
    Win16MenuItem {
        identity: Win16MenuItemIdentity::Command(id),
        content: Win16MenuItemContent::Text(Some(b"entry".to_vec())),
    }
}

fn two_popups(host: &Fixture) -> (Win16HostMenu, Win16HostMenu, Win16HostMenu) {
    let popup = |flags| Win16MenuTemplateItem::Popup {
        text: b"popup".to_vec(),
        flags: MF_POPUP,
        submenu: Win16MenuTemplate {
            items: vec![Win16MenuTemplateItem::Command {
                flags,
                id: 71,
                text: b"same".to_vec(),
            }],
        },
    };
    let Reply::Created(Some(root)) = call(
        host,
        Op::CreateFromTemplate {
            template: Win16MenuTemplate {
                items: vec![popup(0), popup(MF_GRAYED)],
            },
        },
    ) else {
        panic!("create native menu tree")
    };
    let get = |position| match call(
        host,
        Op::GetSubMenu {
            menu: root,
            position,
        },
    ) {
        Reply::Menu {
            menu: Some(child), ..
        } => child,
        _ => panic!("find native popup"),
    };
    (root, get(0), get(1))
}

fn succeeded(host: &Fixture, op: Op, expected: bool) {
    assert!(matches!(call(host,op), Reply::Boolean{succeeded,..} if succeeded==expected));
}

fn ids(host: &Fixture, menu: Win16HostMenu) -> Vec<u16> {
    let Reply::ItemCount(count) = call(host, Op::GetMenuItemCount { menu }) else {
        panic!("get native menu size")
    };
    assert!(count >= 0);
    (0..count)
        .map(
            |position| match call(host, Op::GetMenuItemId { menu, position }) {
                Reply::ItemId(id) => id,
                _ => panic!("get native command ID"),
            },
        )
        .collect()
}

#[test]
#[ignore = "requires native Windows USER; creates hidden windows without interactive input"]
fn native_delete_then_enable_selects_the_last_matching_descendant() {
    let host = Fixture::new();
    let (root, left, right) = two_popups(&host);
    succeeded(
        &host,
        Op::DeleteMenu {
            menu: root,
            item: 71,
            flags: 0,
        },
        true,
    );
    assert_eq!(ids(&host, left), [71]);
    assert!(ids(&host, right).is_empty());
    assert!(matches!(
        call(
            &host,
            Op::EnableItem {
                menu: root,
                item: 71,
                flags: 0
            }
        ),
        Reply::ItemFlags(0)
    ));
    succeeded(&host, Op::Destroy { menu: root }, true);
}

#[test]
#[ignore = "requires native Windows USER; creates hidden windows without interactive input"]
fn native_menu_mutations_choose_physical_parent_and_append_only_for_insert_misses() {
    let host = Fixture::new();
    let (root, left, right) = two_popups(&host);
    let cycle = Win16MenuItem {
        identity: Win16MenuItemIdentity::Submenu(right),
        content: Win16MenuItemContent::Text(Some(b"cycle".to_vec())),
    };
    succeeded(
        &host,
        Op::InsertMenu {
            menu: root,
            position: 71,
            flags: MF_POPUP,
            item: cycle,
        },
        false,
    );
    succeeded(
        &host,
        Op::InsertMenu {
            menu: root,
            position: 71,
            flags: 0,
            item: item(22),
        },
        true,
    );
    assert_eq!(ids(&host, left), [71]);
    assert_eq!(ids(&host, right), [22, 71]);
    succeeded(
        &host,
        Op::ModifyMenu {
            menu: root,
            position: 71,
            flags: 0,
            item: item(88),
        },
        true,
    );
    assert_eq!(ids(&host, left), [71]);
    assert_eq!(ids(&host, right), [22, 88]);
    succeeded(
        &host,
        Op::RemoveMenu {
            menu: root,
            item: 71,
            flags: 0,
        },
        true,
    );
    assert!(ids(&host, left).is_empty());
    succeeded(
        &host,
        Op::ModifyMenu {
            menu: root,
            position: 99,
            flags: 0,
            item: item(1),
        },
        false,
    );
    succeeded(
        &host,
        Op::RemoveMenu {
            menu: root,
            item: 99,
            flags: 0,
        },
        false,
    );
    succeeded(
        &host,
        Op::DeleteMenu {
            menu: root,
            item: u16::MAX,
            flags: 0,
        },
        false,
    );
    for (position, flags, id) in [
        (99, 0, 30),
        (99, MF_BYPOSITION, 31),
        (u32::from(u16::MAX), 0, 32),
        (u32::MAX, MF_BYPOSITION, 33),
    ] {
        succeeded(
            &host,
            Op::InsertMenu {
                menu: root,
                position,
                flags,
                item: item(id),
            },
            true,
        );
    }
    assert_eq!(&ids(&host, root)[2..], &[30, 31, 32, 33]);
    let Reply::Boolean {
        succeeded,
        invalidated,
    } = call(
        &host,
        Op::DeleteMenu {
            menu: root,
            item: 1,
            flags: MF_BYPOSITION,
        },
    )
    else {
        panic!("delete native submenu")
    };
    assert!(succeeded && invalidated.contains(&right) && !invalidated.contains(&left));
    assert!(matches!(
        call(&host, Op::IsMenu { menu: left }),
        Reply::Boolean {
            succeeded: true,
            ..
        }
    ));
    assert!(matches!(
        call(&host, Op::IsMenu { menu: right }),
        Reply::Boolean {
            succeeded: false,
            ..
        }
    ));
    assert!(matches!(
        call(&host, Op::Destroy { menu: root }),
        Reply::Boolean {
            succeeded: true,
            ..
        }
    ));
}

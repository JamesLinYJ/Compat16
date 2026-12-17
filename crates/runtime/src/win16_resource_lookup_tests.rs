//! Win16 resource ordinal masking, NULL handler restore, and discarded-slot reload.

use super::super::test_support::{NoHost, reject_dos_host_calls, tiny_ne_executable};
use super::*;
use crate::Runtime;
use devices::{keyboard::KeyStroke, video::ConsoleSnapshot};
use dos_kernel::{
    DosDirectoryEntry, DosFileAccess, DosFileSharing, DosHost, DosHostError, DosHostFile,
    DosHostSearch, DosSeekOrigin,
};
use formats::{NeResource, NeResourceType};

struct AnsiHost;

reject_dos_host_calls!(AnsiHost);

impl RuntimeHost for AnsiHost {
    fn win16_ansi_compare(
        &mut self,
        left: &[u8],
        right: &[u8],
        ignore_case: bool,
    ) -> Result<i16, RuntimeError> {
        let order = if ignore_case {
            left.to_ascii_lowercase().cmp(&right.to_ascii_lowercase())
        } else {
            left.cmp(right)
        };
        Ok(match order {
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
            std::cmp::Ordering::Greater => 1,
        })
    }
    fn epoch_seconds(&self) -> i64 {
        panic!("unexpected host call")
    }
    fn read_bios_key(&mut self) -> Result<KeyStroke, RuntimeError> {
        panic!("unexpected host call")
    }
    fn render_text(&mut self, _screen: &ConsoleSnapshot) -> Result<(), RuntimeError> {
        panic!("unexpected host call")
    }
}

impl crate::RuntimeDdeHost for AnsiHost {
    fn win16_dde_abort(&mut self) -> crate::Win16DdeAbortReceipt {
        panic!("unexpected host call")
    }
}

impl crate::RuntimeMciHost for AnsiHost {}
impl crate::RuntimeMidiHost for AnsiHost {}
impl crate::RuntimeNetbiosHost for AnsiHost {}

fn runtime_with_resources() -> (Runtime, u16, u16) {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\RES.NE").unwrap();
    let module = runtime.win16.as_ref().unwrap().modules.main;
    let info = {
        let state = runtime.win16.as_mut().unwrap();
        let record = state.modules.records.get_mut(&module).unwrap();
        let mut image = record.image.clone();
        let table_offset = image.len();
        // Type 15 name table entry: numeric type 10, named resource "CUSTOM" -> id 7.
        let mut entry = Vec::new();
        let size = (6 + 1 + b"CUSTOM\0".len()) as u16;
        entry.extend_from_slice(&size.to_le_bytes());
        entry.extend_from_slice(&10_u16.to_le_bytes());
        entry.extend_from_slice(&(7_u16 | 0x8000).to_le_bytes());
        entry.push(0);
        entry.extend_from_slice(b"CUSTOM\0");
        entry.extend_from_slice(&0_u16.to_le_bytes());
        image.extend_from_slice(&entry);
        let data_offset = image.len();
        image.extend_from_slice(b"DATA");
        record.image = image;

        let definition = record.definition.as_mut().unwrap();
        definition.header.resource_table_offset = 0x80;
        definition.resource_types = vec![
            NeResourceType {
                id: NeResourceId::Numeric(15),
                resources: vec![NeResource {
                    id: NeResourceId::Numeric(1),
                    file_offset: table_offset,
                    byte_length: entry.len(),
                    flags: NE_RESOURCE_MOVEABLE | NE_RESOURCE_DISCARDABLE,
                    handle: 0,
                    usage: 0,
                }],
            },
            NeResourceType {
                id: NeResourceId::Numeric(10),
                resources: vec![NeResource {
                    id: NeResourceId::Numeric(7),
                    file_offset: data_offset,
                    byte_length: 4,
                    flags: NE_RESOURCE_MOVEABLE | NE_RESOURCE_DISCARDABLE,
                    handle: 0,
                    usage: 0,
                }],
            },
        ];
        // Type 10's resource 7 sits after alignment shift (2) + type15 header (8)
        // + type15 row (12) + type10 header (8).
        0x80 + 2 + 8 + 12 + 8
    };
    (runtime, module, info)
}

#[test]
fn ordinal_lookup_and_name_table_match_low_15_bits() {
    let (mut runtime, module, expected_info) = runtime_with_resources();
    let state = runtime.win16.as_mut().unwrap();

    // Direct ordinal lookup accepts bit-15 tagged ordinals on type and name.
    assert_eq!(
        state
            .find_resource(
                module,
                &Win16ResourceName::Id(7 | 0x8000),
                &Win16ResourceName::Id(10 | 0x8000),
                &mut NoHost,
            )
            .unwrap(),
        expected_info
    );
    // RT_NAMETABLE lookup with a bit-15 tagged numeric type resolves string names.
    assert_eq!(
        state
            .find_resource(
                module,
                &Win16ResourceName::Name(b"custom".to_vec()),
                &Win16ResourceName::Id(10 | 0x8000),
                &mut AnsiHost,
            )
            .unwrap(),
        expected_info
    );
    // SetResourceHandler also matches low 15 bits of the type ordinal.
    let default = state
        .set_resource_handler(
            module,
            &Win16ResourceName::Id(10 | 0x8000),
            0x1234_5678,
            &mut NoHost,
        )
        .unwrap();
    assert_ne!(default, 0);
    assert_eq!(
        state.resource_handlers.get(&(module, 1)).copied(),
        Some(0x1234_5678)
    );
}

#[test]
fn set_resource_handler_null_restores_default_loader() {
    let (mut runtime, module, _) = runtime_with_resources();
    let state = runtime.win16.as_mut().unwrap();

    let default = state
        .set_resource_handler(module, &Win16ResourceName::Id(10), 0x2222_0010, &mut NoHost)
        .unwrap();
    assert_ne!(default, 0);
    assert_eq!(
        state.resource_handlers.get(&(module, 1)).copied(),
        Some(0x2222_0010)
    );

    let previous = state
        .set_resource_handler(module, &Win16ResourceName::Id(10), 0, &mut NoHost)
        .unwrap();
    assert_eq!(previous, 0x2222_0010);
    assert!(!state.resource_handlers.contains_key(&(module, 1)));

    let restored = state
        .set_resource_handler(module, &Win16ResourceName::Id(10), 0, &mut NoHost)
        .unwrap();
    assert_eq!(restored, default);
}

#[test]
fn commit_loaded_resource_replaces_discarded_slot_but_rejects_second_live_handle() {
    let (mut runtime, module, info) = runtime_with_resources();
    let key = ResourceKey { module, info };
    let state = runtime.win16.as_mut().unwrap();

    let first = state
        .alloc_resource(module, info, 16, &mut runtime.memory, &mut NoHost)
        .unwrap();
    let second = state
        .alloc_resource(module, info, 16, &mut runtime.memory, &mut NoHost)
        .unwrap();
    assert_ne!(first, 0);
    assert_ne!(second, 0);

    // Committing `first` populates the slot; a second live HGLOBAL is rejected.
    assert_eq!(state.commit_loaded_resource(key, first).unwrap(), first);
    assert_eq!(state.commit_loaded_resource(key, second).unwrap(), 0);
    assert_eq!(state.resources.loaded[&key].data, first);

    // Once `first` is discarded, LoadResource may replace the slot with `second`
    // while retaining `first` in allocations for module teardown.
    state.discarded_handles.insert(first);
    assert_eq!(state.commit_loaded_resource(key, second).unwrap(), second);
    assert_eq!(state.resources.loaded[&key].data, second);
    assert_eq!(state.resources.loaded[&key].references, 1);
    assert!(state.resources.allocations.contains_key(&first));
    assert!(state.resources.allocations.contains_key(&second));
}

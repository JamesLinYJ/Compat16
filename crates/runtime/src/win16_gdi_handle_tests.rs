//! Exhaust the real WORD namespace, including a wrap through the last free slot.

use super::super::test_support::{NoHost, reject_dos_host_calls, tiny_ne_executable};
use super::*;
use crate::Runtime;
use devices::{keyboard::KeyStroke, video::ConsoleSnapshot};
use dos_kernel::{
    DosDirectoryEntry, DosFileAccess, DosFileSharing, DosHost, DosHostError, DosHostFile,
    DosHostSearch, DosSeekOrigin,
};

const DC: Win16HostDc = Win16HostDc(0x10001);
const BITMAP: Win16HostGdiObject = Win16HostGdiObject(0x20001);
const DEFAULT: Win16HostGdiObject = Win16HostGdiObject(0x30001);

fn exhaust(handles: &mut GuestGdiHandles) {
    while handles.reserve_object().is_some() {}
    assert_eq!(handles.objects.len(), 65504);
}

#[test]
fn late_gdi_retirement_preserves_reused_words_and_removes_only_old_aliases() {
    let mut handles = GuestGdiHandles::new();
    let recycled = handles.allocate_object(BITMAP).unwrap();
    let alias = handles.allocate_object(BITMAP).unwrap();
    let dc = handles.allocate_dc(DC).unwrap();
    exhaust(&mut handles);

    assert!(handles.forget_object(recycled, BITMAP));
    assert_eq!(handles.reserve_object(), Some(recycled));
    assert_eq!(handles.object(recycled), None);
    assert!(!handles.forget_object(recycled, BITMAP));
    assert!(handles.bind_object(recycled, DEFAULT));
    assert!(!handles.cancel_object(recycled));
    assert!(!handles.forget_object(recycled, BITMAP));

    handles.retire_object_aliases(BITMAP);
    assert_eq!(handles.object(recycled), Some(DEFAULT));
    assert_eq!(handles.dc(dc), Some(DC));
    assert!(!handles.contains_handle(alias));
    assert_eq!(handles.allocate_object(DEFAULT), Some(alias));
    handles.retire_object_aliases(BITMAP);
    assert_eq!(handles.object(alias), Some(DEFAULT));
}

#[test]
fn gdi_handle_full_table_never_acquires_a_native_dc() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\HANDLES.NE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let dc = state.guest_gdi.allocate_dc(DC).unwrap();
    exhaust(&mut state.guest_gdi);
    // NoHost returns CompatibilityGap for any native acquisition.
    let mut host = NoHost;
    for whole in [false, true] {
        assert_eq!(state.get_dc(0, whole, &mut host).unwrap(), 0);
    }
    for source in [0, dc] {
        assert_eq!(state.create_compatible_dc(source, &mut host).unwrap(), 0);
    }
    let driver = Some(b"DISPLAY".to_vec());
    assert_eq!(
        state
            .create_ic(driver.clone(), None, None, 0, &runtime.memory, &mut host)
            .unwrap(),
        0
    );
    assert_eq!(
        state
            .create_dc(driver, None, None, 0, &runtime.memory, &mut host)
            .unwrap(),
        0
    );
    assert_eq!(state.guest_gdi.dc(dc), Some(DC));
}

#[test]
fn gdi_handle_null_and_error_leave_the_last_dc_slot_reusable() {
    let mut handles = GuestGdiHandles::new();
    exhaust(&mut handles);
    assert!(handles.cancel_object(u16::MAX));
    assert_eq!(handles.acquire_dc(|| Ok(None)).unwrap(), 0);
    let error = handles
        .acquire_dc(|| Err(RuntimeError::new(Kind::HostFailure, "factory failed")))
        .unwrap_err();
    assert_eq!(error.kind(), Kind::HostFailure);
    assert_eq!(handles.acquire_dc(|| Ok(Some(DC))).unwrap(), u16::MAX);
    assert_eq!(handles.dc(u16::MAX), Some(DC));
    assert!(handles.reserve_dc().is_none());
}

struct SelectionHost {
    selected: Win16HostGdiObject,
    calls: Vec<Win16HostGdiObject>,
    special: Option<Win16SelectObjectResult>,
}
reject_dos_host_calls!(SelectionHost);
impl RuntimeHost for SelectionHost {
    fn win16_select_object(
        &mut self,
        dc: Win16HostDc,
        object: Win16HostGdiObject,
    ) -> Result<Option<Win16SelectObjectResult>, RuntimeError> {
        assert_eq!(dc, DC);
        self.calls.push(object);
        if let Some(result) = self.special.take() {
            return Ok(Some(result));
        }
        let displaced = std::mem::replace(&mut self.selected, object);
        Ok(Some(Win16SelectObjectResult::Object(displaced)))
    }
    fn epoch_seconds(&self) -> i64 {
        panic!("unexpected clock read")
    }
    fn read_bios_key(&mut self) -> Result<KeyStroke, RuntimeError> {
        panic!("unexpected keyboard read")
    }
    fn render_text(&mut self, _: &ConsoleSnapshot) -> Result<(), RuntimeError> {
        panic!("unexpected display")
    }
}
impl crate::RuntimeDdeHost for SelectionHost {
    fn win16_dde_abort(&mut self) -> crate::Win16DdeAbortReceipt {
        panic!("unexpected DDE")
    }
}
impl crate::RuntimeMciHost for SelectionHost {}
impl crate::RuntimeMidiHost for SelectionHost {}
impl crate::RuntimeNetbiosHost for SelectionHost {}

#[test]
fn gdi_handle_select_restores_unknown_bitmap_but_allows_results_without_new_handles() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\SELECT.NE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let dc = state.guest_gdi.allocate_dc(DC).unwrap();
    let bitmap = state.guest_gdi.allocate_object(BITMAP).unwrap();
    exhaust(&mut state.guest_gdi);
    let mut host = SelectionHost {
        selected: DEFAULT,
        calls: vec![],
        special: None,
    };
    assert_eq!(state.select_object(dc, bitmap, &mut host).unwrap(), 0);
    assert_eq!(host.calls, [BITMAP, DEFAULT]);
    assert_eq!(host.selected, DEFAULT);
    assert_eq!(state.guest_gdi.existing_object(DEFAULT), None);

    assert!(state.guest_gdi.cancel_object(u16::MAX));
    let old = state.select_object(dc, bitmap, &mut host).unwrap();
    assert_eq!(old, u16::MAX);
    assert_eq!(state.guest_gdi.object(old), Some(DEFAULT));
    assert_eq!(state.select_object(dc, old, &mut host).unwrap(), bitmap);
    assert_eq!(host.selected, DEFAULT);
    host.special = Some(Win16SelectObjectResult::Recorded);
    assert_eq!(state.select_object(dc, bitmap, &mut host).unwrap(), 1);
    host.special = Some(Win16SelectObjectResult::RegionComplexity(3));
    assert_eq!(state.select_object(dc, bitmap, &mut host).unwrap(), 3);
    assert_eq!(
        host.calls,
        [BITMAP, DEFAULT, BITMAP, DEFAULT, BITMAP, BITMAP]
    );
}

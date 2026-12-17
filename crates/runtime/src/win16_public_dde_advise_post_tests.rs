use super::*;
use crate::win16_runtime::test_support::NoHost;
use crate::{
    WM_DDE_ADVISE, Win16ClassicDdeTransferId as Transfer, Win16MessageCall, Win16MessageCallResult,
};
use win16_abi::global::{GMEM_DDESHARE, GMEM_DISCARDABLE, GMEM_MOVEABLE, GMEM_ZEROINIT};

const CLIENT: Win16HostWindow = Win16HostWindow(0x1234_0100);
const SERVER: Win16HostWindow = Win16HostWindow(0x5678_0200);
const ITEM: u16 = 0xc321;

#[derive(Default)]
struct SenderHost {
    calls: Vec<(Win16HostWindow, Win16HostWindow, u16, Vec<u8>)>,
    unadvise_calls: Vec<(Win16HostWindow, Win16HostWindow, u16, u16)>,
    request_calls: Vec<(Win16HostWindow, Win16HostWindow, u16, u16)>,
    data_calls: Vec<(Win16HostWindow, Win16HostWindow, u16, Option<Vec<u8>>)>,
    poke_calls: Vec<(Win16HostWindow, Win16HostWindow, u16, Vec<u8>)>,
    warm_ack: bool,
    reply: Option<Transfer>,
    proof: Option<Arc<Win16WindowSourceRetiredProof>>,
}
crate::win16_runtime::test_support::reject_dos_host_calls!(SenderHost);

impl RuntimeHost for SenderHost {
    fn win16_window_begin(
        &mut self,
        operation: Win16WindowOperation,
    ) -> Result<Win16WindowStep, RuntimeError> {
        let kind = operation.native_operation_kind();
        let result = match operation {
            Win16WindowOperation::MessageCall(Win16MessageCall::PostDdeUnadvise {
                window,
                sender,
                item,
                format,
            }) => {
                self.unadvise_calls.push((window, sender, item, format));
                Win16MessageCallResult::DdeUnadvisePosted(self.reply)
            }
            Win16WindowOperation::MessageCall(Win16MessageCall::PostDdeRequest {
                window,
                sender,
                item,
                format,
            }) => {
                self.request_calls.push((window, sender, item, format));
                Win16MessageCallResult::DdeRequestPosted(self.reply)
            }
            Win16WindowOperation::MessageCall(Win16MessageCall::PostDdeAdvise {
                window,
                sender,
                item,
                options,
            }) => {
                self.calls.push((window, sender, item, options));
                Win16MessageCallResult::DdeAdvisePosted(self.reply)
            }
            Win16WindowOperation::MessageCall(Win16MessageCall::PostDdePoke {
                window,
                sender,
                item,
                bytes,
            }) => {
                self.poke_calls.push((window, sender, item, bytes));
                Win16MessageCallResult::DdePokePosted(self.reply)
            }
            Win16WindowOperation::MessageCall(Win16MessageCall::PostDdeData {
                window,
                sender,
                item,
                bytes,
            }) => {
                self.data_calls.push((window, sender, item, bytes));
                if self.warm_ack {
                    Win16MessageCallResult::DdeWarmDataAckRequested(self.reply.unwrap())
                } else {
                    Win16MessageCallResult::DdeDataPosted(self.reply)
                }
            }
            _ => panic!("unexpected USER operation"),
        };
        let operation_id = Win16HostWindowOperationId(
            (self.calls.len()
                + self.poke_calls.len()
                + self.data_calls.len()
                + self.request_calls.len()
                + self.unadvise_calls.len()) as u64,
        );
        let proof = Arc::new(Win16WindowSourceRetiredProof {
            operation: Win16NativeWindowOperationProof { operation_id, kind },
            worker_generation: 1,
            state: Win16NativeWindowOperationState::Returned,
        });
        self.proof = Some(proof.clone());
        Ok(Win16WindowStep::Started {
            operation_id,
            worker_generation: 1,
            kind,
            step: Box::new(Win16WindowStep::SourceRetired {
                proof,
                result: Box::new(Win16WindowStep::Complete(Win16WindowResult::MessageCall(
                    result,
                ))),
            }),
        })
    }
    fn win16_window_source_retirement(
        &mut self,
        operation: Win16NativeWindowOperationProof,
        worker_generation: u64,
    ) -> Result<Option<Arc<Win16WindowSourceRetiredProof>>, RuntimeError> {
        let proof = self.proof.as_ref().unwrap();
        assert_eq!(
            (operation, worker_generation),
            (proof.operation, proof.worker_generation)
        );
        Ok(Some(proof.clone()))
    }
    fn win16_window_source_retirement_consumed(
        &mut self,
        proof: &Win16WindowSourceRetiredProof,
    ) -> Result<(), RuntimeError> {
        assert_eq!(self.proof.take().as_deref(), Some(proof));
        Ok(())
    }
    fn epoch_seconds(&self) -> i64 {
        0
    }
    fn read_bios_key(&mut self) -> Result<KeyStroke, RuntimeError> {
        panic!("unexpected host call")
    }
    fn render_text(&mut self, _: &ConsoleSnapshot) -> Result<(), RuntimeError> {
        panic!("unexpected host call")
    }
}
impl crate::RuntimeDdeHost for SenderHost {
    fn win16_dde_abort(&mut self) -> crate::Win16DdeAbortReceipt {
        panic!("unexpected host call")
    }
}
impl crate::RuntimeMciHost for SenderHost {}
impl crate::RuntimeMidiHost for SenderHost {}
impl crate::RuntimeNetbiosHost for SenderHost {}

fn setup() -> (Runtime, u16, u16) {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], b"ADVISE.NE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let client = state.map_window_handle(CLIENT, true).unwrap();
    let server = state.map_window_handle(SERVER, false).unwrap();
    (runtime, client, server)
}

fn alloc(runtime: &mut Runtime, flags: u16, bytes: &[u8]) -> u16 {
    let state = runtime.win16.as_mut().unwrap();
    let handle = state
        .global_alloc_with_caller(
            flags | GMEM_ZEROINIT,
            bytes.len() as u32,
            runtime.cpu.regs.cs,
            &mut runtime.memory,
            &mut NoHost,
        )
        .unwrap();
    assert_ne!(handle, 0);
    let far = state.global_lock(handle, &runtime.memory).unwrap();
    let ptr = state.selectors.pointer_from_far(far).unwrap();
    state
        .write_text_bytes(&mut runtime.memory, ptr, bytes)
        .unwrap();
    state.global_unlock(handle).unwrap();
    handle
}

fn post(
    runtime: &mut Runtime,
    host: &mut SenderHost,
    server: u16,
    client: u16,
    item: u16,
    options: u16,
) -> u16 {
    let mut args = Vec::from(options.to_le_bytes());
    for word in [item, client, WM_DDE_ADVISE, server] {
        args.extend_from_slice(&word.to_le_bytes());
    }
    call_with_args(runtime, host, b"PostMessage", &args)
}

#[test]
fn public_dde_advise_post_failed_retry_nack_and_positive_ack_follow_original_generation() {
    let (mut runtime, client, server) = setup();
    let bytes = [0xff, 0xbf, 0x01, 0xc0, 0x55, 0xec];
    let options = alloc(&mut runtime, GMEM_DDESHARE | GMEM_MOVEABLE, &bytes);
    let mut host = SenderHost::default();
    assert_eq!(
        post(&mut runtime, &mut host, server, client, ITEM, options),
        0
    );
    assert_eq!(host.calls, [(SERVER, CLIENT, ITEM, bytes.to_vec())]);
    let state = runtime.win16.as_mut().unwrap();
    assert_eq!(
        state
            .copy_global_bytes(options, &runtime.memory)
            .unwrap()
            .unwrap(),
        bytes
    );
    host.reply = Some(Transfer(9));
    assert_eq!(
        post(&mut runtime, &mut host, server, client, ITEM, options),
        1
    );
    assert_eq!(
        post(&mut runtime, &mut host, server, client, ITEM + 1, options),
        0
    );
    assert_eq!(host.calls.len(), 2);
    let state = runtime.win16.as_mut().unwrap();
    assert!(
        !state
            .acknowledge_posted_dde_advise(SERVER, CLIENT, ITEM, Transfer(9), true)
            .unwrap()
    );
    assert!(
        !state
            .acknowledge_posted_dde_advise(CLIENT, SERVER, ITEM + 1, Transfer(9), true)
            .unwrap()
    );
    assert!(
        !state
            .acknowledge_posted_dde_advise(CLIENT, SERVER, ITEM, Transfer(10), true)
            .unwrap()
    );
    assert!(
        state
            .acknowledge_posted_dde_advise(CLIENT, SERVER, ITEM, Transfer(9), false)
            .unwrap()
    );
    assert!(
        !state
            .acknowledge_posted_dde_advise(CLIENT, SERVER, ITEM, Transfer(9), true)
            .unwrap()
    );
    assert_eq!(
        state
            .copy_global_bytes(options, &runtime.memory)
            .unwrap()
            .unwrap(),
        bytes
    );

    host.reply = Some(Transfer(10));
    assert_eq!(
        post(&mut runtime, &mut host, server, client, ITEM, options),
        1
    );
    let state = runtime.win16.as_mut().unwrap();
    assert!(
        state
            .acknowledge_posted_dde_advise(CLIENT, SERVER, ITEM, Transfer(10), true)
            .unwrap()
    );
    assert!(!state.global_handles.contains_key(&options));
}

#[test]
fn public_dde_advise_post_rejects_unknown_handles_unshared_or_short_blocks_before_host() {
    let (mut runtime, client, server) = setup();
    let shared = alloc(
        &mut runtime,
        GMEM_DDESHARE | GMEM_MOVEABLE,
        &[0, 0x80, 1, 0],
    );
    let private = alloc(&mut runtime, GMEM_MOVEABLE, &[0, 0x80, 1, 0]);
    let short = alloc(&mut runtime, GMEM_DDESHARE | GMEM_MOVEABLE, &[0, 0x80, 1]);
    let mut host = SenderHost::default();
    for (target, source, item, handle) in [
        (server, client, ITEM, 0),
        (server, client, ITEM, 0x7777),
        (server, client, ITEM, private),
        (server, client, ITEM, short),
        (server, client, 0, shared),
        (0, client, ITEM, shared),
        (0xffff, client, ITEM, shared),
        (server, server, ITEM, shared),
        (server, 0, ITEM, shared),
    ] {
        assert_eq!(
            post(&mut runtime, &mut host, target, source, item, handle),
            0
        );
    }
    assert!(host.calls.is_empty());
    let state = runtime.win16.as_mut().unwrap();
    for handle in [shared, private, short] {
        assert_eq!(state.global_free(handle).unwrap(), 0);
    }
}

#[test]
fn public_dde_advise_post_locked_positive_release_waits_and_aba_preserves_replacement() {
    let (mut runtime, client, server) = setup();
    let mut host = SenderHost {
        reply: Some(Transfer(1)),
        ..Default::default()
    };
    let bytes = [0x40, 0x40, 1, 0, 0xab];
    // Win3.1 protected-mode GlobalLock pins only discardable movable blocks.
    let h = alloc(
        &mut runtime,
        GMEM_DDESHARE | GMEM_MOVEABLE | GMEM_DISCARDABLE,
        &bytes,
    );
    let state = runtime.win16.as_mut().unwrap();
    let _far = state.global_lock(h, &runtime.memory).unwrap();
    assert_eq!(post(&mut runtime, &mut host, server, client, ITEM, h), 1);
    let state = runtime.win16.as_mut().unwrap();
    assert!(
        state
            .acknowledge_posted_dde_advise(CLIENT, SERVER, ITEM, Transfer(1), true)
            .unwrap()
    );
    assert_eq!(
        state
            .heap
            .info(state.global_handles[&h])
            .unwrap()
            .lock_count,
        1
    );
    assert_eq!(state.global_unlock(h).unwrap(), 0);
    assert!(!state.global_handles.contains_key(&h));

    let h = alloc(&mut runtime, GMEM_DDESHARE | GMEM_MOVEABLE, &bytes);
    host.reply = Some(Transfer(2));
    assert_eq!(post(&mut runtime, &mut host, server, client, ITEM, h), 1);
    let old = runtime.win16.as_ref().unwrap().global_handles[&h];
    assert_eq!(runtime.win16.as_mut().unwrap().global_free(h).unwrap(), 0);
    let new = alloc(&mut runtime, GMEM_DDESHARE | GMEM_MOVEABLE, &[9; 12]);
    assert_eq!(h, new);
    let state = runtime.win16.as_mut().unwrap();
    assert_ne!(state.global_handles[&new], old);
    assert!(
        state
            .acknowledge_posted_dde_advise(CLIENT, SERVER, ITEM, Transfer(2), true)
            .unwrap()
    );
    assert_eq!(
        state
            .copy_global_bytes(new, &runtime.memory)
            .unwrap()
            .unwrap(),
        [9; 12]
    );
}

#[test]
fn public_dde_advise_post_keeps_huge_tail_and_integer_item_atom() {
    let (mut runtime, client, server) = setup();
    let mut host = SenderHost {
        reply: Some(Transfer(1)),
        ..Default::default()
    };
    let mut contents: Vec<u8> = (0..0x1000b_u32).map(|i| ((i >> 8) ^ i) as u8).collect();
    contents[..4].copy_from_slice(&[0xad, 0xc1, 0x82, 0xc0]);
    let handle = alloc(&mut runtime, GMEM_MOVEABLE | GMEM_DDESHARE, &contents);
    assert_eq!(post(&mut runtime, &mut host, server, client, 42, handle), 1);
    assert_eq!(host.calls, [(SERVER, CLIENT, 42, contents)]);
    let state = runtime.win16.as_mut().unwrap();
    assert!(
        state
            .acknowledge_posted_dde_advise(CLIENT, SERVER, 42, Transfer(1), false)
            .unwrap()
    );
    assert_eq!(state.global_free(handle).unwrap(), 0);

    // The 3.1 SDK specifies GMEM_DDESHARE; its allocation need not be moveable.
    let fixed = alloc(&mut runtime, GMEM_DDESHARE, &[0, 0, 1, 0]);
    host.reply = Some(Transfer(2));
    assert_eq!(
        post(&mut runtime, &mut host, server, client, 0xbfff, fixed),
        1
    );
    let state = runtime.win16.as_mut().unwrap();
    assert!(
        state
            .acknowledge_posted_dde_advise(CLIENT, SERVER, 0xbfff, Transfer(2), true)
            .unwrap()
    );
    assert!(!state.global_handles.contains_key(&fixed));
}

#[test]
fn public_dde_advise_post_last_fix_or_page_unlock_retires_accepted_original() {
    let (mut runtime, client, server) = setup();
    let mut host = SenderHost::default();
    for (id, page) in [(Transfer(21), false), (Transfer(22), true)] {
        let flags = if page {
            GMEM_DDESHARE
        } else {
            GMEM_DDESHARE | GMEM_MOVEABLE
        };
        let handle = alloc(&mut runtime, flags, &[0, 0x40, 1, 0]);
        let state = runtime.win16.as_mut().unwrap();
        let selector = if page {
            let selector = (state.global_lock(handle, &runtime.memory).unwrap() >> 16) as u16;
            assert_eq!(state.kernel_global_page_lock(selector).unwrap(), 1);
            selector
        } else {
            state.kernel_global_fix(handle, &runtime.memory).unwrap();
            0
        };
        host.reply = Some(id);
        assert_eq!(
            post(&mut runtime, &mut host, server, client, ITEM, handle),
            1
        );
        let state = runtime.win16.as_mut().unwrap();
        assert!(
            state
                .acknowledge_posted_dde_advise(CLIENT, SERVER, ITEM, id, true)
                .unwrap()
        );
        assert!(state.global_handles.contains_key(&handle));
        if page {
            assert_eq!(state.kernel_global_page_unlock(selector).unwrap(), 0);
        } else {
            assert_eq!(state.kernel_global_unfix(handle).unwrap(), 0);
        }
        assert!(!state.global_handles.contains_key(&handle));
    }
}

#[test]
fn public_dde_advise_post_retired_client_drops_only_its_receipt_and_keeps_original() {
    let (mut runtime, client, server) = setup();
    let bytes = [0, 0x80, 1, 0];
    let options = alloc(&mut runtime, GMEM_MOVEABLE | GMEM_DDESHARE, &bytes);
    let mut host = SenderHost {
        reply: Some(Transfer(19)),
        ..Default::default()
    };
    assert_eq!(
        post(&mut runtime, &mut host, server, client, ITEM, options),
        1
    );

    let state = runtime.win16.as_mut().unwrap();
    state.retire_window_handle(server).unwrap();
    assert!(state.posted_dde_advise_matches(CLIENT, SERVER, ITEM, Transfer(19)));
    state.retire_window_handle(client).unwrap();
    assert!(
        !state
            .acknowledge_posted_dde_advise(CLIENT, SERVER, ITEM, Transfer(19), true)
            .unwrap()
    );
    assert_eq!(
        state
            .copy_global_bytes(options, &runtime.memory)
            .unwrap()
            .unwrap(),
        bytes
    );

    let new_client = state
        .map_window_handle(Win16HostWindow(0x3456_1234), true)
        .unwrap();
    let new_server = state
        .map_window_handle(Win16HostWindow(0x5678_2345), false)
        .unwrap();
    host.reply = Some(Transfer(20));
    assert_eq!(
        post(
            &mut runtime,
            &mut host,
            new_server,
            new_client,
            ITEM,
            options
        ),
        1
    );
}

#[path = "win16_public_dde_data_post_tests.rs"]
mod data;

#[path = "win16_public_dde_request_post_tests.rs"]
mod request;

#[path = "win16_public_dde_unadvise_post_tests.rs"]
mod unadvise;

#[path = "win16_public_dde_poke_post_tests.rs"]
mod poke_post;

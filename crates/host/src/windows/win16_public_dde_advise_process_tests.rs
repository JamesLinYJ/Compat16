//! Directed cross-process exchanges with independently owned Windows USER endpoints.
use super::super::super::super::{
    win16_public_dde_advise as advise, win16_public_dde_advise_ack as ack,
    win16_public_dde_data as data, win16_public_dde_request as request,
};
use super::*;
use crate::windows::win16_classic_dde_wire as wire;
use runtime::{
    WM_DDE_ACK, WM_DDE_ADVISE, WM_DDE_DATA, WM_DDE_POKE, WM_DDE_REQUEST, WM_DDE_UNADVISE,
    Win16DdeItemAckKind,
};
use std::{
    fs,
    path::Path,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL};
use windows_sys::Win32::UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW};

const CONTROL_DIR: &str = "COMPAT16_DDE_TEST_CONTROL_DIR";
const ADVISE_NAME: &str = "public_advise_roundtrips_across_windows_processes";
const DATA_NAME: &str = "public_data_roundtrips_across_windows_processes";
const POKE_NAME: &str = "public_poke_roundtrips_across_windows_processes";
const REQUEST_NAME: &str = "public_request_roundtrips_across_windows_processes";
const UNADVISE_NAME: &str = "public_unadvise_roundtrips_across_windows_processes";
const ITEM: u16 = 37;
const STATUSES: [u16; 2] = [0x8105, 0x4031];
// The low application code distinguishes two POKEs with each ACK polarity.
const POKE_STATUSES: [u16; 4] = [0x8105, 0x4031, 0x8007, 0x4017];
fn statuses<const MESSAGE: u16>() -> &'static [u16] {
    if MESSAGE == WM_DDE_POKE {
        &POKE_STATUSES
    } else {
        &STATUSES
    }
}
const OPTIONS: [u8; 6] = [0, 0x80, 0x37, 0xc0, 0xab, 0xcd];

fn wait_for<T>(deadline: Instant, what: &str, mut poll: impl FnMut() -> Option<T>) -> T {
    loop {
        if let Some(value) = poll() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn remove(hwnd: HWND, message: u16, deadline: Instant) -> MSG {
    wait_for(deadline, "directed DDE message", || {
        let mut native = MSG::default();
        let id = u32::from(message);
        // SAFETY: The HWND belongs to this hidden receiver and MSG is writable.
        (unsafe { PeekMessageW(&mut native, hwnd, id, id, PM_REMOVE) } != 0).then_some(native)
    })
}

fn publish(directory: &Path, name: &str, content: &str) {
    let temporary = directory.join(format!("{name}.tmp"));
    fs::write(&temporary, content).unwrap();
    fs::rename(temporary, directory.join(name)).unwrap();
}

// The Windows test runner can execute several copies in parallel. The rendezvous
// directory is unique to this parent, and the child is reaped even on assertion failure.
struct TestChild(Child);
impl Drop for TestChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn payload<const MESSAGE: u16>(status: u16) -> Vec<u8> {
    if MESSAGE == WM_DDE_ADVISE {
        return OPTIONS.to_vec();
    }
    if MESSAGE == WM_DDE_POKE {
        // Exercise both text encodings, a SYLK allocation without a NUL and a TIFF stream.
        let (format, release, value): (u8, u8, &[u8]) = match status {
            0x8105 => (1, 0x20, b"unsolicited text\r\n\0tail"),
            0x4031 => (7, 0, b"\x82\r\n\0tail"),
            0x8007 => (4, 0, b"ID;PCompat16\r\nE\r\n"),
            0x4017 => (6, 0x20, b"II\x2a\0\x08\0\0\0\0\0\0\0\0\0"),
            _ => unreachable!("unknown test status"),
        };
        let mut bytes = vec![0, release, format, 0];
        bytes.extend_from_slice(value);
        return bytes;
    }
    let flags = if status & 0x8000 != 0 { 0xb000 } else { 0x8000 };
    let mut bytes = win16_abi::dde_abi::DdeData16 { flags, format: 1 }
        .encode()
        .to_vec();
    bytes.extend_from_slice(b"clock\r\n\0tail");
    bytes
}

fn run_native_server<const MESSAGE: u16>(state: &Rc<RefCell<WorkerState>>) {
    let deadline = Instant::now() + Duration::from_secs(14);
    let directory = std::path::PathBuf::from(std::env::var_os(CONTROL_DIR).unwrap());
    let class = RegisteredClass::new(Some(capture_window));
    let mut windows = HiddenWindows::new(state);
    let (_, receiver) = windows.create(class.0.as_ptr());
    publish(&directory, "server", &(receiver as usize).to_string());
    let (parent_pid, expected_client) = wait_for(deadline, "client identity", || {
        let identity = fs::read_to_string(directory.join("client")).ok()?;
        let (pid, window) = identity.split_once(' ')?;
        Some((
            pid.parse::<u32>().ok()?,
            window.parse::<usize>().ok()? as HWND,
        ))
    });
    if MESSAGE == WM_DDE_UNADVISE {
        // Establish an actual warm link first; the peer's later outcomes are
        // computed from this state, including the second cancellation of an absent link.
        let setup = remove(receiver, WM_DDE_ADVISE, deadline);
        assert_eq!(setup.wParam, expected_client as usize);
        assert_eq!(
            super::super::super::super::win16_window_identity::native_owner_identity(
                expected_client
            )
            .unwrap()
            .0,
            parent_pid
        );
        let (block, item) = wire::unpack_and_free(WM_DDE_ADVISE, setup.lParam).unwrap();
        assert_eq!(item, usize::from(ITEM));
        assert!(
            wire::snapshot_global_block(block as HGLOBAL)
                .unwrap()
                .starts_with(&[0, 0xc0, 1, 0])
        );
        send_native_item_ack(&setup, 0x8000, item);
        // SAFETY: The positive native ACK transfers these ADVISE options to the accepting server.
        assert!(unsafe { GlobalFree(block as HGLOBAL) }.is_null());
    }
    let mut subscribed = MESSAGE == WM_DDE_UNADVISE;
    for &status in statuses::<MESSAGE>() {
        let native = remove(receiver, MESSAGE, deadline);
        assert_eq!(native.hwnd, receiver);
        let from = native.wParam as HWND;
        assert_eq!(from, expected_client);
        assert_eq!(
            super::super::super::super::win16_window_identity::native_owner_identity(from)
                .unwrap()
                .0,
            parent_pid
        );
        if MESSAGE == WM_DDE_UNADVISE {
            let (format, item) = wire::unpack_without_free(WM_DDE_UNADVISE, native.lParam).unwrap();
            assert_eq!((format, item), (0, 0));
            let status = if std::mem::take(&mut subscribed) {
                0x8000
            } else {
                0
            };
            send_native_item_ack(&native, status, item);
            continue;
        }
        if MESSAGE == WM_DDE_REQUEST {
            reply_to_request(&native, status);
            continue;
        }
        let (allocation, item) = wire::unpack_and_free(MESSAGE, native.lParam).unwrap();
        assert_eq!(item, usize::from(ITEM));
        let bytes = wire::snapshot_global_block(allocation as HGLOBAL).unwrap();
        let expected = payload::<MESSAGE>(status);
        assert!(bytes.starts_with(&expected));
        let mut packed = wire::PackedDdeLParam::new(WM_DDE_ACK, usize::from(status), item).unwrap();
        // SAFETY: Reply only to the client identified by the native request.
        assert_ne!(
            unsafe {
                PostMessageW(
                    from,
                    u32::from(WM_DDE_ACK),
                    receiver as usize,
                    packed.value(),
                )
            },
            0
        );
        packed.transfer_to_receiver();
        let release_on_accept = MESSAGE != WM_DDE_POKE
            || win16_abi::dde_abi::DdePoke16::decode_inline(&bytes)
                .unwrap()
                .release();
        if status & 0x8000 != 0 && release_on_accept {
            // SAFETY: After a positive ACK the server releases the options in its own process.
            assert!(unsafe { GlobalFree(allocation as HGLOBAL) }.is_null());
        }
    }
    // Closing this native HWND before the client reads the ACK would test a different lifetime.
    wait_for(deadline, "client completion", || {
        directory.join("done").is_file().then_some(())
    });
}

#[test]
#[ignore = "requires Windows USER; runs isolated native client and server in separate processes"]
fn public_advise_roundtrips_across_windows_processes() {
    run_pair::<WM_DDE_ADVISE>();
}

#[test]
#[ignore = "requires Windows USER; runs real DATA and both ACKs between two isolated processes"]
fn public_data_roundtrips_across_windows_processes() {
    run_pair::<WM_DDE_DATA>();
}

#[test]
#[ignore = "requires Windows USER; posts text and byte-stream POKEs to the isolated test server"]
fn public_poke_roundtrips_across_windows_processes() {
    run_pair::<WM_DDE_POKE>();
}

#[test]
#[ignore = "uses an independent native server to return DATA and a negative ACK"]
fn public_request_roundtrips_across_windows_processes() {
    run_pair::<WM_DDE_REQUEST>();
}

#[test]
#[ignore = "uses an independently running server which actually installs and removes a warm link"]
fn public_unadvise_roundtrips_across_windows_processes() {
    run_pair::<WM_DDE_UNADVISE>();
}

fn send_native_item_ack(native: &MSG, status: u16, item: usize) {
    let mut ack = wire::PackedDdeLParam::new(WM_DDE_ACK, usize::from(status), item).unwrap();
    // SAFETY: This test verified both the peer HWND and its process before replying.
    assert_ne!(
        unsafe {
            PostMessageW(
                native.wParam as HWND,
                WM_DDE_ACK.into(),
                native.hwnd as usize,
                ack.value(),
            )
        },
        0
    );
    ack.transfer_to_receiver();
}

fn reply_to_request(native: &MSG, status: u16) {
    let (format, item) = wire::unpack_without_free(WM_DDE_REQUEST, native.lParam).unwrap();
    assert_eq!((format, item), (1, usize::from(ITEM)));
    let bytes = [0, 0x30, 1, 0, b'R', b'1', 0];
    let mut data =
        (status & 0x8000 != 0).then(|| wire::NativeGlobalBlockLease::copy_from(&bytes).unwrap());
    let (message, low) = match &data {
        Some(block) => (WM_DDE_DATA, block.handle() as usize),
        None => (WM_DDE_ACK, usize::from(status)),
    };
    let mut packed = wire::PackedDdeLParam::new(message, low, item).unwrap();
    // SAFETY: Only the parent PID/HWND already checked by the test receives this reply.
    assert_ne!(
        unsafe {
            PostMessageW(
                native.wParam as HWND,
                message.into(),
                native.hwnd as usize,
                packed.value(),
            )
        },
        0
    );
    packed.transfer_to_receiver();
    if let Some(block) = &mut data {
        block.transfer_to_receiver();
    }
}

fn run_pair<const MESSAGE: u16>() {
    if std::env::var_os(CONTROL_DIR).is_some() {
        on_worker(run_native_server::<MESSAGE>);
        return;
    }
    on_worker(|state| {
        let deadline = Instant::now() + Duration::from_secs(14);
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        let name = match MESSAGE {
            WM_DDE_UNADVISE => UNADVISE_NAME,
            WM_DDE_REQUEST => REQUEST_NAME,
            WM_DDE_DATA => DATA_NAME,
            WM_DDE_POKE => POKE_NAME,
            _ => ADVISE_NAME,
        };
        let test_module = module_path!().split_once("::").unwrap().1;
        let mut child = TestChild(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    &format!("{test_module}::{name}"),
                    "--ignored",
                    "--test-threads=1",
                ])
                .env(CONTROL_DIR, path)
                .spawn()
                .unwrap(),
        );
        let remote = wait_for(deadline, "server window", || {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "server exited before publishing its HWND"
            );
            fs::read_to_string(path.join("server"))
                .ok()?
                .parse::<usize>()
                .ok()
        }) as HWND;
        let (pid, _) =
            super::super::super::super::win16_window_identity::native_owner_identity(remote)
                .unwrap();
        assert_eq!(pid, child.0.id());
        let server = win16_public_dde::capture_peer(state, remote)
            .unwrap()
            .unwrap();
        let class = RegisteredClass::new(Some(capture_window));
        let mut windows = HiddenWindows::new(state);
        let (client, local) = windows.create(class.0.as_ptr());
        publish(
            path,
            "client",
            &format!("{} {}", std::process::id(), local as usize),
        );
        if MESSAGE == WM_DDE_UNADVISE {
            let proposal = advise::post(state, server, client, ITEM, &[0, 0xc0, 1, 0])
                .unwrap()
                .unwrap();
            let ack = ack::queued(state, &remove(local, WM_DDE_ACK, deadline), true)
                .unwrap()
                .unwrap()
                .l_param
                .dde_item_ack()
                .unwrap();
            assert_eq!(
                (ack.kind, ack.transfer, ack.status),
                (Win16DdeItemAckKind::Advise, proposal, 0x8000)
            );
            assert_eq!(
                state
                    .borrow()
                    .public_dde_advise
                    .links
                    .warm_ack(server, client, ITEM),
                Some(true)
            );
        }
        for &status in statuses::<MESSAGE>() {
            if MESSAGE == WM_DDE_UNADVISE {
                let id = request::post_unadvise(state, server, client, 0, 0)
                    .unwrap()
                    .unwrap();
                let ack = ack::queued(state, &remove(local, WM_DDE_ACK, deadline), true)
                    .unwrap()
                    .unwrap()
                    .l_param
                    .dde_item_ack()
                    .unwrap();
                assert_eq!(
                    (ack.kind, ack.item, ack.transfer, ack.status),
                    (
                        Win16DdeItemAckKind::Unadvise { original_item: 0 },
                        0,
                        id,
                        status & 0x8000
                    )
                );
                assert_eq!(
                    state
                        .borrow()
                        .public_dde_advise
                        .links
                        .warm_ack(server, client, ITEM),
                    None
                );
                continue;
            }
            if MESSAGE == WM_DDE_REQUEST {
                let id = request::post(state, server, client, ITEM, 1)
                    .unwrap()
                    .unwrap();
                if status & 0x8000 != 0 {
                    let native = remove(local, WM_DDE_DATA, deadline);
                    let received = advise::queued(state, &native, true)
                        .unwrap()
                        .unwrap()
                        .dde_data
                        .unwrap();
                    assert_eq!(
                        received.request,
                        Some(runtime::Win16DdeRequestMatch {
                            transfer: id,
                            original_item: ITEM
                        })
                    );
                    assert!(
                        received
                            .bytes
                            .unwrap()
                            .starts_with(&[0, 0x30, 1, 0, b'R', b'1', 0])
                    );
                } else {
                    let native = remove(local, WM_DDE_ACK, deadline);
                    let received = ack::queued(state, &native, true)
                        .unwrap()
                        .unwrap()
                        .l_param
                        .dde_item_ack()
                        .unwrap();
                    assert_eq!(
                        (
                            received.kind,
                            received.peer,
                            received.transfer,
                            received.status
                        ),
                        (
                            Win16DdeItemAckKind::Request {
                                original_item: ITEM
                            },
                            server,
                            id,
                            status
                        )
                    );
                }
                assert!(
                    !state
                        .borrow()
                        .public_dde_requests
                        .has_outgoing(client, server, ITEM)
                );
                continue;
            }
            let bytes = payload::<MESSAGE>(status);
            let source = if MESSAGE == WM_DDE_POKE {
                advise::post_payload(
                    state,
                    server,
                    client,
                    ITEM,
                    Some(&bytes),
                    advise::Family::Poke,
                )
                .unwrap()
                .unwrap()
                .0
            } else if MESSAGE == WM_DDE_DATA {
                let (id, warm) = data::post(state, server, client, ITEM, Some(&bytes))
                    .unwrap()
                    .unwrap();
                assert!(!warm);
                id
            } else {
                advise::post(state, server, client, ITEM, &bytes)
                    .unwrap()
                    .unwrap()
            };
            let native = remove(local, WM_DDE_ACK, deadline);
            let queued = ack::queued(state, &native, true).unwrap().unwrap();
            assert_eq!(queued.window, Some(client));
            let reply = queued.l_param.dde_item_ack().unwrap();
            assert_eq!(
                reply.kind,
                if MESSAGE == WM_DDE_POKE {
                    Win16DdeItemAckKind::Poke {
                        original_item: ITEM,
                    }
                } else if MESSAGE == WM_DDE_DATA {
                    Win16DdeItemAckKind::Data
                } else {
                    Win16DdeItemAckKind::Advise
                }
            );
            assert_eq!(
                (reply.peer, reply.item, reply.status, reply.transfer),
                (server, ITEM, status, source)
            );
            let worker = state.borrow();
            let ledger = if MESSAGE == WM_DDE_POKE {
                &worker.public_dde_poke
            } else if MESSAGE == WM_DDE_DATA {
                &worker.public_dde_data
            } else {
                &worker.public_dde_advise
            };
            assert_eq!(ledger.outgoing_id(client, server, ITEM), None);
        }
        publish(path, "done", "");
        assert!(wait_for(deadline, "server exit", || child.0.try_wait().unwrap()).success());
    });
}

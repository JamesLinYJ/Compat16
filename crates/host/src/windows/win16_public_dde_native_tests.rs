//! Native, synchronous public-window DDE tests restricted to named hidden peers.

use super::super::super::{win16_public_dde, win16_window_worker};
use super::*;
use crate::windows::win16_classic_dde_wire::{NativeGlobalAtomLease, raw_atom_pair};
use runtime::{Win16DdeAtomPair, Win16MessageCallResult};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, PostMessageW, PostQuitMessage, SendMessageW, WM_APP,
};

const INITIATE: u32 = runtime::WM_DDE_INITIATE as u32;
const ACK: u32 = runtime::WM_DDE_ACK as u32;
const PROBE_ACK: u32 = WM_APP + 1;
const STOP: u32 = WM_APP + 2;

#[path = "win16_public_dde_advise_native_tests.rs"]
mod advise;
#[path = "win16_public_dde_advise_process_tests.rs"]
mod advise_process;
#[path = "win16_public_dde_data_native_tests.rs"]
mod data;
#[path = "win16_public_dde_request_native_tests.rs"]
mod request;
#[path = "win16_public_dde_unadvise_native_tests.rs"]
mod unadvise;
#[path = "win16_public_dde_terminate_native_tests.rs"]
mod terminate;

#[derive(Debug, PartialEq)]
enum Capture {
    Request(Win16HostWindow, Win16DdeAtomPair),
    Reply(Win16HostWindow, Win16DdeAtomPair),
    Ignored,
    Unexpected,
}

thread_local! {
    static CAPTURES: RefCell<Vec<(Win16HostWindow, Capture)>> = const { RefCell::new(Vec::new()) };
    static PEERS: Cell<Option<Peers>> = const { Cell::new(None) };
}

fn atoms() -> (Win16DdeAtomPair, [NativeGlobalAtomLease; 2]) {
    let codec = GuestTextCodec::new(1252).unwrap();
    let (application, app_lease) =
        NativeGlobalAtomLease::from_guest_name(b"Compat16.Dde.TestApp", codec).unwrap();
    let (topic, topic_lease) =
        NativeGlobalAtomLease::from_guest_name(b"Compat16.Dde.TestTopic", codec).unwrap();
    assert_ne!(application, topic);
    (
        Win16DdeAtomPair { application, topic },
        [app_lease, topic_lease],
    )
}

fn native_send(window: HWND, message: u32, sender: HWND, pair: Win16DdeAtomPair) -> isize {
    // SAFETY: The test owns these hidden windows and both atom references until the synchronous send returns.
    unsafe {
        SendMessageW(
            window,
            message,
            sender as usize,
            raw_atom_pair(pair.application, pair.topic),
        )
    }
}

// SAFETY: USER invokes this WndProc on the tested worker; default messages retain their original parameters.
unsafe extern "system" fn capture_window(hwnd: HWND, message: u32, w: usize, l: isize) -> isize {
    if matches!(message, INITIATE | ACK) {
        let Some(state) = win16_window_worker::worker_context() else {
            return -1;
        };
        let Ok(recipient) = win16_window_identity::adopt(&state, hwnd) else {
            return -1;
        };
        let observation = match win16_public_dde::capture(&state, recipient, message, w, l) {
            Ok(Some(Win16HostMessage::DdeInitiate { client, atoms })) => {
                Capture::Request(client, atoms)
            }
            Ok(Some(Win16HostMessage::DdeInitiateAck { server, atoms })) => {
                Capture::Reply(server, atoms)
            }
            Ok(None) => Capture::Ignored,
            _ => Capture::Unexpected,
        };
        CAPTURES.with_borrow_mut(|seen| seen.push((recipient, observation)));
        return 37;
    }
    // SAFETY: This forwards an unmodified invocation to the native default procedure.
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

#[test]
#[ignore = "requires the Windows USER desktop; sends only to two hidden windows"]
fn directed_dde_initiate_identifies_sender_atoms_and_recipient_on_the_owner_thread() {
    on_worker(|state| {
        let class = RegisteredClass::new(Some(capture_window));
        let mut windows = HiddenWindows::new(state);
        let (client, client_hwnd) = windows.create(class.0.as_ptr());
        let (server, server_hwnd) = windows.create(class.0.as_ptr());
        let (pair, mut leases) = atoms();
        native_send(client_hwnd, ACK, server_hwnd, pair);
        let result = win16_public_dde::initiate(state, Some(server), client, pair).unwrap();
        assert!(matches!(result, Win16MessageCallResult::Long(37)));
        native_send(client_hwnd, ACK, server_hwnd, pair);
        assert_eq!(
            CAPTURES.take(),
            [
                (client, Capture::Ignored),
                (server, Capture::Request(client, pair)),
                (client, Capture::Ignored),
            ]
        );
        for lease in &mut leases {
            lease.release().unwrap();
        }
    });
}

#[derive(Clone, Copy)]
struct Peers {
    client: usize,
    decoy: usize,
    pair: Win16DdeAtomPair,
}

// SAFETY: USER invokes this WndProc on the independent server's message thread. The test retains the hidden HWNDs and atom leases until the server stops.
unsafe extern "system" fn remote_server(hwnd: HWND, message: u32, w: usize, l: isize) -> isize {
    if message == STOP {
        // SAFETY: The stop command is addressed to this private test window and ends its own message loop.
        unsafe { PostQuitMessage(0) };
        return 0;
    }
    if matches!(message, INITIATE | PROBE_ACK) {
        let Some(peers) = PEERS.get() else { return -1 };
        let client = peers.client as HWND;
        if message == INITIATE {
            if w != peers.client || l != raw_atom_pair(peers.pair.application, peers.pair.topic) {
                return -2;
            }
            native_send(peers.decoy as HWND, ACK, hwnd, peers.pair);
            let swapped = Win16DdeAtomPair {
                application: peers.pair.topic,
                topic: peers.pair.application,
            };
            native_send(client, ACK, hwnd, swapped);
        }
        return native_send(client, ACK, hwnd, peers.pair);
    }
    // SAFETY: All other messages retain the original Windows parameters.
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

struct RemoteServer {
    hwnd: HWND,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl RemoteServer {
    fn start(peers: Peers) -> Self {
        let (ready, receive) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let class = RegisteredClass::new(Some(remote_server));
            PEERS.set(Some(peers));
            // SAFETY: Both strings and the registering module live on this thread for the full window lifetime.
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    class.0.as_ptr(),
                    ptr::null(),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    class.1,
                    ptr::null(),
                )
            };
            assert!(!hwnd.is_null());
            ready.send(hwnd as usize).unwrap();
            let mut message = MSG::default();
            // SAFETY: The test thread pumps its own native message queue into valid stack storage.
            while unsafe { GetMessageW(&mut message, ptr::null_mut(), 0, 0) } > 0 {
                // SAFETY: GetMessageW initialized the native dispatch record.
                unsafe { DispatchMessageW(&message) };
            }
            crate::windows::win32_safe::destroy_window(hwnd);
        });
        let hwnd = receive
            .recv_timeout(Duration::from_secs(5))
            .expect("start hidden DDE peer") as HWND;
        Self {
            hwnd,
            worker: Some(worker),
        }
    }
}

impl Drop for RemoteServer {
    fn drop(&mut self) {
        // SAFETY: The thread retains this hidden window until it consumes STOP.
        if unsafe { PostMessageW(self.hwnd, STOP, 0, 0) } != 0 {
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }
}

#[test]
#[ignore = "requires Windows USER; exercises synchronous ACKs from an isolated hidden server thread"]
fn native_dde_ack_is_scoped_to_the_waiting_client_matching_atoms_and_send_lifetime() {
    on_worker(|state| {
        let class = RegisteredClass::new(Some(capture_window));
        let mut windows = HiddenWindows::new(state);
        let (client, client_hwnd) = windows.create(class.0.as_ptr());
        let (decoy, decoy_hwnd) = windows.create(class.0.as_ptr());
        let (pair, mut leases) = atoms();
        let peer = RemoteServer::start(Peers {
            client: client_hwnd as usize,
            decoy: decoy_hwnd as usize,
            pair,
        });
        let server = win16_window_identity::adopt(state, peer.hwnd).unwrap();
        native_send(peer.hwnd, PROBE_ACK, client_hwnd, pair);
        let result = win16_public_dde::initiate(state, Some(server), client, pair).unwrap();
        assert!(matches!(result, Win16MessageCallResult::Long(37)));
        native_send(peer.hwnd, PROBE_ACK, client_hwnd, pair);
        assert_eq!(
            CAPTURES.take(),
            [
                (client, Capture::Ignored),
                (decoy, Capture::Ignored),
                (client, Capture::Ignored),
                (client, Capture::Reply(server, pair)),
                (client, Capture::Ignored),
            ]
        );
        for lease in &mut leases {
            lease.release().unwrap();
        }
        remove_window_maps(state, server, peer.hwnd);
    });
}

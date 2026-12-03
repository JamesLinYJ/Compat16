//! Real USER32 cross-process ADVISE/ACK without broadcasting to the desktop.
use super::super::super::super::{
    win16_public_dde_advise as advise, win16_public_dde_advise_ack as ack,
};
use super::*;
use crate::windows::win16_classic_dde_wire as wire;
use runtime::{WM_DDE_ACK, WM_DDE_ADVISE, Win16MessageParam};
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
const NAME: &str = "public_advise_roundtrips_across_windows_processes";
const ITEM: u16 = 37;
const STATUSES: [u16; 2] = [0x8105, 0x4031];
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

fn run_native_server(state: &Rc<RefCell<WorkerState>>) {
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
    for status in STATUSES {
        let native = remove(receiver, WM_DDE_ADVISE, deadline);
        assert_eq!(native.hwnd, receiver);
        let from = native.wParam as HWND;
        assert_eq!(from, expected_client);
        assert_eq!(
            super::super::super::super::win16_window_identity::native_owner_identity(from)
                .unwrap()
                .0,
            parent_pid
        );
        let (allocation, item) = wire::unpack_and_free(WM_DDE_ADVISE, native.lParam).unwrap();
        assert_eq!(item, usize::from(ITEM));
        let bytes = wire::snapshot_global_block(allocation as HGLOBAL).unwrap();
        assert!(bytes.starts_with(&OPTIONS));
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
        if status & 0x8000 != 0 {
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
    if std::env::var_os(CONTROL_DIR).is_some() {
        on_worker(run_native_server);
        return;
    }
    on_worker(|state| {
        let deadline = Instant::now() + Duration::from_secs(14);
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        let test_module = module_path!().split_once("::").unwrap().1;
        let mut child = TestChild(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    &format!("{test_module}::{NAME}"),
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
        for status in STATUSES {
            let source = advise::post(state, server, client, ITEM, &OPTIONS)
                .unwrap()
                .unwrap();
            let native = remove(local, WM_DDE_ACK, deadline);
            let queued = ack::queued(state, &native, true).unwrap().unwrap();
            assert_eq!(queued.window, Some(client));
            assert_eq!(
                queued.l_param,
                Win16MessageParam::DdeAdviseAck {
                    peer: server,
                    item: ITEM,
                    status,
                    transfer: source,
                }
            );
            assert_eq!(
                state
                    .borrow()
                    .public_dde_advise
                    .outgoing_id(client, server, ITEM),
                None
            );
        }
        publish(path, "done", "");
        assert!(wait_for(deadline, "server exit", || child.0.try_wait().unwrap()).success());
    });
}

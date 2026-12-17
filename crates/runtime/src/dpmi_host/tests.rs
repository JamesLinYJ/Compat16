//! Small, self-contained COM guests. The byte streams below run through
//! INT 2Fh, the FAR entry, architectural x86, INT 31h and DOS termination.
mod memory;
mod transitions;
mod video;

use super::*;
use crate::ExecutionEngine;
use devices::{keyboard::KeyStroke, video::ConsoleSnapshot};
use dos_kernel::{
    DosDirectoryEntry, DosFileAccess, DosFileSharing, DosHost, DosHostError, DosHostFile,
    DosHostSearch, DosSeekOrigin,
};

#[derive(Default)]
struct Host {
    calls: Vec<(u16, bool)>,
    last_frame: Option<(u16, u16, [u32; 2])>,
}
crate::win16_runtime::test_support::reject_dos_host_calls!(Host, 3);
impl RuntimeHost for Host {
    fn epoch_seconds(&self) -> i64 {
        0
    }
    fn read_bios_key(&mut self) -> Machine<KeyStroke> {
        panic!("unexpected keyboard read")
    }
    fn try_read_bios_key(&mut self) -> Machine<Option<KeyStroke>> {
        Ok(None)
    }
    fn render_text(&mut self, _: &ConsoleSnapshot) -> Machine<()> {
        Ok(())
    }
    fn render_graphics(&mut self, frame: &devices::vga::VgaFrame) -> Machine<()> {
        assert_eq!(
            frame.pixels.len(),
            usize::from(frame.width) * usize::from(frame.height)
        );
        self.last_frame = Some((
            frame.width,
            frame.height,
            [frame.pixels[0], frame.pixels[1]],
        ));
        Ok(())
    }
    fn observe_dpmi_service(
        &mut self,
        _: u64,
        before: &Registers,
        after: &Registers,
        switched: bool,
    ) {
        self.calls.push((before.ax(), switched || !after.carry()));
    }
}
impl crate::RuntimeDdeHost for Host {
    fn win16_dde_abort(&mut self) -> crate::Win16DdeAbortReceipt {
        panic!("unexpected DDE")
    }
}
impl crate::RuntimeMciHost for Host {}
impl crate::RuntimeMidiHost for Host {}
impl crate::RuntimeNetbiosHost for Host {}

fn entry(wide: bool) -> Vec<u8> {
    let mut code = vec![
        0xb8, 0x87, 0x16, 0xcd, 0x2f, // multiplex query
        0x06, 0x57, 0x89, 0xe5, // push es, push di, mov bp,sp
        0xb8, wide as u8, 0, 0xff, 0x5e, 0, // call far ss:[bp]
        0x83, 0xc4, 4, 0x1e, 0x07, // restore stack, ES=DS
    ];
    if wide {
        code.extend_from_slice(&[
            0x0e, 0x5b, 0xb8, 0x0a, 0, 0xcd, 0x31, // alias CS
            0x89, 0xc3, 0xb9, 0xfa, 0x40, 0xb8, 9, 0, 0xcd, 0x31, // 32-bit code
            0x53, 0x68,
        ]);
        let dest = 0x100 + code.len() as u16 + 3;
        code.extend_from_slice(&dest.to_le_bytes());
        code.push(0xcb);
    }
    code
}

fn at(code: &mut Vec<u8>, ip: u16, bytes: &[u8]) {
    assert!(usize::from(ip) >= code.len() + 0x100);
    code.resize(usize::from(ip) - 0x100, 0);
    code.extend_from_slice(bytes);
}

fn run_engine(code: &[u8], engine: ExecutionEngine, budget: u64) -> (Runtime, Host, u8) {
    let mut rt = Runtime::load(code, &[], b"DPMI.COM").unwrap();
    let env = real_address(rt.dos.psp_segment(), 0x2c);
    let saved_env = rt.memory.read_u16(env).unwrap();
    rt.set_execution_engine(engine);
    let mut host = Host::default();
    let exit = rt.run(&mut host, budget).unwrap_or_else(|e| {
        panic!(
            "{e:?} {:?} {:?}",
            rt.cpu.regs,
            host.calls.iter().rev().take(8).collect::<Vec<_>>()
        )
    });
    assert!(rt.dpmi.as_ref().unwrap().clients.is_empty());
    assert_eq!(rt.memory.read_u16(env).unwrap(), saved_env);
    assert_eq!(rt.dpmi.as_ref().unwrap().pool.stats().allocated_pages, 0);
    (rt, host, exit)
}

fn run(code: &[u8], exit: u8) -> (Runtime, Host) {
    let (rt, host, actual) = run_engine(code, ExecutionEngine::Interpreter, 10000);
    assert_eq!(actual, exit, "calls {:?}", host.calls);
    (rt, host)
}

#[test]
fn installation_and_mode_entry_both_widths() {
    for wide in [false, true] {
        let mut code = entry(wide);
        if wide {
            code.extend_from_slice(&[0xb8, 0, 4, 0, 0, 0xcd, 0x31, 0xb4, 0x4c, 0xcd, 0x21]);
        } else {
            code.extend_from_slice(&[0xb8, 0, 4, 0xcd, 0x31, 0xb4, 0x4c, 0xcd, 0x21]);
        }
        let (_, host) = run(&code, VERSION as u8);
        assert_eq!(host.calls.last(), Some(&(0x400, true)));
        assert!(host.calls.iter().all(|row| row.1));
    }
}

#[test]
fn guest_interrupt_and_old_exception_frame_can_redirect_ip() {
    let mut code = entry(false);
    code.extend_from_slice(&[
        0x0e, 0x59, 0xba, 0x00, 2, 0xb3, 0x64, 0xb8, 5, 2, 0xcd, 0x31, // 0205h
        0xcd, 0x64, 0x89, 0xc6, // handler supplied AX
        0x0e, 0x59, 0xba, 0x10, 2, 0xb3, 6, 0xb8, 3, 2, 0xcd, 0x31, // 0203h
        0x0f, 0x0b, // UD2, skip both bytes
        0x89, 0xf0, 0xb4, 0x4c, 0xcd, 0x21,
    ]);
    at(&mut code, 0x200, &[0xb8, 0x33, 0, 0xcf]);
    at(
        &mut code,
        0x210,
        &[0x89, 0xe5, 0x83, 0x46, 6, 2, 0x46, 0xcb],
    );
    let (_, host) = run(&code, 0x34);
    assert_eq!(host.calls, [(0x205, true), (0x203, true)]);
}

#[test]
fn simulated_far_call_and_iret_copy_parameters_without_consuming_pm_stack() {
    for function in [1, 2] {
        let mut code = entry(false);
        code.extend_from_slice(&[
            0xbf, 0, 3, 0x68, 0x37, 0, // ES:DI=image, push parameter
            0xb9, 1, 0, 0x31, 0xdb, 0xb8, function, 3, 0xcd, 0x31, 0x58, 0x03, 0x45, 0x1c, 0xb4,
            0x4c, 0xcd, 0x21,
        ]);
        at(
            &mut code,
            0x200,
            &[
                0x89,
                0xe5,
                0x8b,
                0x46,
                if function == 1 { 4 } else { 6 },
                0x40,
                if function == 1 { 0xcb } else { 0xcf },
            ],
        );
        at(&mut code, 0x300, &[0; 50]);
        at(&mut code, 0x340, &[]);
        code[0x200 + 42..0x200 + 46].copy_from_slice(&[0, 2, 0, 0x10]);
        let (rt, host) = run(&code, 0x6f);
        assert_eq!(host.calls, [(0x300 + u16::from(function), true)]);
        assert_eq!(
            rt.memory.read_u16(real_address(0x1000, 0x31c)).unwrap(),
            0x38
        );
    }
}

#[test]
fn nested_real_callback_uses_editable_register_image_and_locked_stack() {
    let mut code = entry(false);
    code.extend_from_slice(&[
        0x1e, 0x0e, 0x1f, 0xbe, 0x40, 2, 0xbf, 0x40, 3, 0xb8, 3, 3, 0xcd, 0x31, 0x1f, // 0303h
        0x89, 0x16, 1, 2, 0x89, 0x0e, 3, 2, // patch the guest CALL FAR
        0x51, 0x52, 0xbf, 0, 3, 0x31, 0xdb, 0x31, 0xc9, 0xb8, 1, 3, 0xcd, 0x31, 0x5a, 0x59, 0xb8,
        4, 3, 0xcd, 0x31, // release callback
        0xa1, 0x1c, 3, 0xb4, 0x4c, 0xcd, 0x21,
    ]);
    at(&mut code, 0x200, &[0x9a, 0, 0, 0, 0, 0x40, 0xcb]);
    at(
        &mut code,
        0x240,
        &[
            0x83, 0xc7, 42, 0xfc, 0xa5, 0xa5, // MOVSW twice SS:SP -> IP:CS
            0x26, 0x83, 0x05, 4, // increment SP
            0x83, 0xef, 46, 0x26, 0xc7, 0x45, 28, 0x42, 0, 0xcf,
        ],
    );
    at(&mut code, 0x32a, &[0, 2, 0, 0x10]);
    let (rt, host) = run(&code, 0x43);
    assert_eq!(host.calls, [(0x303, true), (0x301, true), (0x304, true)]);
    assert_eq!(rt.dpmi.as_ref().unwrap().counters.callbacks, 1);
}

#[test]
fn guest_page_fault_handler_commits_then_unprotects_and_retries_write() {
    let mut code = entry(true);
    code.extend_from_slice(&[
        0x0e, 0x59, 0xba, 0, 2, 0, 0, 0xb3, 14, 0xb8, 0x12, 2, 0, 0, 0xcd,
        0x31, // #PF extended
        0x31, 0xdb, 0x31, 0xd2, 0xb9, 0, 0x10, 0, 0, 0xb8, 4, 5, 0, 0, 0xcd,
        0x31, // 0504h uncommitted page
        0x89, 0x1d, 0x50, 3, 0, 0, // saved base, ESI=handle
        0x31, 0xc0, 0xb9, 1, 0, 0, 0, 0xcd, 0x31, 0x89, 0xc3, // one selector
        0x8b, 0x15, 0x50, 3, 0, 0, 0x89, 0xd1, 0xc1, 0xe9, 16, 0xb8, 7, 0, 0, 0, 0xcd,
        0x31, // set base
        0x31, 0xc9, 0xba, 0xff, 0x0f, 0, 0, 0xb8, 8, 0, 0, 0, 0xcd, 0x31, 0x8e,
        0xe3, // limit, FS
        0x64, 0xc6, 5, 0x40, 0, 0, 0, 0x2a, // first write faults, retry
        0x31, 0xdb, 0xb9, 1, 0, 0, 0, 0xba, 0x12, 3, 0, 0, 0xb8, 7, 5, 0, 0, 0xcd,
        0x31, // read-only
        0x64, 0xfe, 5, 0x40, 0, 0, 0, // RMW faults, retry
        0xba, 0x14, 3, 0, 0, 0xb8, 6, 5, 0, 0, 0xcd, 0x31, // read attributes
        0x64, 0xa0, 0x40, 0, 0, 0, 0xb4, 0x4c, 0xcd, 0x21,
    ]);
    at(
        &mut code,
        0x200,
        &[
            0x8b, 0x44, 0x24, 0x50, 0xa3, 0x54, 3, 0, 0, // CR2
            0x8b, 0x44, 0x24, 0x28, 0xa3, 0x58, 3, 0, 0, // error code
            0xff, 5, 0x5c, 3, 0, 0, // count
            0x31, 0xdb, 0xb9, 1, 0, 0, 0, 0xba, 0x10, 3, 0, 0, 0xb8, 7, 5, 0, 0, 0xcd, 0x31, 0x83,
            0xc4, 32, 0xcb, // return using the expanded frame
        ],
    );
    at(&mut code, 0x310, &[9, 0, 3, 0]);
    for engine in [ExecutionEngine::Jit, ExecutionEngine::Interpreter] {
        let (rt, host, exit) = run_engine(&code, engine, 10000);
        assert_eq!(exit, 43);
        assert!(host.calls.iter().all(|p| p.1), "{:?}", host.calls);
        let get = |ip| {
            rt.memory
                .read_u32(real_address(rt.dos.psp_segment(), ip))
                .unwrap()
        };
        assert_eq!(get(0x350) + 0x40, get(0x354));
        assert_eq!(get(0x358), 7);
        assert_eq!(get(0x35c), 2);
        assert_eq!(get(0x314) & 0xffff, 0x79);
    }
}

#[test]
fn processor_data_watchpoint_reports_hits_to_the_virtual_dr6() {
    let mut code = entry(false);
    code.extend_from_slice(&[
        0x0e, 0x59, 0xba, 0, 2, 0xb3, 1, 0xb8, 3, 2, 0xcd, 0x31, 0xbb, 1, 0, 0xb9, 0, 3, 0xba, 2,
        1, 0xb8, 0, 11, 0xcd, 0x31, // write word 10300
        0xc7, 0x06, 0, 3, 0x37, 0x13, 0xb8, 2, 11, 0xcd, 0x31, 0x50, // save status
        0xb8, 3, 11, 0xcd, 0x31, 0xb8, 2, 11, 0xcd, 0x31, 0xa3, 6, 3, 0xb8, 1, 11, 0xcd, 0x31,
        0x58, 0xb4, 0x4c, 0xcd, 0x21,
    ]);
    at(
        &mut code,
        0x200,
        &[
            0x89, 0xe5, 0x8b, 0x46, 0x28, 0xa3, 2, 3, 0xff, 6, 4, 3, 0xcb,
        ],
    );
    let (rt, host) = run(&code, 1);
    let get = |ip| {
        rt.memory
            .read_u16(real_address(rt.dos.psp_segment(), ip))
            .unwrap()
    };
    assert_eq!(get(0x302), 1);
    assert_eq!(get(0x304), 1);
    assert_eq!(get(0x306), 0);
    assert!(host.calls.iter().all(|p| p.1));
}

fn start() -> (Runtime, Box<Server>) {
    let mut rt = Runtime::load(&[0xcd, 0x20], &[], b"TEST.COM").unwrap();
    let mut s = Box::new(Server::new(&mut rt).unwrap());
    start_client(&mut rt, &mut s);
    (rt, s)
}

fn start_client(rt: &mut Runtime, s: &mut Server) {
    let psp = rt.dos.psp_segment();
    rt.cpu.regs = Registers {
        eax: 1,
        ds: psp,
        ss: psp,
        esp: 0xfffa,
        cs: ROM,
        eip: u32::from(ENTRY),
        eflags: 2,
        ..Default::default()
    };
    rt.memory
        .write_u32(real_address(psp, 0xfffa), pair(psp, 0x100))
        .unwrap();
    s.start(rt).unwrap();
    rt.cpu.regs.es = rt.cpu.regs.ds;
}

fn request(rt: &mut Runtime, s: &mut Server, ax: u16) -> Status<()> {
    rt.cpu.regs.set_ax(ax);
    let r = &rt.cpu.regs;
    let event = CpuEventObservation {
        source: CpuEventSource::SoftwareInterrupt,
        vector: 0x31,
        saved_ip: r.eip,
        saved_cs: r.cs,
        saved_flags: r.eflags,
        error_code: None,
    };
    s.event(rt, &mut Host::default(), event).unwrap();
    if rt.cpu.regs.carry() {
        Err(rt.cpu.regs.ax())
    } else {
        Ok(())
    }
}

fn shared_open(rt: &mut Runtime, s: &mut Server, size: u32, name: &[u8]) -> (u32, u32, u32) {
    let r = &mut rt.cpu.regs;
    r.edi = 0x300;
    r.es = r.ds;
    let addr = real_address(rt.dos.psp_segment(), 0x300);
    rt.memory.write(addr, &[0; 28]).unwrap();
    rt.memory.write_u32(addr, size).unwrap();
    rt.memory.write_u32(PhysAddr(addr.0 + 16), 0x340).unwrap();
    rt.memory.write_u16(PhysAddr(addr.0 + 20), r.es).unwrap();
    rt.memory.write(PhysAddr(addr.0 + 64), name).unwrap();
    request(rt, s, 0xd00).unwrap();
    let get = |delta| rt.memory.read_u32(PhysAddr(addr.0 + delta)).unwrap();
    (get(8), get(12), get(4))
}

fn share_action(
    rt: &mut Runtime,
    s: &mut Server,
    handle: u32,
    action: u16,
    flags: u16,
) -> Status<()> {
    rt.cpu.regs.set_si((handle >> 16) as u16);
    rt.cpu.regs.set_di(handle as u16);
    rt.cpu.regs.set_dx(flags);
    request(rt, s, action)
}

#[test]
fn named_memory_has_stable_size_distinct_handles_and_detects_exec_deadlock() {
    let (mut rt, mut s) = start();
    let (h, addr, size) = shared_open(&mut rt, &mut s, 37, b"named\0");
    let (h2, addr2, size2) = shared_open(&mut rt, &mut s, 8000, b"named\0");
    assert_eq!((addr, size), (addr2, size2));
    assert_eq!(size, 37);
    assert_ne!(h, h2);
    assert_eq!(rt.memory.read_u32(PhysAddr(addr)).unwrap(), 0);
    rt.memory.write_u32(PhysAddr(addr), 0x12345678).unwrap();
    share_action(&mut rt, &mut s, h, 0xd02, 0).unwrap();
    share_action(&mut rt, &mut s, h, 0xd01, 0).unwrap();
    assert_eq!(share_action(&mut rt, &mut s, h, 0xd01, 0), Err(0x8023));
    let parent = rt.cpu.capture_context();
    start_client(&mut rt, &mut s);
    let (h3, other, _) = shared_open(&mut rt, &mut s, 0, b"named\0");
    assert_eq!(addr, other);
    assert_eq!(
        rt.memory
            .read_u32(
                s.clients
                    .last()
                    .unwrap()
                    .pages
                    .client_buffer(other, 4, false)
                    .unwrap()
            )
            .unwrap(),
        0x12345678
    );
    assert_eq!(share_action(&mut rt, &mut s, h2, 0xd01, 0), Err(0x8023));
    assert_eq!(share_action(&mut rt, &mut s, h3, 0xd02, 1), Err(0x8018));
    assert_eq!(share_action(&mut rt, &mut s, h3, 0xd02, 0), Err(0x8004));
    rt.dpmi = Some(s);
    rt.dpmi_finish(true).unwrap();
    assert!(rt.xms.a20_state().enabled);
    assert!(rt.memory.a20_enabled());
    let mut s = rt.dpmi.take().unwrap();
    rt.cpu.restore_context(&parent).unwrap();
    share_action(&mut rt, &mut s, h2, 0xd03, 0).unwrap();
    share_action(&mut rt, &mut s, h2, 0xd01, 0).unwrap();
    assert_eq!(s.pool.stats().allocated_pages, 0);
    let (h, _, n) = shared_open(&mut rt, &mut s, 0, b"only_lock\0");
    assert_eq!(n, 0);
    share_action(&mut rt, &mut s, h, 0xd02, 2).unwrap();
    share_action(&mut rt, &mut s, h, 0xd03, 1).unwrap();
    assert_eq!(share_action(&mut rt, &mut s, h, 0xd03, 1), Err(0x8002));
    share_action(&mut rt, &mut s, h, 0xd01, 0).unwrap();
}

#[test]
fn resident_callbacks_use_new_selectors_and_unload_in_reverse_order() {
    // The provider lives in DOS paragraphs retained by 0C01h. Enter the
    // second client on the same virtual machine with a fresh CPU and PSP.
    let mut code = entry(false);
    code.extend_from_slice(&[
        0xbf, 0, 3, 0x1e, 0x5b, 0xb8, 11, 0, 0xcd, 0x31, // data descriptor
        0xbf, 8, 3, 0x0e, 0x5b, 0xb8, 11, 0, 0xcd, 0x31, // code descriptor
        0xbf, 0, 3, 0xb8, 0, 12, 0xcd, 0x31, // register
        0xba, 0x40, 0, 0xb3, 0x54, 0xb8, 1, 12, 0xcd, 0x31, 0x0f, 0x0b,
    ]);
    at(
        &mut code,
        0x200,
        &[0x89, 0xc6, 0xfe, 0x84, 0x40, 3, 0x3c, 1, 0xf5, 0xcb],
    ); // count both calls, CF=1 on exit
    at(&mut code, 0x310, &[0, 2]);
    let (mut rt, host) = run(&code, 0x54);
    assert_eq!(host.calls.last(), Some(&(0xc01, true)));
    assert_eq!(rt.dpmi.as_ref().unwrap().providers.len(), 1);
    let psp = rt.dos.psp_segment();
    let mut next = entry(false);
    next.extend_from_slice(&[0xb8, 0x27, 0x4c, 0xcd, 0x21]);
    rt.memory.write(real_address(psp, 0x100), &next).unwrap();
    rt.cpu = Cpu::new(Registers {
        cs: psp,
        ss: psp,
        ds: psp,
        es: psp,
        eip: 0x100,
        esp: 0x3f0,
        eflags: 2,
        ..Default::default()
    });
    assert_eq!(rt.run(&mut Host::default(), 1000).unwrap(), 0x27);
    assert_eq!(
        rt.memory.read_u16(real_address(psp, 0x340)).unwrap(),
        0x0101
    );
    assert!(rt.dpmi.as_ref().unwrap().providers.is_empty());
}

#[test]
fn moving_resize_updates_selected_segments_and_keeps_pte_and_lock_counts() {
    let (mut rt, mut s) = start();
    let psp = rt.dos.psp_segment();
    let data = rt.cpu.regs.ds;
    rt.cpu.regs.ecx = 4096;
    rt.cpu.regs.edx = 1;
    request(&mut rt, &mut s, 0x504).unwrap();
    let base = rt.cpu.regs.ebx;
    let old = rt.cpu.regs.esi;
    rt.cpu.regs.ebx = base;
    assert_eq!(request(&mut rt, &mut s, 0x504), Err(0x8012));
    rt.cpu.regs.ebx = base + 4096;
    request(&mut rt, &mut s, 0x504).unwrap();
    rt.cpu.regs.ecx = 1;
    request(&mut rt, &mut s, 0).unwrap();
    let selector = rt.cpu.regs.ax();
    rt.cpu.regs.set_bx(selector);
    set_pair(&mut rt.cpu.regs, base + 5);
    request(&mut rt, &mut s, 7).unwrap();
    rt.memory
        .write_u16(real_address(psp, 0x300), selector)
        .unwrap();
    rt.memory.write_u16(real_address(psp, 0x302), data).unwrap();
    rt.memory.write_u32(PhysAddr(base), 0xfedcba98).unwrap();
    rt.cpu.regs.set_bx((base >> 16) as u16);
    rt.cpu.regs.set_cx(base as u16);
    rt.cpu.regs.esi = 0;
    rt.cpu.regs.edi = 8192;
    request(&mut rt, &mut s, 0x600).unwrap();
    rt.cpu.regs.esi = old;
    rt.cpu.regs.edx = 3;
    rt.cpu.regs.ecx = 8192;
    rt.cpu.regs.ebx = 0x300;
    rt.cpu.regs.edi = 2;
    request(&mut rt, &mut s, 0x505).unwrap();
    let new = rt.cpu.regs.ebx;
    assert_ne!(base, new);
    let c = &s.clients[0];
    assert_eq!(c.ldt.get(selector).unwrap().base, new + 5);
    assert_eq!(c.ldt.get(data).unwrap().base, u32::from(psp) << 4);
    assert_eq!(rt.memory.read_u32(PhysAddr(new)).unwrap(), 0xfedcba98);
    assert!(c.pages.client_buffer(base, 1, false).is_none());
    assert!(c.blocks.locks.contains_key(&(new / 4096)));
    assert!(c.blocks.locks.contains_key(&(base / 4096 + 1)));
    assert!(!c.blocks.locks.contains_key(&(base / 4096)));
    rt.cpu.regs.esi = old >> 16;
    rt.cpu.regs.edi = old & 0xffff;
    assert_eq!(request(&mut rt, &mut s, 0x50a), Err(0x8023));
}

#[test]
fn moving_resize_updates_expand_down_segments_by_first_valid_byte() {
    let (mut rt, mut s) = start();
    let psp = rt.dos.psp_segment();
    rt.cpu.regs.ecx = 4096;
    rt.cpu.regs.edx = 1;
    request(&mut rt, &mut s, 0x504).unwrap();
    let base = rt.cpu.regs.ebx;
    let old = rt.cpu.regs.esi;
    rt.cpu.regs.ebx = base + 4096;
    request(&mut rt, &mut s, 0x504).unwrap();

    let mut make_expand_down = |seg_base: u32, limit: u32, rights: u16| -> u16 {
        rt.cpu.regs.ecx = 1;
        request(&mut rt, &mut s, 0).unwrap();
        let sel = rt.cpu.regs.ax();
        rt.cpu.regs.set_bx(sel);
        rt.cpu.regs.set_cx(rights);
        request(&mut rt, &mut s, 9).unwrap();
        set_pair(&mut rt.cpu.regs, limit);
        request(&mut rt, &mut s, 8).unwrap();
        set_pair(&mut rt.cpu.regs, seg_base);
        request(&mut rt, &mut s, 7).unwrap();
        sel
    };

    // First valid byte is seg_base + limit + 1 == base.
    let expand_at_start = make_expand_down(base.wrapping_sub(0x1000), 0x0fff, 0x00f6);
    // First valid byte is base - 1 (outside old allocation).
    let expand_before = make_expand_down(base.wrapping_sub(0x1001), 0x0fff, 0x00f6);
    // Empty 16-bit and 32-bit expand-down segments have no valid offsets.
    let expand_empty_16 = make_expand_down(base, 0xffff, 0x00f6);
    let expand_empty_32 = make_expand_down(base, u32::MAX, 0x40f6);

    for (index, sel) in [
        expand_at_start,
        expand_before,
        expand_empty_16,
        expand_empty_32,
    ]
    .into_iter()
    .enumerate()
    {
        rt.memory
            .write_u16(real_address(psp, 0x300 + (index as u16) * 2), sel)
            .unwrap();
    }

    rt.cpu.regs.esi = old;
    rt.cpu.regs.edx = 3;
    rt.cpu.regs.ecx = 8192;
    rt.cpu.regs.ebx = 0x300;
    rt.cpu.regs.edi = 4;
    request(&mut rt, &mut s, 0x505).unwrap();
    let new = rt.cpu.regs.ebx;
    assert_ne!(base, new);

    let c = &s.clients[0];
    let updated = c.ldt.get(expand_at_start).unwrap();
    assert_eq!(updated.base, new.wrapping_sub(0x1000));
    assert_eq!(updated.range(0x1000, 1, false).unwrap(), PhysAddr(new));
    assert_eq!(
        c.ldt.get(expand_before).unwrap().base,
        base.wrapping_sub(0x1001)
    );
    assert_eq!(c.ldt.get(expand_empty_16).unwrap().base, base);
    assert_eq!(c.ldt.get(expand_empty_32).unwrap().base, base);
}

fn counted_loop(body: &[u8], iterations: u32) -> Vec<u8> {
    let mut code = entry(true);
    code.push(0xfa); // CLI keeps asynchronous timer ticks out of the measurement.
    code.push(0xb9);
    code.extend_from_slice(&iterations.to_le_bytes());
    code.extend_from_slice(&[0x31, 0xc0]); // XOR EAX,EAX
    code.extend_from_slice(body);
    code.extend_from_slice(&[
        0x49,
        0x75,
        0u8.wrapping_sub((body.len() + 3) as u8),
        0xb4,
        0x4c,
        0xcd,
        0x21,
    ]);
    code
}

#[test]
fn hot_protected_loops_still_use_the_checked_jit() {
    let code = counted_loop(&[0x83, 0xc0, 3], 16384);
    let (a, _, ea) = run_engine(&code, ExecutionEngine::Interpreter, 60000);
    let (b, _, eb) = run_engine(&code, ExecutionEngine::Jit, 60000);
    assert_eq!(ea, eb);
    assert_eq!(a.instructions, b.instructions);
    assert_eq!(a.cpu.regs, b.cpu.regs);
    #[cfg(all(windows, any(target_arch = "x86_64", target_arch = "aarch64")))]
    assert!(
        b.jit_statistics().loop_iterations > 15000,
        "{:?}",
        b.jit_statistics()
    );
}

#[test]
#[ignore = "release benchmark, reports medians without a machine-dependent latency threshold"]
fn resident_dispatch_benchmark() {
    use std::time::Instant;
    for engine in [ExecutionEngine::Interpreter, ExecutionEngine::Jit] {
        for (name, code, n) in [
            ("integer", counted_loop(&[0x83, 0xc0, 3], 500000), 500000),
            (
                "int31_0902",
                counted_loop(&[0xb8, 2, 9, 0, 0, 0xcd, 0x31], 50000),
                50000,
            ),
        ] {
            let mut times = Vec::new();
            for _ in 0..7 {
                let start = Instant::now();
                let (rt, _, _) = run_engine(&code, engine, 2_000_000);
                times.push(start.elapsed().as_nanos());
                if name == "int31_0902" {
                    assert_eq!(rt.dpmi_statistics().unwrap().services, 50002);
                } else {
                    assert_eq!(rt.cpu.regs.al(), (500000 * 3) as u8);
                }
            }
            times.sort_unstable();
            eprintln!(
                "DPMI {engine:?} {name}  {n} iterations, median {} ns/iteration (includes startup)",
                times[3] / n
            );
        }
    }
}

use super::*;
use devices::vga::vbe;
use x86_cpu::managed_pages::{FRAME, PAGE};

fn video(rt: &mut Runtime, ax: u16, bx: u16, cx: u16, dx: u16) -> Registers {
    let mut regs = Registers {
        es: 0x2000,
        edi: 0x100,
        ..Default::default()
    };
    regs.set_ax(ax);
    regs.set_bx(bx);
    regs.set_cx(cx);
    regs.set_dx(dx);
    vbe::dispatch(rt.devices.video.vga(), &mut regs, &mut rt.memory).unwrap();
    regs
}

fn mapping(rt: &mut Runtime, server: &mut Server, call: u16, base: u32, size: u32) -> Status<()> {
    let r = &mut rt.cpu.regs;
    r.set_bx((base >> 16) as u16);
    r.set_cx(base as u16);
    r.set_si((size >> 16) as u16);
    r.set_di(size as u16);
    request(rt, server, call)
}

#[test]
fn linear_display_advertises_only_registered_vram_and_banks_share_its_bytes() {
    let (mut rt, mut server) = start();
    let buffer = PhysAddr(0x20100);
    rt.memory.write_u8(PhysAddr(buffer.0 + 256), 0xa5).unwrap();
    assert_eq!(video(&mut rt, 0x4f00, 0, 0, 0).ax(), 0x004f);
    assert_eq!(rt.memory.read_u16(PhysAddr(buffer.0 + 4)).unwrap(), 0x0102);
    assert_eq!(rt.memory.read_u8(PhysAddr(buffer.0 + 256)).unwrap(), 0xa5);
    rt.memory.write(buffer, b"VBE2").unwrap();
    assert_eq!(video(&mut rt, 0x4f00, 0, 0, 0).ax(), 0x004f);
    assert_eq!(rt.memory.read_u16(PhysAddr(buffer.0 + 4)).unwrap(), 0x0200);
    for field in [6, 22, 26, 30] {
        let ptr = rt.memory.read_u32(PhysAddr(buffer.0 + field)).unwrap();
        let addr = real_address((ptr >> 16) as u16, ptr as u16);
        assert!((buffer.0 + 256..buffer.0 + 512).contains(&addr.0));
        assert_ne!(rt.memory.read_u8(addr).unwrap(), 0);
    }
    assert_eq!(video(&mut rt, 0x4f01, 0, 0x4101, 0).ax(), 0x004f);
    assert_ne!(rt.memory.read_u8(buffer).unwrap() & 0x80, 0);
    let base = rt.memory.read_u32(PhysAddr(buffer.0 + 40)).unwrap();
    assert_eq!(server.clients[0].pages.entry(base), 0);
    assert_eq!(
        mapping(&mut rt, &mut server, 0x800, base + VIDEO_BYTES - 1, 2),
        Err(0x8003)
    );
    for addr in [base, base, base + 3] {
        mapping(&mut rt, &mut server, 0x800, addr, VIDEO_BYTES - 3).unwrap();
        assert_eq!(pair(rt.cpu.regs.bx(), rt.cpu.regs.cx()), addr);
    }
    assert_eq!(video(&mut rt, 0x4f02, 0x4101, 0, 0).ax(), 0x004f);
    assert_eq!(video(&mut rt, 0x4f05, 0, 0, 1).ax(), 0x034f);
    let generation = rt.devices.video.vga().generation();
    rt.memory
        .write(PhysAddr(base + 65534), &[1, 2, 3, 4])
        .unwrap();
    assert_eq!(rt.devices.video.vga().generation(), generation + 1);
    rt.memory
        .write(PhysAddr(base + 65534), &[1, 2, 3, 4])
        .unwrap();
    assert_eq!(rt.devices.video.vga().generation(), generation + 1);
    assert_eq!(video(&mut rt, 0x4f04, 0x500, 8, 1).ax(), 0x004f);
    assert_eq!(video(&mut rt, 0x4f02, 0x8101, 0, 0).ax(), 0x004f);
    assert_eq!(rt.memory.read_u16(PhysAddr(0xafffe)).unwrap(), 0x0201);
    assert_eq!(video(&mut rt, 0x4f05, 0, 0, 1).ax(), 0x004f);
    assert_eq!(rt.memory.read_u16(PhysAddr(0xa0000)).unwrap(), 0x0403);
    rt.memory.write_u16(PhysAddr(0xa0000), 0x1234).unwrap();
    assert_eq!(rt.memory.read_u16(PhysAddr(base + 65536)).unwrap(), 0x1234);
    assert_eq!(video(&mut rt, 0x4f04, 0x500, 8, 2).ax(), 0x004f);
    assert_eq!(video(&mut rt, 0x4f03, 0, 0, 0).bx(), 0x4101);
    for addr in [base, base, base + 3] {
        assert_eq!(server.clients[0].pages.entry(base) & FRAME, base);
        mapping(&mut rt, &mut server, 0x801, addr, 0).unwrap();
    }
    assert_eq!(server.clients[0].pages.entry(base), 0);
    assert_eq!(mapping(&mut rt, &mut server, 0x801, base, 0), Err(0x8025));
    rt.cpu.regs.ebx = 0;
    rt.cpu.regs.ecx = PAGE;
    rt.cpu.regs.edx = 0;
    request(&mut rt, &mut server, 0x504).unwrap();
    let linear = rt.cpu.regs.ebx;
    rt.cpu.regs.ebx = 0;
    rt.cpu.regs.ecx = 1;
    rt.cpu.regs.edx = base + 65536;
    request(&mut rt, &mut server, 0x508).unwrap();
    let p = server.clients[0]
        .pages
        .access_client(linear, false)
        .unwrap();
    assert_eq!(rt.memory.read_u16(p).unwrap(), 0x1234);
}

#[test]
fn scanline_queries_and_palette_round_trips_follow_the_current_mode() {
    let (mut rt, _server) = start();
    let buffer = PhysAddr(0x20100);
    assert_eq!(video(&mut rt, 0x4f02, 0x4111, 0, 0).ax(), 0x004f);
    assert_eq!(video(&mut rt, 0x4f08, 1, 0, 0).ax(), 0x034f);
    let set = video(&mut rt, 0x4f06, 2, 1281, 0);
    assert_eq!((set.ax(), set.bx(), set.cx()), (0x004f, 1282, 641));
    let max = video(&mut rt, 0x4f06, 3, 0, 0);
    assert_eq!(u32::from(max.bx()), (VIDEO_BYTES / 480) & !1);
    assert_eq!(video(&mut rt, 0x4f06, 2, 65535, 0).ax(), 0x024f);
    assert_eq!(video(&mut rt, 0x4f06, 1, 0, 0).bx(), 1282);
    assert_eq!(video(&mut rt, 0x4f02, 0x4101, 0, 0).ax(), 0x004f);
    rt.memory.write(buffer, &[0x41, 2, 3, 255]).unwrap();
    assert_eq!(video(&mut rt, 0x4f09, 0x80, 1, 255).ax(), 0x004f);
    assert_eq!(video(&mut rt, 0x4f09, 0, 2, 255).ax(), 0x014f);
    assert_eq!(video(&mut rt, 0x4f09, 2, 1, 255).ax(), 0x024f);
    assert_eq!(video(&mut rt, 0x4f09, 1, 1, 255).ax(), 0x004f);
    assert_eq!(rt.memory.read_u32(buffer).unwrap(), 0x00030201);
}

#[test]
fn guest_writes_rgb565_pixels_through_a_dpmi_physical_mapping() {
    let mut code = entry(false);
    code.extend_from_slice(&[
        0xbf, 0, 4, 0xb9, 0x11, 1, 0xb8, 1, 0x4f, 0xcd, 0x10, // VBE mode info
        0xbb, 0x11, 0x41, 0xb8, 2, 0x4f, 0xcd, 0x10, // 640x480 RGB565 linear
        0x8b, 0x1e, 0x2a, 4, 0x8b, 0x0e, 0x28, 4, // PhysBasePtr
        0xbe, 0x10, 0, 0x31, 0xff, 0xb8, 0, 8, 0xcd, 0x31, // map 1 MiB
        0x53, 0x51, 0xb9, 1, 0, 0x31, 0xc0, 0xcd, 0x31, // allocate descriptor
        0x89, 0xc3, 0x5a, 0x59, 0xb8, 7, 0, 0xcd, 0x31, // set base
        0x31, 0xc9, 0xba, 0xff, 0xff, 0xb8, 8, 0, 0xcd, 0x31, // 64 KiB
        0x8e, 0xc3, 0x26, 0xc7, 0x06, 0, 0, 0, 0xf8, // red
        0x26, 0xc7, 0x06, 2, 0, 0xe0, 7, // green
        0x8b, 0x1e, 0x2a, 4, 0x8b, 0x0e, 0x28, 4, 0xb8, 1, 8, 0xcd, 0x31, // unmap
        0xb8, 42, 0x4c, 0xcd, 0x21,
    ]);
    for engine in [ExecutionEngine::Jit, ExecutionEngine::Interpreter] {
        let (_, host, exit) = run_engine(&code, engine, 10000);
        assert_eq!(exit, 42);
        assert_eq!(
            host.calls,
            [
                (0x800, true),
                (0, true),
                (7, true),
                (8, true),
                (0x801, true)
            ]
        );
        assert_eq!(host.last_frame, Some((640, 480, [0xff0000, 0x00ff00])));
    }
}

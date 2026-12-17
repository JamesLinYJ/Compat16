use super::*;
use x86_cpu::managed_pages::{ACCESSED, DIRTY, PAGE, PRESENT, USER, WRITE};

fn block(rt: &mut Runtime, s: &mut Server, pages: u32, commit: bool) -> (u32, u32) {
    rt.cpu.regs.ebx = 0;
    rt.cpu.regs.ecx = pages * PAGE;
    rt.cpu.regs.edx = u32::from(commit);
    request(rt, s, 0x504).unwrap();
    (rt.cpu.regs.ebx, rt.cpu.regs.esi)
}

fn change(rt: &mut Runtime, s: &mut Server, handle: u32, offset: u32, attrs: &[u16]) -> Status<()> {
    let p = real_address(rt.dos.psp_segment(), 0x400);
    for (i, a) in attrs.iter().enumerate() {
        rt.memory
            .write_u16(PhysAddr(p.0 + 2 * i as u32), *a)
            .unwrap();
    }
    let r = &mut rt.cpu.regs;
    r.esi = handle;
    r.ebx = offset;
    r.ecx = attrs.len() as u32;
    r.es = r.ds;
    r.edx = 0x400;
    request(rt, s, 0x507)
}

#[test]
fn sparse_reservation_commits_zeros_and_reports_partial_attribute_failures() {
    let (mut rt, mut s) = start();
    let start = rt.memory.len();
    let (base, h) = block(&mut rt, &mut s, 8192, false);
    assert_eq!(start, rt.memory.len());
    assert_eq!(s.clients[0].pages.entry(base), 0);
    assert_eq!(change(&mut rt, &mut s, h, 0, &[9, 2, 9]), Err(0x8021));
    assert_eq!(rt.cpu.regs.ecx, 1);
    assert_eq!(s.clients[0].pages.entry(base + PAGE), 0);
    assert!(rt.memory.len() < base + 8192 * PAGE);
    rt.memory.write_u32(PhysAddr(base), 0x12345678).unwrap();
    change(&mut rt, &mut s, h, 0, &[0]).unwrap();
    assert_eq!(s.clients[0].pages.entry(base), 0);
    assert_eq!(change(&mut rt, &mut s, h, 0, &[3]), Err(0x8002));
    change(&mut rt, &mut s, h, 0, &[9]).unwrap();
    assert_eq!(rt.memory.read_u32(PhysAddr(base)).unwrap(), 0);
    assert_eq!(change(&mut rt, &mut s, h, 8192 * PAGE, &[9]), Err(0x8025));
    assert_eq!(rt.cpu.regs.ecx, 0);
}

#[test]
fn host_buffers_follow_dos_aliases_across_page_boundaries() {
    let (mut rt, mut s) = start();
    let (base, h) = block(&mut rt, &mut s, 2, true);
    let target = ((u32::from(rt.dos.psp_segment()) << 4) + PAGE).next_multiple_of(PAGE);
    let selector = s.clients[0]
        .ldt
        .allocate(
            &mut rt.memory,
            1,
            Use::Client,
            Descriptor::data(base, 2 * PAGE - 1, true),
        )
        .unwrap();
    rt.cpu.regs.ebx = PAGE;
    rt.cpu.regs.ecx = 1;
    rt.cpu.regs.edx = target;
    request(&mut rt, &mut s, 0x509).unwrap();
    rt.cpu.regs.es = selector;
    rt.cpu.regs.edi = PAGE - 4;
    request(&mut rt, &mut s, 0x401).unwrap();
    let c = &s.clients[0];
    let mut bytes = [0; 128];
    c.buffer(&rt.cpu.regs)
        .read(c, &rt.memory, &mut bytes)
        .unwrap();
    assert_eq!(&bytes[2..10], b"Compat16");
    assert_eq!(
        rt.memory.read_u16(PhysAddr(target)).unwrap(),
        u16::from_le_bytes(*b"mp")
    );
    assert_eq!(rt.memory.read_u16(PhysAddr(base + PAGE)).unwrap(), 0);
    for page in [base, base + PAGE] {
        assert_eq!(c.pages.entry(page) & (ACCESSED | DIRTY), ACCESSED | DIRTY);
    }
    change(&mut rt, &mut s, h, PAGE, &[3]).unwrap();
    assert_eq!(s.clients[0].pages.entry(base + PAGE) & WRITE, 0);
    rt.memory
        .write_u32(PhysAddr(base + PAGE - 4), 0xdeadcafe)
        .unwrap();
    rt.cpu.regs.es = selector;
    rt.cpu.regs.edi = PAGE - 4;
    assert_eq!(request(&mut rt, &mut s, 0x401), Err(0x8025));
    assert_eq!(
        rt.memory.read_u32(PhysAddr(base + PAGE - 4)).unwrap(),
        0xdeadcafe
    );
    change(&mut rt, &mut s, h, PAGE, &[9]).unwrap();
    assert!(s.clients[0].blocks.aliases.is_empty());
    assert_eq!(
        s.clients[0].pages.entry(base + PAGE),
        (base + PAGE) | PRESENT | USER | WRITE
    );
}

#[test]
fn simulated_call_rechecks_the_image_after_a_nested_mapping_change() {
    let (mut rt, mut s) = start();
    let (base, _) = block(&mut rt, &mut s, 1, true);
    let selector = s.clients[0]
        .ldt
        .allocate(
            &mut rt.memory,
            1,
            Use::Client,
            Descriptor::data(base, PAGE - 1, true),
        )
        .unwrap();
    rt.cpu.regs.es = selector;
    rt.cpu.regs.edi = 0;
    rt.cpu.regs.ecx = 0;
    rt.cpu.regs.ebx = 0x21;
    rt.cpu.regs.set_ax(0x300);
    let pm = rt.cpu.regs.clone();
    s.clients[0].simulate(&mut rt, &pm).unwrap();
    assert!(!s.clients[0].protected);
    // A callback has unmapped the original image. A new allocation now
    // uses the same frame, which the suspended call must not overwrite.
    s.clients[0].page(base, 0).unwrap();
    rt.memory.write_u32(PhysAddr(base), 0x01234567).unwrap();
    rt.cpu.regs.cs = ROM;
    rt.cpu.regs.eip = u32::from(REAL_RETURN);
    assert!(s.firmware(&mut rt).unwrap());
    assert!(rt.cpu.regs.carry());
    assert_eq!(rt.cpu.regs.ax(), 0x8025);
    assert_eq!(rt.memory.read_u32(PhysAddr(base)).unwrap(), 0x01234567);
}

#[test]
fn growing_a_sparse_block_copies_only_private_runs_and_keeps_aliases() {
    let (mut rt, mut s) = start();
    let (base, handle) = block(&mut rt, &mut s, 4, false);
    change(&mut rt, &mut s, handle, 0, &[9, 0, 9]).unwrap();
    rt.memory.write_u32(PhysAddr(base), 0xfeedbabe).unwrap();
    rt.memory
        .write_u32(PhysAddr(base + 2 * PAGE), 0x76543210)
        .unwrap();
    let r = &mut rt.cpu.regs;
    r.ebx = 3 * PAGE;
    r.edx = 0xa0000;
    r.ecx = 1;
    request(&mut rt, &mut s, 0x508).unwrap();
    let (barrier, _) = block(&mut rt, &mut s, 1, true);
    assert_eq!(base + 4 * PAGE, barrier);
    let r = &mut rt.cpu.regs;
    r.ecx = 8192 * PAGE;
    r.edx = 0;
    r.esi = handle;
    request(&mut rt, &mut s, 0x505).unwrap();
    let new = rt.cpu.regs.ebx;
    assert_ne!(base, new);
    assert!(rt.memory.len() < new + 8192 * PAGE);
    assert_eq!(rt.memory.read_u32(PhysAddr(new)).unwrap(), 0xfeedbabe);
    assert_eq!(
        rt.memory.read_u32(PhysAddr(new + 2 * PAGE)).unwrap(),
        0x76543210
    );
    let pages = &s.clients[0].pages;
    assert_eq!(pages.entry(new + PAGE), 0);
    assert_eq!(
        pages.entry(new + 3 * PAGE) & x86_cpu::managed_pages::FRAME,
        0xa0000
    );
    assert_eq!(pages.entry(new + 4 * PAGE), 0);
    for i in 0..4 {
        assert_eq!(pages.entry(base + i * PAGE), 0);
    }
    assert_eq!(change(&mut rt, &mut s, handle, 0, &[9]), Err(0x8023));
    assert_eq!(rt.cpu.regs.ecx, 0);
}

fn region(rt: &mut Runtime, s: &mut Server, ax: u16, base: u32, length: u32) -> Status<()> {
    let r = &mut rt.cpu.regs;
    r.set_bx((base >> 16) as u16);
    r.set_cx(base as u16);
    r.set_si((length >> 16) as u16);
    r.set_di(length as u16);
    request(rt, s, ax)
}

#[test]
fn discard_preserves_partial_pages_locks_and_memory_of_another_client() {
    let (mut rt, mut s) = start();
    let (base, _) = block(&mut rt, &mut s, 4, true);
    let sentinel = 0x12345678;
    for offset in [0, PAGE, 2 * PAGE, 3 * PAGE] {
        rt.memory
            .write_u32(PhysAddr(base + offset), sentinel)
            .unwrap();
    }
    region(&mut rt, &mut s, 0x600, base + 2 * PAGE + 1, 1).unwrap();
    region(&mut rt, &mut s, 0x703, base + 1, 4 * PAGE - 2).unwrap();
    for (i, expected) in [sentinel, 0, sentinel, sentinel].into_iter().enumerate() {
        assert_eq!(
            rt.memory
                .read_u32(PhysAddr(base + i as u32 * PAGE))
                .unwrap(),
            expected
        );
    }
    // A resident provider can make its pages visible to another client.
    let entry = s.clients[0].pages.entry(base);
    start_client(&mut rt, &mut s);
    s.clients[1].page(base, entry).unwrap();
    region(&mut rt, &mut s, 0x703, base, PAGE).unwrap();
    assert_eq!(rt.memory.read_u32(PhysAddr(base)).unwrap(), sentinel);
}

#[test]
fn physical_device_mapping_rejects_ordinary_ram_and_uncommitted_addresses() {
    let (mut rt, mut s) = start();
    let (ram, _) = block(&mut rt, &mut s, 1, true);
    let (reserved, _) = block(&mut rt, &mut s, 1, false);
    assert_eq!(region(&mut rt, &mut s, 0x800, 0xa0000, PAGE), Err(0x8021));
    for addr in [0x100000, ram, reserved, 0xfffff001] {
        assert_eq!(region(&mut rt, &mut s, 0x800, addr, PAGE), Err(0x8003));
        assert_eq!(region(&mut rt, &mut s, 0x801, addr, 0), Err(0x8025));
    }
}

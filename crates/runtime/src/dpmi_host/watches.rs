//! DPMI handles are the four virtual DR6 bits. The CPU implements execution
//! breakpoints, data traps, restart flags and REP boundaries.
use super::*;

#[derive(Default)]
pub(super) struct Watches {
    addresses: [u32; 4],
    control: u32,
    encountered: u32,
}

impl Watches {
    pub(super) fn install(&self, cpu: &mut Cpu) {
        cpu.install_debug_registers(self.addresses, self.control);
    }

    pub(super) fn trap(&mut self, cpu: &mut Cpu) -> u32 {
        let dr6 = cpu.take_debug_status();
        let mut hits = 0;
        for i in 0..4 {
            if self.control & (1 << (i * 2)) != 0 {
                hits |= dr6 & (1 << i);
            }
        }
        self.encountered |= hits;
        hits | ((dr6 & (1 << 14)) << 1)
    }
}

impl Client {
    pub(super) fn watch(&mut self, r: &mut Registers, cpu: &mut Cpu) -> Status<()> {
        use x86_cpu::managed_pages::{PRESENT, USER};
        let w = &mut self.watches;
        if r.ax() == 0xb00 {
            let addr = pair(r.bx(), r.cx());
            let len = u32::from(r.dl());
            if !matches!(len, 1 | 2 | 4) || r.dh() > 2 || (r.dh() == 0 && len != 1) {
                return Err(0x8021);
            }
            if !addr.is_multiple_of(len)
                || self.pages.entry(addr) & (PRESENT | USER) != PRESENT | USER
            {
                return Err(0x8025);
            }
            let i = (0..4usize)
                .find(|i| w.control & (1 << (2 * i)) == 0)
                .ok_or(0x8016u16)?;
            let ty = match r.dh() {
                0 => 0,
                1 => 1,
                _ => 3,
            };
            w.addresses[i] = addr;
            w.control |= (1 << (i * 2)) | ((ty | ((len - 1) << 2)) << (16 + i * 4));
            r.set_bx(i as u16);
            w.install(cpu);
            return Ok(());
        }
        let i = usize::from(r.bx());
        if i >= 4 || w.control & (1 << (i * 2)) == 0 {
            return Err(0x8023);
        }
        match r.ax() {
            0xb01 => {
                w.control &= !((1 << (2 * i)) | (15 << (16 + 4 * i)));
                w.encountered &= !(1 << i);
                w.addresses[i] = 0;
                w.install(cpu);
            }
            0xb02 => r.set_ax(((w.encountered >> i) & 1) as u16),
            0xb03 => w.encountered &= !(1 << i),
            _ => return Err(0x8001),
        }
        Ok(())
    }
}

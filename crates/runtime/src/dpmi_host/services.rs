//! INT 31h dispatch. DOS, linear and selector addresses remain distinct.
use super::*;
use dos_kernel::DosAction;

impl Client {
    pub(super) fn service(
        &mut self,
        rt: &mut Runtime,
        host: &mut impl RuntimeHost,
        pool: &mut DpmiMemory,
        counters: &mut Counters,
    ) -> Status<()> {
        let mut r = rt.cpu.regs.clone();
        let ax = r.ax();
        let result = match ax {
            0..=0x000f => self.descriptor_call(&mut r, &mut rt.memory),
            0x0100..=0x0102 => self.dos_block(rt, host, &mut r),
            0x0200..=0x0205 | 0x0210..=0x0213 => self.vector_call(&mut r, &mut rt.memory),
            0x0300..=0x0302 => {
                self.simulate(rt, &r)?;
                counters.real_calls += 1;
                return Ok(());
            }
            0x0303..=0x0306 => self.bridge_call(&mut r, &rt.memory),
            0x0400 => {
                r.set_ax(VERSION);
                r.set_bx(3);
                r.set_cl(4);
                let (master, slave) = rt.ports.pic().vector_bases();
                r.set_dx(u16::from_be_bytes([master, slave]));
                Ok(())
            }
            0x0401 => {
                let mut info = [0u8; 128];
                info[0] = 1;
                info[2..10].copy_from_slice(b"Compat16");
                self.buffer(&r).write(self, &mut rt.memory, &info)?;
                r.set_ax(0x7d);
                r.set_cx(0);
                r.set_dx(0);
                Ok(())
            }
            0x0500..=0x050b | 0x0600..=0x0604 | 0x0702..=0x0703 | 0x0800..=0x0801 => {
                self.memory_call(&mut r, pool, rt)
            }
            0x0900..=0x0902 => {
                r.set_al(u8::from(r.eflags & IF != 0));
                if ax == 0x0900 {
                    r.eflags &= !IF;
                }
                if ax == 0x0901 {
                    r.eflags |= IF;
                }
                Ok(())
            }
            0x0b00..=0x0b03 => self.watch(&mut r, &mut rt.cpu),
            0x0e00 => {
                r.set_ax(0x44 | self.fpu);
                Ok(())
            }
            0x0e01 => {
                self.fpu = r.bx() & 3;
                Ok(())
            }
            _ => Err(0x8001),
        };
        if matches!(ax, 1 | 7..=9 | 0xc | 0xf | 0x101 | 0x102 | 0x505 | 0xe01) {
            self.enter_protected(&mut rt.cpu, r)?;
        } else {
            rt.cpu.regs = r;
        }
        result
    }

    fn clear_selector(regs: &mut Registers, sel: u16) {
        for reg in [&mut regs.ds, &mut regs.es, &mut regs.fs, &mut regs.gs] {
            if *reg & !3 == sel & !3 {
                *reg = 0;
            }
        }
    }

    fn set_descriptor(
        &mut self,
        regs: &mut Registers,
        ram: &mut Memory,
        sel: u16,
        d: Descriptor,
    ) -> Status<()> {
        if (regs.cs & !3 == sel & !3 && (!d.executable() || !d.present() || regs.eip > d.limit))
            || (regs.ss & !3 == sel & !3 && (!d.writable() || !d.present()))
        {
            return Err(0x8021);
        }
        self.ldt.change(ram, sel, Use::Client, d)?;
        if !d.present() {
            Self::clear_selector(regs, sel);
        }
        Ok(())
    }

    fn descriptor_call(&mut self, r: &mut Registers, ram: &mut Memory) -> Status<()> {
        let sel = r.bx();
        let empty = Descriptor::data(0, 0, false);
        match r.ax() {
            0 => r.set_ax(self.ldt.allocate(ram, r.cx(), Use::Client, empty)?),
            1 => {
                if [r.cs, r.ss].iter().any(|s| s & !3 == sel & !3) {
                    return Err(0x8022);
                }
                self.ldt.release(ram, sel, Use::Client)?;
                Self::clear_selector(r, sel);
            }
            2 => r.set_ax(self.ldt.segment(ram, sel)?),
            3 => r.set_ax(8),
            6 => set_pair(r, self.ldt.get(sel)?.base),
            7..=9 => {
                let mut d = self.ldt.client(sel)?;
                match r.ax() {
                    7 => d.base = pair(r.cx(), r.dx()),
                    8 => d = d.with_limit(pair(r.cx(), r.dx()))?,
                    _ => d = d.with_rights(r.cx())?,
                }
                self.set_descriptor(r, ram, sel, d)?;
            }
            0x0a => {
                let d = self.ldt.get(sel)?;
                let alias = Descriptor { access: 0xf2, ..d };
                r.set_ax(self.ldt.allocate(ram, 1, Use::Client, alias)?);
            }
            0x0b => {
                let d = self.ldt.get(sel)?;
                self.buffer(r).write(self, ram, &d.bytes())?;
            }
            0x0c => {
                let mut bytes = [0u8; 8];
                self.buffer(r).read(self, ram, &mut bytes)?;
                self.set_descriptor(r, ram, sel, Descriptor::from_bytes(bytes)?)?;
            }
            0x0d => self.ldt.specific(ram, sel, Use::Client, empty)?,
            0x0e | 0x0f => {
                let write = r.ax() == 0x0e;
                let origin = self.buffer(r);
                let n = r.cx();
                for i in 0..n {
                    r.set_cx(i);
                    let item = origin.advance(10 * u32::from(i))?;
                    let mut selector = [0; 2];
                    item.read(self, ram, &mut selector)?;
                    let s = u16::from_le_bytes(selector);
                    let address = item.advance(2)?;
                    if write {
                        address.write(self, ram, &self.ldt.get(s)?.bytes())?;
                    } else {
                        let mut bytes = [0; 8];
                        address.read(self, ram, &mut bytes)?;
                        self.set_descriptor(r, ram, s, Descriptor::from_bytes(bytes)?)?;
                    }
                }
                r.set_cx(n);
            }
            _ => return Err(0x8001),
        }
        Ok(())
    }

    fn dos_block(
        &mut self,
        rt: &mut Runtime,
        host: &mut impl RuntimeHost,
        r: &mut Registers,
    ) -> Status<()> {
        let call = r.ax();
        let paragraphs = r.bx();
        let count = if call == 0x101 {
            0
        } else if self.wide {
            1
        } else {
            paragraphs.div_ceil(0x1000).max(1)
        };
        let mut sel = Descriptors::canonical(r.dx());
        let (mut segment, prior) = if call == 0x100 {
            sel = self.ldt.allocate(
                &mut rt.memory,
                count,
                Use::Dos,
                Descriptor::data(0, 0, false),
            )?;
            (0, 0)
        } else {
            *self.dos.get(&sel).ok_or(0x8022u16)?
        };
        if call == 0x102 && count > prior {
            let next = sel.checked_add(prior * 8).ok_or(0x8011u16)?;
            if !self.ldt.available(next, count - prior) {
                return Err(0x8011);
            }
        }
        let mut dos = Registers {
            es: segment,
            ..Default::default()
        };
        dos.set_ah(0x48 + (call - 0x100) as u8);
        dos.set_bx(paragraphs);
        let result = rt.dos.interrupt(0x21, &mut dos, &mut rt.memory.bus(), host);
        if !matches!(result, Ok(DosAction::Continue)) || dos.carry() {
            if prior == 0 {
                for i in 0..count {
                    self.ldt.release(&mut rt.memory, sel + i * 8, Use::Dos)?;
                }
            }
            if call != 0x101 {
                r.set_bx(dos.bx());
            }
            return Err(if dos.carry() { dos.ax() } else { 7 });
        }
        if call == 0x100 {
            segment = dos.ax();
            r.set_ax(segment);
            r.set_dx(sel);
        }
        let bytes = u32::from(paragraphs) * 16;
        for i in 0..count {
            let off = u32::from(i) * 65536;
            let size = if i == 0 {
                bytes
            } else {
                (bytes - off).min(65536)
            };
            let d = Descriptor::data(
                (u32::from(segment) << 4) + off,
                size.saturating_sub(1),
                self.wide,
            );
            if i >= prior && call == 0x102 {
                self.ldt
                    .specific(&mut rt.memory, sel + i * 8, Use::Dos, d)?;
            } else {
                self.ldt.change(&mut rt.memory, sel + i * 8, Use::Dos, d)?;
            }
        }
        for i in count..prior {
            self.ldt.release(&mut rt.memory, sel + i * 8, Use::Dos)?;
            Self::clear_selector(r, sel + i * 8);
        }
        if count == 0 {
            self.dos.remove(&sel);
        } else {
            self.dos.insert(sel, (segment, count));
        }
        Ok(())
    }
}

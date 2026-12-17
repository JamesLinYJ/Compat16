//! Suspended calls use guest stacks and resume in the main execution loop.
//! This keeps nested callbacks, DOS EXEC and IRQ delivery on the same clock.
use super::vectors::Handler;
use super::*;

const IMAGE_BYTES: usize = 50;
const STACK_MIN: usize = 1024;

pub(super) struct RealFrame {
    pm: Registers,
    kind: Return,
    stack_bytes: usize,
}

enum Return {
    Simulation {
        image: Pointer,
        original: [u8; IMAGE_BYTES],
    },
    Reflection {
        hardware: bool,
    },
}

#[derive(Clone, Copy)]
pub(super) struct Callback {
    target: Pointer,
    image: Pointer,
}

fn decode(bytes: &[u8; IMAGE_BYTES]) -> Registers {
    let d = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
    let w = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
    Registers {
        edi: d(0),
        esi: d(4),
        ebp: d(8),
        ebx: d(16),
        edx: d(20),
        ecx: d(24),
        eax: d(28),
        eflags: u32::from(w(32)) | 2,
        es: w(34),
        ds: w(36),
        fs: w(38),
        gs: w(40),
        eip: u32::from(w(42)),
        cs: w(44),
        esp: u32::from(w(46)),
        ss: w(48),
    }
}

fn encode(r: &Registers, bytes: &mut [u8; IMAGE_BYTES], include_return: bool) {
    for (i, v) in [r.edi, r.esi, r.ebp, 0, r.ebx, r.edx, r.ecx, r.eax]
        .into_iter()
        .enumerate()
    {
        if i != 3 {
            bytes[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes());
        }
    }
    let words = [
        r.eflags as u16,
        r.es,
        r.ds,
        r.fs,
        r.gs,
        r.ip(),
        r.cs,
        r.sp(),
        r.ss,
    ];
    for (dst, w) in bytes[32..]
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(words)
        .take(if include_return { 9 } else { 5 })
    {
        dst.copy_from_slice(&w.to_le_bytes());
    }
}

fn vector(ram: &Memory, number: u8, r: &mut Registers) -> Status<()> {
    let p = ram
        .read_u32(PhysAddr(u32::from(number) * 4))
        .map_err(|_| 0x8021u16)?;
    if p == 0 {
        return Err(0x8021);
    }
    r.cs = (p >> 16) as u16;
    r.eip = p & 0xffff;
    Ok(())
}

impl Client {
    pub(super) fn simulate(&mut self, rt: &mut Runtime, r: &Registers) -> Status<()> {
        if r.bh() != 0 {
            return Err(0x8021);
        }
        let image = self.buffer(r);
        let mut original = [0; IMAGE_BYTES];
        image.check_write(self, &rt.memory, IMAGE_BYTES)?;
        image.read(self, &rt.memory, &mut original)?;
        let mut real = decode(&original);
        if r.ax() == 0x300 {
            vector(&rt.memory, r.bl(), &mut real)?;
        }
        self.begin_real_call(
            rt,
            real,
            Return::Simulation { image, original },
            r.ax() != 0x301,
            r.cx(),
        )
    }

    pub(super) fn reflect(&mut self, rt: &mut Runtime, number: u8, hardware: bool) -> Machine<()> {
        let mut r = rt.cpu.regs.clone();
        vector(&rt.memory, number, &mut r)
            .map_err(|_| fault(format!("DPMI unassigned real interrupt {number:02X}h")))?;
        let paragraph = |sel| {
            self.ldt
                .get(sel)
                .ok()
                .filter(|d| d.base & !0xffff0 == 0)
                .map_or(0, |d| (d.base >> 4) as u16)
        };
        r.ds = paragraph(r.ds);
        r.es = paragraph(r.es);
        r.fs = paragraph(r.fs);
        r.gs = paragraph(r.gs);
        r.ss = 0;
        r.esp = 0;
        self.begin_real_call(rt, r, Return::Reflection { hardware }, true, 0)
            .map_err(|code| {
                fault(format!(
                    "DPMI reflect INT {number:02X}h failed ({code:04X})"
                ))
            })
    }

    fn begin_real_call(
        &mut self,
        rt: &mut Runtime,
        mut real: Registers,
        kind: Return,
        iret: bool,
        words: u16,
    ) -> Status<()> {
        let pm = rt.cpu.regs.clone();
        let n = usize::from(words) * 2;
        let header = if iret { 6 } else { 4 };
        let bytes = header + n;
        if bytes > 65536 || self.real_frames.len() >= 32 {
            return Err(0x8012);
        }
        self.real_frames.try_reserve(1).map_err(|_| 0x8012u16)?;
        let mut stack_bytes = 0;
        if real.ss == 0 && real.sp() == 0 {
            let used = self
                .real_frames
                .iter()
                .map(|f| f.stack_bytes)
                .sum::<usize>();
            stack_bytes = (bytes + STACK_MIN).next_multiple_of(16);
            if stack_bytes + used > REAL_STACK_BYTES as usize {
                return Err(0x8012);
            }
            real.ss = self.real_stack;
            real.esp = REAL_STACK_BYTES - used as u32;
        }
        let sp = real.sp().wrapping_sub(bytes as u16);
        let mut scratch = [0u8; 6];
        let mut params = Vec::new();
        let args = if n == 0 {
            &mut scratch[..header]
        } else {
            let ss = self.ldt.get(pm.ss)?;
            let source = Pointer::new(pm.ss, word(ss.wide(), pm.esp));
            params.try_reserve_exact(bytes).map_err(|_| 0x8012u16)?;
            params.resize(bytes, 0);
            source.read(self, &rt.memory, &mut params[header..])?;
            &mut params[..]
        };
        args[..2].copy_from_slice(&REAL_RETURN.to_le_bytes());
        args[2..4].copy_from_slice(&ROM.to_le_bytes());
        if iret {
            args[4..6].copy_from_slice(&(real.eflags as u16).to_le_bytes());
            real.eflags &= !(TF | IF);
        }
        let first = bytes.min(65536 - usize::from(sp));
        let mut bus = rt.memory.bus();
        let low = real_address(real.ss, sp);
        let wrap = real_address(real.ss, 0);
        bus.validate_write(low, first).map_err(|_| 0x8012u16)?;
        if first < bytes {
            bus.validate_write(wrap, bytes - first)
                .map_err(|_| 0x8012u16)?;
        }
        bus.write(low, &args[..first]).map_err(|_| 0x8012u16)?;
        if first < bytes {
            bus.write(wrap, &args[first..]).map_err(|_| 0x8012u16)?;
        }
        real.esp = u32::from(sp);
        self.enter_real(&mut rt.cpu, real)?;
        self.real_frames.push(RealFrame {
            pm,
            kind,
            stack_bytes,
        });
        Ok(())
    }

    fn real_return(&mut self, rt: &mut Runtime, counters: &mut Counters) -> Machine<()> {
        let RealFrame { mut pm, kind, .. } = self
            .real_frames
            .pop()
            .ok_or_else(|| fault("unmatched DPMI real-mode return"))?;
        let r = &rt.cpu.regs;
        match kind {
            Return::Simulation {
                image,
                mut original,
            } => {
                encode(r, &mut original, false);
                // A nested protected callback can change or revoke the
                // mapping. Never store through a cached physical address.
                match image.write(self, &mut rt.memory, &original) {
                    Ok(()) => pm.set_carry(false),
                    Err(code) => {
                        counters.failures += 1;
                        pm.set_ax(code);
                        pm.set_carry(true);
                    }
                }
            }
            Return::Reflection { hardware } => {
                if !hardware {
                    pm.eax = r.eax;
                    pm.ebx = r.ebx;
                    pm.ecx = r.ecx;
                    pm.edx = r.edx;
                    pm.esi = r.esi;
                    pm.edi = r.edi;
                    pm.ebp = r.ebp;
                    const STATUS: u32 = 0x8d5;
                    pm.eflags = (pm.eflags & !STATUS) | (r.eflags & STATUS);
                }
            }
        }
        self.enter_protected(&mut rt.cpu, pm)
            .map_err(|_| fault("invalid DPMI protected return context"))
    }

    pub(super) fn bridge_call(&mut self, r: &mut Registers, ram: &Memory) -> Status<()> {
        match r.ax() {
            0x0303 => {
                let target = self.op_pointer(r.ds, r.esi)?;
                self.buffer(r).check_write(self, ram, IMAGE_BYTES)?;
                let cb = Callback {
                    target,
                    image: self.buffer(r),
                };
                let slot = self
                    .callbacks
                    .iter()
                    .position(Option::is_none)
                    .unwrap_or(self.callbacks.len());
                if slot >= CALLBACK_SLOTS {
                    return Err(0x8015);
                }
                if slot == self.callbacks.len() {
                    self.callbacks.try_reserve(1).map_err(|_| 0x8015u16)?;
                    self.callbacks.push(None);
                }
                self.callbacks[slot] = Some(cb);
                r.set_cx(ROM);
                r.set_dx(self.callback_base + slot as u16);
            }
            0x0304 => {
                let offset = r.dx().wrapping_sub(self.callback_base);
                if r.cx() != ROM {
                    return Err(0x8024);
                }
                self.callbacks
                    .get_mut(usize::from(offset))
                    .and_then(Option::take)
                    .ok_or(0x8024u16)?;
            }
            0x0305 | 0x0306 => {
                // No private save buffer. Transitions already preserve the suspended frames.
                let stub = if r.ax() == 0x305 {
                    r.set_ax(0);
                    SAVE
                } else {
                    RAW
                };
                r.set_bx(ROM);
                r.set_cx(stub);
                r.set_si(self.code_gate);
                put(self.wide, &mut r.edi, u32::from(stub));
            }
            _ => return Err(0x8001),
        }
        Ok(())
    }

    fn callback(&mut self, rt: &mut Runtime, cb: Callback) -> Status<()> {
        let real = &rt.cpu.regs;
        let mut bytes = [0; IMAGE_BYTES];
        encode(real, &mut bytes, true);
        cb.image.write(self, &mut rt.memory, &bytes)?;
        let ss = self.ldt.allocate(
            &mut rt.memory,
            1,
            Use::Host,
            Descriptor::data(u32::from(real.ss) << 4, 0xffff, false),
        )?;
        let regs = Registers {
            ds: ss,
            esi: u32::from(real.sp()),
            es: cb.image.selector,
            edi: cb.image.offset,
            eflags: 2 | IOPL,
            ..Default::default()
        };
        let result = self.invoke_locked(
            rt,
            cb.target,
            regs,
            Handler::Callback { ss },
            CALLBACK_RETURN,
        );
        if result.is_err() {
            self.ldt.release(&mut rt.memory, ss, Use::Host)?;
        }
        result
    }

    pub(super) fn callback_return(&mut self, rt: &mut Runtime, ss: u16) -> Machine<()> {
        let mut bytes = [0; IMAGE_BYTES];
        self.buffer(&rt.cpu.regs)
            .read(self, &rt.memory, &mut bytes)
            .map_err(|_| fault("invalid DPMI callback result pointer"))?;
        self.ldt
            .release(&mut rt.memory, ss, Use::Host)
            .map_err(|_| fault("invalid DPMI callback stack selector"))?;
        self.enter_real(&mut rt.cpu, decode(&bytes))
            .map_err(|_| fault("invalid DPMI callback return"))
    }

    pub(super) fn real_gate(&mut self, rt: &mut Runtime, counters: &mut Counters) -> Machine<bool> {
        match rt.cpu.regs.ip() {
            REAL_RETURN => self.real_return(rt, counters)?,
            RAW => self.raw_switch(&mut rt.cpu)?,
            ip if (CALLBACK_BASE..VECTOR_BASE).contains(&ip) => {
                let cb = self
                    .callbacks
                    .get(usize::from(ip.wrapping_sub(self.callback_base)))
                    .copied()
                    .flatten()
                    .ok_or_else(|| fault("unallocated DPMI callback"))?;
                self.callback(rt, cb)
                    .map_err(|code| fault(format!("DPMI callback failed ({code:04X})")))?;
                counters.callbacks += 1;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

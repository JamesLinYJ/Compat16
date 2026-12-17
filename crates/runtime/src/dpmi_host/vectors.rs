//! Per-client chains. Calls into guest handlers always return through a guest
//! IRET or RETF. A client can keep the old gate and jump to it to chain.
use super::*;

pub(super) enum Handler {
    Resident,
    Interrupt {
        interrupted: Registers,
        real: bool,
        vector: u8,
    },
    Exception {
        event: CpuEventObservation,
        sp: u32,
        real: bool,
    },
    Callback {
        ss: u16,
    },
}

pub(super) fn frame(wide: bool, dst: &mut [u8], values: &[u32]) -> usize {
    let stride = if wide { 4 } else { 2 };
    for (bytes, v) in dst.chunks_exact_mut(stride).zip(values) {
        bytes.copy_from_slice(&v.to_le_bytes()[..stride]);
    }
    values.len() * stride
}

fn field(bytes: &[u8], wide: bool, index: usize) -> u32 {
    if wide {
        u32::from_le_bytes(bytes[index * 4..index * 4 + 4].try_into().unwrap())
    } else {
        u32::from(u16::from_le_bytes(
            bytes[index * 2..index * 2 + 2].try_into().unwrap(),
        ))
    }
}

impl Client {
    pub(super) fn vector_call(&mut self, r: &mut Registers, ram: &mut Memory) -> Status<()> {
        let number = usize::from(r.bl());
        let ax = r.ax();
        if ax == 0x200 || ax == 0x201 {
            let entry = PhysAddr(number as u32 * 4);
            if ax == 0x200 {
                set_pair(r, ram.read_u32(entry).map_err(|_| 0x8021u16)?);
            } else {
                ram.write_u32(entry, pair(r.cx(), r.dx()))
                    .map_err(|_| 0x8021u16)?;
            }
            return Ok(());
        }
        let is_int = matches!(ax, 0x204 | 0x205);
        let real = matches!(ax, 0x211 | 0x213);
        if !is_int && number >= 32 {
            return Err(0x8021);
        }
        let default = Pointer {
            selector: self.code_gate,
            offset: u32::from(if is_int { VECTOR_BASE } else { EXCEPTION_BASE })
                + 4 * number as u32,
        };
        let get = matches!(ax, 0x202 | 0x204 | 0x210 | 0x211);
        let value = if get {
            None
        } else {
            let p = self.op_pointer(r.cx(), r.edx)?;
            (p != default).then_some(p)
        };
        let slot = if is_int {
            &mut self.vectors[number]
        } else if real {
            &mut self.real_exceptions[number]
        } else {
            &mut self.exceptions[number]
        };
        if get {
            let p = slot.unwrap_or(default);
            r.set_cx(p.selector);
            put(self.wide, &mut r.edx, p.offset);
        } else {
            *slot = value;
        }
        Ok(())
    }

    pub(super) fn locked_top(&mut self) -> Status<u32> {
        if self.handlers.len() >= 16 {
            return Err(0x8012);
        }
        self.handlers.try_reserve(1).map_err(|_| 0x8012u16)?;
        Ok(0xfff0 - 4096 * self.handlers.len() as u32)
    }

    pub(super) fn dispatch(
        &mut self,
        rt: &mut Runtime,
        target: Pointer,
        mut r: Registers,
        bytes: &[u8],
    ) -> Status<()> {
        let desc = self.ldt.get(r.ss)?;
        let sp = word(desc.wide(), r.esp.wrapping_sub(bytes.len() as u32));
        Pointer::new(r.ss, sp).write(self, &mut rt.memory, bytes)?;
        put(desc.wide(), &mut r.esp, sp);
        r.cs = target.selector;
        r.eip = target.offset;
        self.enter_protected(&mut rt.cpu, r)
    }

    pub(super) fn invoke_locked(
        &mut self,
        rt: &mut Runtime,
        target: Pointer,
        mut r: Registers,
        handler: Handler,
        gate: u16,
    ) -> Status<()> {
        r.ss = self.stack;
        r.esp = self.locked_top()?;
        let mut bytes = [0; 12];
        let len = frame(
            self.wide,
            &mut bytes,
            &[u32::from(gate), u32::from(self.code_gate), r.eflags],
        );
        r.eflags &= !(IF | TF);
        self.dispatch(rt, target, r, &bytes[..len])?;
        self.handlers.push(handler);
        Ok(())
    }

    pub(super) fn interrupt(
        &mut self,
        rt: &mut Runtime,
        number: u8,
        hardware: bool,
    ) -> Machine<()> {
        let Some(target) = self.vectors[usize::from(number)] else {
            return self.reflect(rt, number, hardware);
        };
        let mut r = rt.cpu.regs.clone();
        let result = if hardware || !self.protected {
            let handler = Handler::Interrupt {
                interrupted: r.clone(),
                real: !self.protected,
                vector: number,
            };
            if !self.protected {
                r.es = 0;
                r.ds = 0;
                r.fs = 0;
                r.gs = 0;
            }
            self.invoke_locked(rt, target, r, handler, HANDLER_RETURN)
        } else {
            let mut bytes = [0; 12];
            let len = frame(self.wide, &mut bytes, &[r.eip, u32::from(r.cs), r.eflags]);
            if number <= 7 {
                r.eflags &= !(IF | TF);
            }
            self.dispatch(rt, target, r, &bytes[..len])
        };
        result.map_err(|code| {
            fault(format!(
                "DPMI INT {number:02X}h handler failed ({code:04X})"
            ))
        })
    }

    pub(super) fn exception(
        &mut self,
        rt: &mut Runtime,
        mut event: CpuEventObservation,
    ) -> Machine<()> {
        let real = !self.protected;
        if event.vector == 1 {
            event.error_code = Some(self.watches.trap(&mut rt.cpu));
        }
        let handlers = if real {
            &self.real_exceptions
        } else {
            &self.exceptions
        };
        let Some(target) = handlers.get(usize::from(event.vector)).copied().flatten() else {
            return self.default_exception(rt, event);
        };
        let mut r = rt.cpu.regs.clone();
        let mut bytes = [0u8; 0x58];
        let base = [
            u32::from(EXCEPTION_RETURN),
            u32::from(self.code_gate),
            event.error_code.unwrap_or(0),
            event.saved_ip,
            u32::from(event.saved_cs),
            event.saved_flags,
            r.esp,
            u32::from(r.ss),
        ];
        frame(self.wide, &mut bytes, &base);
        let mut expanded = [0u32; 14];
        expanded[..8].copy_from_slice(&base);
        if event.vector == 14 {
            expanded[12] = rt.cpu.page_fault_address();
            expanded[13] = self.pages.entry(expanded[12]) & 0xff;
        }
        if !self.wide {
            expanded[0] = pair(self.code_gate, EXCEPTION_RETURN);
            expanded[1] = 0;
        }
        if real {
            expanded[5] |= 1 << 17;
        }
        expanded[8..12].copy_from_slice(&[
            u32::from(r.es),
            u32::from(r.ds),
            u32::from(r.fs),
            u32::from(r.gs),
        ]);
        frame(true, &mut bytes[32..], &expanded);
        r.ss = self.stack;
        r.esp = self
            .locked_top()
            .map_err(|_| fault("DPMI locked exception stack exhausted"))?;
        let sp = r.esp - bytes.len() as u32;
        r.eflags &= !(IF | TF);
        if real {
            r.ds = 0;
            r.es = 0;
            r.fs = 0;
            r.gs = 0;
        }
        self.dispatch(rt, target, r, &bytes)
            .map_err(|_| fault("invalid DPMI exception handler"))?;
        self.handlers.push(Handler::Exception { event, sp, real });
        Ok(())
    }

    fn default_exception(&mut self, rt: &mut Runtime, event: CpuEventObservation) -> Machine<()> {
        if self.protected && matches!(event.vector, 0..=5 | 7) {
            return self.reflect(rt, event.vector, false);
        }
        Err(fault(format!(
            "DPMI unhandled exception {:02X}h {:?} error {:?} at {:04X}:{:08X} {:?}",
            event.vector,
            event.source,
            event.error_code,
            event.saved_cs,
            event.saved_ip,
            rt.cpu.regs
        )))
    }

    fn resume_exception(&mut self, rt: &mut Runtime, chain: bool) -> Machine<()> {
        let Some(Handler::Exception { event, sp, real }) = self.handlers.pop() else {
            return Err(fault("unmatched DPMI exception return"));
        };
        let mut r = rt.cpu.regs.clone();
        let ret = if self.wide { 8 } else { 4 };
        let expanded = chain || word(self.wide, r.esp) == sp + 32 + ret;
        if r.ss != self.stack || (!expanded && (real || word(self.wide, r.esp) != sp + ret)) {
            return Err(fault("invalid DPMI exception stack frame"));
        }
        let mut bytes = [0; 0x58];
        Pointer::new(self.stack, sp)
            .read(self, &rt.memory, &mut bytes)
            .map_err(|_| fault("invalid DPMI exception stack"))?;
        let view = if expanded { &bytes[32..] } else { &bytes[..32] };
        let get = |n| field(view, expanded || self.wide, n);
        r.eip = get(3);
        r.cs = get(4) as u16;
        put(expanded || self.wide, &mut r.eflags, get(5));
        r.esp = get(6);
        r.ss = get(7) as u16;
        if expanded {
            r.es = get(8) as u16;
            r.ds = get(9) as u16;
            r.fs = get(10) as u16;
            r.gs = get(11) as u16;
        }
        let result = if real {
            self.enter_real(&mut rt.cpu, r)
        } else {
            self.enter_protected(&mut rt.cpu, r)
        };
        result.map_err(|_| fault("invalid DPMI exception continuation"))?;
        if chain {
            self.default_exception(rt, event)?;
        }
        Ok(())
    }

    pub(super) fn protected_gate(&mut self, rt: &mut Runtime) -> Machine<bool> {
        if rt.cpu.regs.eip > 0xffff {
            return Err(fault("DPMI gate outside ROM"));
        }
        match rt.cpu.regs.ip() {
            RAW => self.raw_switch(&mut rt.cpu)?,
            HANDLER_RETURN => {
                let Some(Handler::Interrupt {
                    mut interrupted,
                    real,
                    vector,
                }) = self.handlers.pop()
                else {
                    return Err(fault("unmatched DPMI interrupt return"));
                };
                let result = if real {
                    // DOS consumes the critical-error response from AL even
                    // though the mode transition restores the saved context.
                    if vector == 0x24 {
                        interrupted.set_al(rt.cpu.regs.al());
                    }
                    self.enter_real(&mut rt.cpu, interrupted)
                } else {
                    self.enter_protected(&mut rt.cpu, interrupted)
                };
                result.map_err(|_| fault("invalid DPMI interrupt continuation"))?;
            }
            CALLBACK_RETURN => {
                let Some(Handler::Callback { ss }) = self.handlers.pop() else {
                    return Err(fault("unmatched DPMI callback return"));
                };
                self.callback_return(rt, ss)?;
            }
            RESIDENT_RETURN => self.provider_return(rt)?,
            EXCEPTION_RETURN => self.resume_exception(rt, false)?,
            ip if (VECTOR_BASE..EXCEPTION_BASE).contains(&ip) && ip % 4 == 0 => {
                let number = ((ip - VECTOR_BASE) / 4) as u8;
                // The next byte contains IRET, executed once the real handler finishes.
                rt.cpu.regs.eip += 1;
                self.reflect(rt, number, false)?;
            }
            ip if (EXCEPTION_BASE..EXCEPTION_BASE + 128).contains(&ip) && ip % 4 == 0 => {
                self.resume_exception(rt, true)?
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

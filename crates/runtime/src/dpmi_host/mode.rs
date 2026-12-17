//! Real/protected transitions at explicit ABI boundaries. CPU mode changes
//! use the same descriptor and context validation as the instruction engine.
use super::*;
use x86_cpu::{
    CpuArchitecturalContext, CpuSegmentCacheState, CpuSystemSegmentState, CpuSystemTables,
    SystemTableRegister,
};

fn cache(sel: u16, d: Descriptor) -> CpuSegmentCacheState {
    CpuSegmentCacheState {
        selector: sel,
        base: d.base,
        limit: d.limit,
        access: d.access | 1,
        flags: d.flags,
        usable: true,
    }
}

fn install_cpu(cpu: &mut Cpu, regs: Registers, ctx: CpuArchitecturalContext) -> Status<()> {
    let before = std::mem::replace(&mut cpu.regs, regs);
    if cpu.import_architectural_context(ctx).is_err() {
        cpu.regs = before;
        return Err(0x8022);
    }
    Ok(())
}

impl Client {
    pub(super) fn enter_protected(&mut self, cpu: &mut Cpu, mut r: Registers) -> Status<()> {
        let selectors = [r.cs, r.ss, r.ds, r.es, r.fs, r.gs];
        let mut segments = [CpuSegmentCacheState::default(); 6];
        for (i, sel) in selectors.into_iter().enumerate() {
            if i >= 2 && sel & !3 == 0 {
                segments[i].selector = sel;
                continue;
            }
            let d = self.ldt.get(sel)?;
            if !d.present()
                || (i == 0 && (!d.executable() || r.eip > d.limit))
                || (i == 1 && !d.writable())
            {
                return Err(0x8022);
            }
            segments[i] = cache(sel, d);
        }
        let ctx = CpuArchitecturalContext {
            cr0: 0x8001_0011
                | if self.fpu & 1 != 0 { 2 } else { 0 }
                | if self.fpu & 2 != 0 || self.fpu & 1 == 0 {
                    4
                } else {
                    0
                },
            cr2: 0,
            cr3: x86_cpu::managed_pages::ROOT,
            cpl: 3,
            segments,
            tables: CpuSystemTables::default(),
            ldt: CpuSystemSegmentState {
                selector: 8,
                base: self.ldt.base(),
                limit: dpmi::LDT_SIZE - 1,
                system_type: 2,
                present: true,
                valid: true,
            },
            task: CpuSystemSegmentState::default(),
        };
        // Physical I/O stays on the emulated PortIo bus. IOPL permits direct
        // guest CLI/STI and IN/OUT without a fault per port access.
        r.eflags = (r.eflags & !0x24000) | IOPL | 2;
        install_cpu(cpu, r, ctx)?;
        if !self.protected {
            self.watches.install(cpu);
        }
        self.protected = true;
        Ok(())
    }

    pub(super) fn enter_real(&mut self, cpu: &mut Cpu, mut r: Registers) -> Status<()> {
        let mut segments = [CpuSegmentCacheState::default(); 6];
        for (i, sel) in [r.cs, r.ss, r.ds, r.es, r.fs, r.gs].into_iter().enumerate() {
            let mut d = Descriptor::data(u32::from(sel) << 4, 0xffff, false);
            d.access = if i == 0 { 0x9b } else { 0x93 };
            segments[i] = cache(sel, d);
        }
        r.eip &= 0xffff;
        r.eflags = (r.eflags & !0x27000) | 2;
        install_cpu(
            cpu,
            r,
            CpuArchitecturalContext {
                cr0: 0x10,
                cr2: 0,
                cr3: 0,
                cpl: 0,
                segments,
                tables: CpuSystemTables {
                    gdtr: Default::default(),
                    idtr: SystemTableRegister {
                        base: 0,
                        limit: 0x3ff,
                    },
                },
                ldt: Default::default(),
                task: Default::default(),
            },
        )?;
        cpu.install_debug_registers([0; 4], 0);
        self.protected = false;
        Ok(())
    }

    pub(super) fn raw_switch(&mut self, cpu: &mut Cpu) -> Machine<()> {
        let mut r = cpu.regs.clone();
        let wide = self.wide && !self.protected;
        r.ds = r.ax();
        r.es = r.cx();
        r.ss = r.dx();
        r.cs = r.si();
        r.fs = 0;
        r.gs = 0;
        r.eip = word(wide, r.edi);
        r.esp = word(wide, r.ebx);
        let result = if self.protected {
            self.enter_real(cpu, r)
        } else {
            self.enter_protected(cpu, r)
        };
        result.map_err(|_| fault("invalid DPMI raw mode switch target"))
    }
}

impl Server {
    pub(super) fn start(&mut self, rt: &mut Runtime) -> Status<()> {
        let mut r = rt.cpu.regs.clone();
        if r.ax() > 1 {
            return Err(0x8021);
        }
        let wide = r.ax() != 0;
        let mut ret = [0u8; 4];
        for (i, b) in ret.iter_mut().enumerate() {
            *b = rt
                .memory
                .bus()
                .read_u8(real_address(r.ss, r.sp().wrapping_add(i as u16)))
                .map_err(|_| 0x8021u16)?;
        }
        let ip = u16::from_le_bytes([ret[0], ret[1]]);
        let cs = u16::from_le_bytes([ret[2], ret[3]]);
        let psp = rt.dos.psp_segment();
        let env_addr = real_address(psp, 0x2c);
        let env = rt.memory.read_u16(env_addr).map_err(|_| 0x8021u16)?;
        rt.memory
            .validate_write(env_addr, 2)
            .map_err(|_| 0x8021u16)?;
        self.clients.try_reserve(1).map_err(|_| 0x8010u16)?;
        let base = self.base + self.clients.len() as u32 * CLIENT_BYTES;
        rt.memory
            .grow_owned_to(base + CLIENT_BYTES)
            .map_err(|_| 0x8013u16)?;
        let mut ldt = Descriptors::new(PhysAddr(base), &mut rt.memory)?;
        let mut alloc = |usage, d| ldt.allocate(&mut rt.memory, 1, usage, d);
        r.cs = alloc(
            Use::Client,
            Descriptor::code(u32::from(cs) << 4, 0xffff, false),
        )?;
        r.ss = alloc(
            Use::Client,
            Descriptor::data(u32::from(r.ss) << 4, 0xffff, wide),
        )?;
        r.ds = alloc(
            Use::Client,
            Descriptor::data(u32::from(r.ds) << 4, 0xffff, wide),
        )?;
        r.es = alloc(
            Use::Host,
            Descriptor::data(u32::from(psp) << 4, 0xff, false),
        )?;
        let environment = if env == 0 {
            0
        } else {
            alloc(
                Use::Host,
                Descriptor::data(u32::from(env) << 4, 0xffff, false),
            )?
        };
        let code_gate = alloc(
            Use::Host,
            Descriptor::code(u32::from(ROM) << 4, 0xffff, wide),
        )?;
        let stack = alloc(
            Use::Host,
            Descriptor::data(base + dpmi::LDT_SIZE, 0xffff, wide),
        )?;
        r.fs = 0;
        r.gs = 0;
        r.eip = u32::from(ip);
        r.set_sp(r.sp().wrapping_add(4));
        if wide {
            r.esp = u32::from(r.sp());
        }
        r.set_carry(false);
        let owner = OwnerId(self.next_client);
        self.next_client = self.next_client.checked_add(1).ok_or(0x8016u16)?;
        let mut client = Client {
            pages: pages::initial(rt.arenas.memory_size(), base)?,
            fpu: 1,
            watches: Default::default(),
            resident: Default::default(),
            depth: rt.process_frames.len(),
            owner,
            psp,
            env,
            wide,
            protected: false,
            ldt,
            code_gate,
            stack,
            dos: BTreeMap::new(),
            real_stack: ((REAL_STACK_BASE + self.clients.len() as u32 * REAL_STACK_BYTES) >> 4)
                as u16,
            vectors: [None; 256],
            exceptions: [None; 32],
            real_exceptions: [None; 32],
            real_frames: Vec::new(),
            handlers: Vec::new(),
            // Keep a suspended parent's far pointers distinct during EXEC.
            callback_base: CALLBACK_BASE + (self.clients.len() * CALLBACK_SLOTS) as u16,
            callbacks: Vec::new(),
            blocks: linear::Blocks::default(),
        };
        client.attach_providers(rt, &self.providers)?;
        let before = (!self.providers.is_empty()).then(|| rt.cpu.capture_context());
        rt.xms.require_machine_a20(true);
        let commit = (|| {
            rt.memory.set_a20_enabled(true).map_err(|_| 0x8010u16)?;
            rt.memory
                .write_u16(env_addr, environment)
                .map_err(|_| 0x8010u16)?;
            client.enter_protected(&mut rt.cpu, r)?;
            client.notify_providers(rt, false)?;
            Ok(())
        })();
        if let Err(code) = commit {
            if let Some(before) = before {
                rt.cpu.restore_context(&before).map_err(|_| 0x8010u16)?;
            }
            if rt.memory.storage_failure().is_none() {
                rt.memory.write_u16(env_addr, env).map_err(|_| 0x8010u16)?;
            }
            let state = rt.xms.require_machine_a20(!self.clients.is_empty());
            rt.memory
                .set_a20_enabled(state.enabled)
                .map_err(|_| 0x8010u16)?;
            return Err(code);
        }
        self.clients.push(client);
        Ok(())
    }
}

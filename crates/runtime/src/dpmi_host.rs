//! Machine-local DPMI host. Only explicit DOS calls transfer control here.
//! Real-mode firmware and protected-mode clients share CPU, devices and RAM.
//! Each suspended EXEC parent keeps its own LDT, stacks and interrupt chains.
mod backing;
mod bridge;
mod buffer;
use backing::Backing;
mod linear;
mod mode;
mod pages;
mod resident;
mod services;
mod shared;
#[cfg(test)]
mod tests;
mod vectors;
mod watches;

use crate::{DiagnosticKind as Kind, Runtime, RuntimeError, RuntimeHost, runtime_error};
use dpmi::{Descriptor, Descriptors, DpmiMemory, Use};
use guest_core::memory::Memory;
use guest_core::{GuestMemory, LinearAddr, OwnerId, PhysAddr, Registers, real_address};
use std::collections::BTreeMap;
use x86_cpu::{Cpu, CpuEventObservation, CpuEventSource};

const ARENA_BYTES: u32 = 64 << 20;
const VIDEO_BYTES: u32 = devices::vga::VIDEO_MEMORY_BYTES as u32;
pub(crate) const EXTENSION_BYTES: u32 = VIDEO_BYTES + ARENA_BYTES;
const CLIENT_BYTES: u32 = 0x20000;
const CLIENTS: usize = 16;
const METADATA_BYTES: u32 = CLIENT_BYTES * CLIENTS as u32;
const ROM: u16 = 0xf000;
const REAL_STACK_BASE: u32 = 0xc0000;
const REAL_STACK_BYTES: u32 = 8192;
const ENTRY: u16 = 0x4000;
const REAL_RETURN: u16 = 0x4010;
const SAVE: u16 = 0x4020;
const RAW: u16 = 0x4030;
const CALLBACK_BASE: u16 = 0x4800;
const CALLBACK_SLOTS: usize = 128;
const _: () = assert!(CALLBACK_BASE as usize + CALLBACK_SLOTS * CLIENTS <= VECTOR_BASE as usize);
const HANDLER_RETURN: u16 = 0x4400;
const EXCEPTION_RETURN: u16 = 0x4410;
const CALLBACK_RETURN: u16 = 0x4420;
const RESIDENT_RETURN: u16 = 0x4430;
const VECTOR_BASE: u16 = 0x5000;
const EXCEPTION_BASE: u16 = 0x5400;
const IF: u32 = 1 << 9;
const TF: u32 = 1 << 8;
const IOPL: u32 = 3 << 12;
// INT 2Fh/1687h and INT 31h/0400h must agree. Optional features are
// reported independently by 0401h. No disk-backed paging is advertised.
const VERSION: u16 = 0x0100;
type Status<T> = Result<T, u16>;
type Machine<T> = Result<T, RuntimeError>;

fn fault(detail: impl Into<String>) -> RuntimeError {
    RuntimeError::new(Kind::GuestFault, detail)
}

fn pair(hi: u16, lo: u16) -> u32 {
    (u32::from(hi) << 16) | u32::from(lo)
}
fn set_pair(r: &mut Registers, v: u32) {
    r.set_cx((v >> 16) as u16);
    r.set_dx(v as u16);
}
fn word(wide: bool, v: u32) -> u32 {
    if wide { v } else { v & 0xffff }
}
fn put(wide: bool, target: &mut u32, v: u32) {
    *target = if wide {
        v
    } else {
        (*target & !0xffff) | (v & 0xffff)
    };
}

pub(crate) fn install(memory: &mut Memory) -> Machine<()> {
    // The stubs occupy a reserved part of the guest BIOS ROM. A real far
    // call that fails still returns through an ordinary RETF.
    memory
        .initialize_rom(real_address(ROM, ENTRY), &[0xcb; 0x1800])
        .map_err(runtime_error)?;
    for v in 0..=255u16 {
        memory
            .initialize_rom(real_address(ROM, VECTOR_BASE + 4 * v), &[0xcf, 0xcf])
            .map_err(runtime_error)?;
    }
    Ok(())
}

pub(crate) fn installation(r: &mut Registers) -> bool {
    if r.ax() != 0x1687 {
        return false;
    }
    r.set_ax(0);
    r.set_bx(1);
    r.set_cl(4);
    r.set_dx(VERSION);
    r.set_si(0);
    r.es = ROM;
    r.set_di(ENTRY);
    true
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Pointer {
    selector: u16,
    offset: u32,
}

/// Cumulative virtual-machine counters, retained after the DOS client exits.
#[derive(Clone, Copy, Debug, Default)]
pub struct DpmiStatistics {
    pub services: u64,
    pub failures: u64,
    pub real_calls: u64,
    pub interrupts: u64,
    pub callbacks: u64,
    pub exceptions: u64,
}
type Counters = DpmiStatistics;

pub(crate) struct Server {
    clients: Vec<Client>,
    pool: DpmiMemory,
    base: u32,
    counters: Counters,
    shared: shared::Registry,
    next_client: u32,
    providers: Vec<resident::Provider>,
}

struct Client {
    depth: usize,
    owner: OwnerId,
    wide: bool,
    protected: bool,
    env: u16,
    psp: u16,
    ldt: Descriptors,
    code_gate: u16,
    stack: u16,
    real_stack: u16,
    pages: x86_cpu::managed_pages::ManagedPages,
    fpu: u16,
    watches: watches::Watches,
    resident: resident::State,
    dos: BTreeMap<u16, (u16, u16)>,
    vectors: [Option<Pointer>; 256],
    exceptions: [Option<Pointer>; 32],
    real_exceptions: [Option<Pointer>; 32],
    real_frames: Vec<bridge::RealFrame>,
    handlers: Vec<vectors::Handler>,
    callback_base: u16,
    callbacks: Vec<Option<bridge::Callback>>,
    blocks: linear::Blocks,
}

impl Client {
    fn buffer(&self, r: &Registers) -> Pointer {
        Pointer::new(r.es, word(self.wide, r.edi))
    }

    fn op_pointer(&self, selector: u16, offset: u32) -> Status<Pointer> {
        let offset = word(self.wide, offset);
        let d = self.ldt.get(selector)?;
        if !d.present() || !d.executable() || offset > d.limit {
            return Err(0x8022);
        }
        Ok(Pointer {
            selector: Descriptors::canonical(selector),
            offset,
        })
    }
}

impl Server {
    fn new(rt: &mut Runtime) -> Machine<Self> {
        use guest_core::arena::RegionKind;
        let end = rt.arenas.memory_size();
        let base = end - ARENA_BYTES;
        let video = PhysAddr(end - EXTENSION_BYTES);
        rt.arenas
            .reserve(RegionKind::VideoMemory, video, VIDEO_BYTES, 4096)
            .map_err(runtime_error)?;
        rt.memory
            .grow_owned_to(base + CLIENT_BYTES)
            .map_err(runtime_error)?;
        rt.devices
            .video
            .vga()
            .install_linear_framebuffer(&mut rt.memory, video)
            .map_err(runtime_error)?;
        let pool = DpmiMemory::new(
            PhysAddr(base + METADATA_BYTES),
            LinearAddr(base + METADATA_BYTES),
            ARENA_BYTES - METADATA_BYTES,
        )
        .map_err(|err| RuntimeError::with_source(Kind::InternalInvariant, "DPMI layout", err))?;
        rt.arenas
            .reserve(RegionKind::Dpmi, PhysAddr(base), ARENA_BYTES, 4096)
            .map_err(runtime_error)?;
        rt.arenas
            .reserve(
                RegionKind::Dpmi,
                PhysAddr(REAL_STACK_BASE),
                REAL_STACK_BYTES * CLIENTS as u32,
                16,
            )
            .map_err(runtime_error)?;
        Ok(Self {
            clients: Vec::new(),
            pool,
            base,
            counters: Counters::default(),
            shared: Default::default(),
            next_client: 1,
            providers: Vec::new(),
        })
    }

    fn current(&self, depth: usize) -> bool {
        self.clients.last().is_some_and(|c| c.depth == depth)
    }
    pub(crate) fn pages(&self, depth: usize) -> Option<&x86_cpu::managed_pages::ManagedPages> {
        self.clients
            .last()
            .filter(|c| c.depth == depth && c.protected)
            .map(|c| &c.pages)
    }
    pub(crate) fn observe_real(&self, depth: usize) -> bool {
        self.clients.last().is_some_and(|c| {
            c.depth == depth
                && !c.protected
                && (c.real_exceptions.iter().any(Option::is_some)
                    || [0x1c, 0x23, 0x24]
                        .into_iter()
                        .any(|v| c.vectors[v].is_some()))
        })
    }
    pub(crate) fn claims(&self, depth: usize, source: CpuEventSource, vector: u8) -> bool {
        self.clients.last().is_some_and(|c| {
            c.depth == depth
                && (c.protected
                    || match source {
                        CpuEventSource::ExternalInterrupt => {
                            c.vectors[usize::from(vector)].is_some()
                        }
                        CpuEventSource::SoftwareInterrupt => {
                            matches!(vector, 0x1c | 0x23 | 0x24)
                                && c.vectors[usize::from(vector)].is_some()
                        }
                        _ => c
                            .real_exceptions
                            .get(usize::from(vector))
                            .is_some_and(Option::is_some),
                    })
        })
    }

    fn firmware(&mut self, rt: &mut Runtime) -> Machine<bool> {
        let depth = rt.process_frames.len();
        let r = &rt.cpu.regs;
        if r.cs == ROM && r.ip() == ENTRY && rt.cpu.allows_real_mode_service_intercepts() {
            if self.current(depth) || self.clients.len() >= CLIENTS {
                rt.cpu.regs.set_ax(0x8011);
                rt.cpu.regs.set_carry(true);
                return Ok(false);
            }
            match self.start(rt) {
                Ok(()) => return Ok(true),
                Err(code) => {
                    rt.cpu.regs.set_ax(code);
                    rt.cpu.regs.set_carry(true);
                    return Ok(false);
                }
            }
        }
        if !self.current(depth) {
            return Ok(false);
        }
        let c = self.clients.last_mut().unwrap();
        if c.protected && r.cs == c.code_gate {
            return c.protected_gate(rt);
        }
        if !c.protected && r.cs == ROM {
            return c.real_gate(rt, &mut self.counters);
        }
        Ok(false)
    }

    fn event(
        &mut self,
        rt: &mut Runtime,
        host: &mut impl RuntimeHost,
        event: CpuEventObservation,
    ) -> Machine<()> {
        let c = self
            .clients
            .last_mut()
            .ok_or_else(|| fault("missing DPMI client"))?;
        rt.cpu.regs.eip = event.saved_ip;
        match event.source {
            CpuEventSource::SoftwareInterrupt if event.vector == 0x31 => {
                self.counters.services += 1;
                let before = rt.cpu.regs.clone();
                let result = match before.ax() {
                    0x0c00 | 0x0c01 => {
                        c.resident_call(rt, resident::available(self.providers.len()))
                    }
                    0x0d00..=0x0d03 => self.shared.service(c, rt, &mut self.pool),
                    _ => c.service(rt, host, &mut self.pool, &mut self.counters),
                };
                let switched = !c.protected;
                self.counters.failures += u64::from(result.is_err());
                if !switched {
                    rt.cpu.regs.set_carry(result.is_err());
                    if let Err(code) = result {
                        rt.cpu.regs.set_ax(code);
                    }
                }
                host.observe_dpmi_service(rt.instructions, &before, &rt.cpu.regs, switched);
                rt.check_memory_storage()?;
            }
            CpuEventSource::SoftwareInterrupt
                if event.vector == 0x2f
                    && matches!(rt.cpu.regs.ax(), 0x1680 | 0x1686 | 0x168a)
                    && c.vectors[0x2f].is_none() =>
            {
                match rt.cpu.regs.ax() {
                    0x1680 => {
                        std::thread::yield_now();
                        rt.cpu.regs.set_al(0);
                    }
                    0x1686 => rt.cpu.regs.set_ax(0),
                    _ => {}
                }
            }
            CpuEventSource::SoftwareInterrupt | CpuEventSource::ExternalInterrupt => {
                self.counters.interrupts += 1;
                c.interrupt(
                    rt,
                    event.vector,
                    event.source == CpuEventSource::ExternalInterrupt,
                )?;
            }
            _ => {
                self.counters.exceptions += 1;
                c.exception(rt, event)?;
            }
        }
        Ok(())
    }
}

impl Runtime {
    pub fn dpmi_statistics(&self) -> Option<DpmiStatistics> {
        self.dpmi.as_ref().map(|s| s.counters)
    }
    #[inline]
    pub(crate) fn dpmi_gate(&self) -> bool {
        let Some(c) = self.dpmi.as_ref().and_then(|s| s.clients.last()) else {
            return false;
        };
        c.depth == self.process_frames.len() && c.protected && self.cpu.regs.cs == c.code_gate
    }

    pub(crate) fn dpmi_firmware(&mut self) -> Machine<bool> {
        if self.dpmi.is_none() {
            if self.cpu.regs.ip() != ENTRY
                || self.cpu.regs.cs != ROM
                || !self.cpu.allows_real_mode_service_intercepts()
            {
                return Ok(false);
            }
            self.dpmi = Some(Box::new(Server::new(self)?));
        }
        let mut server = self.dpmi.take().unwrap();
        let result = server.firmware(self);
        self.dpmi = Some(server);
        self.check_memory_storage()?;
        result
    }

    pub(crate) fn dpmi_event(
        &mut self,
        host: &mut impl RuntimeHost,
        event: CpuEventObservation,
    ) -> Machine<()> {
        let mut server = self
            .dpmi
            .take()
            .ok_or_else(|| fault("DPMI event without a client"))?;
        let result = server.event(self, host, event);
        self.dpmi = Some(server);
        result
    }

    pub(crate) fn dpmi_finish(&mut self, normal: bool) -> Machine<()> {
        let Some(s) = self.dpmi.as_mut() else {
            return Ok(());
        };
        if !s.current(self.process_frames.len()) {
            return Ok(());
        }
        let c = s.clients.last_mut().unwrap();
        c.release_aliases(&mut self.dos, &mut self.memory)?;
        self.memory
            .write_u16(real_address(c.psp, 0x2c), c.env)
            .map_err(runtime_error)?;
        s.shared.release(c.owner, &mut s.pool)?;
        s.finish_providers(normal)?;
        s.clients.pop();
        let state = self.xms.require_machine_a20(!s.clients.is_empty());
        self.memory.set_a20_enabled(state.enabled)?;
        Ok(())
    }
}

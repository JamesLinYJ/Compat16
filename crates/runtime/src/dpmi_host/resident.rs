//! Protected resident providers. Their old selector namespace is destroyed.
//! A subsequent client receives two private selectors and borrows the
//! provider's resident frames for the lifetime of the notification chain.
use super::vectors::Handler;
use super::*;
use x86_cpu::managed_pages::{PAGE, PRESENT, USER};

const LIMIT: usize = 64;

#[derive(Clone, Copy)]
struct Template {
    data: Descriptor,
    code: Descriptor,
    offset: u32,
}

struct Attached {
    owner: OwnerId,
    target: Pointer,
    ds: u16,
    uninstall: bool,
}

pub(super) struct Provider {
    pub(super) owner: OwnerId,
    entries: [Option<Template>; 2],
    frames: Vec<(u32, u32)>,
}

struct Notification {
    saved: Registers,
    index: usize,
    exit: bool,
}

#[derive(Default)]
pub(super) struct State {
    entries: Option<[Option<Template>; 2]>,
    retain: bool,
    attached: Vec<Attached>,
    pending: Option<Notification>,
    exiting: bool,
}

fn template(image: &[u8], wide: bool) -> Status<Option<Template>> {
    let code: [u8; 8] = image[8..16].try_into().unwrap();
    if code == [0; 8] {
        return Ok(None);
    }
    let code = Descriptor::from_bytes(code)?;
    let data = Descriptor::from_bytes(image[..8].try_into().unwrap())?;
    let offset = word(wide, u32::from_le_bytes(image[16..20].try_into().unwrap()));
    if !data.present()
        || !data.writable()
        || !code.present()
        || !code.executable()
        || code.wide() != wide
        || offset > code.limit
    {
        return Err(0x8021);
    }
    Ok(Some(Template { data, code, offset }))
}

impl Client {
    pub(super) fn resident_call(&mut self, rt: &mut Runtime, available: bool) -> Status<()> {
        let r = &rt.cpu.regs;
        if r.ax() == 0xc00 {
            if !available || self.resident.entries.is_some() {
                return Err(0x8015);
            }
            let mut bytes = [0; 40];
            self.buffer(r).read(self, &rt.memory, &mut bytes)?;
            let entries = [
                template(&bytes[..20], false)?,
                template(&bytes[20..], true)?,
            ];
            if entries.iter().all(Option::is_none) {
                return Err(0x8021);
            }
            for t in entries.iter().flatten() {
                for addr in [t.code.base.wrapping_add(t.offset), t.data.base] {
                    if self.pages.entry(addr) & (PRESENT | USER) != PRESENT | USER {
                        return Err(0x8025);
                    }
                }
            }
            self.resident.entries = Some(entries);
            return Ok(());
        }
        if (1..6).contains(&r.dx()) || self.resident.exiting {
            return Err(0x8021);
        }
        let retain = self.resident.entries.is_some();
        let code = r.bl();
        let dos = if retain && r.dx() != 0 { 0x31 } else { 0x4c };
        let saved = rt.cpu.regs.clone();
        rt.cpu.regs.set_ah(dos);
        rt.cpu.regs.set_al(code);
        if self.reflect(rt, 0x21, false).is_err() {
            rt.cpu.regs = saved;
            return Err(0x8012);
        }
        self.resident.retain = retain;
        Ok(())
    }

    pub(super) fn attach_providers(
        &mut self,
        rt: &mut Runtime,
        providers: &[Provider],
    ) -> Status<()> {
        self.resident
            .attached
            .try_reserve_exact(providers.len())
            .map_err(|_| 0x8015u16)?;
        for provider in providers {
            let Some(t) = provider.entries[self.wide as usize] else {
                continue;
            };
            for &(linear, pte) in &provider.frames {
                self.page(linear, pte)?;
            }
            let ds = self.ldt.allocate(&mut rt.memory, 1, Use::Host, t.data)?;
            let selector = self.ldt.allocate(&mut rt.memory, 1, Use::Host, t.code)?;
            self.resident.attached.push(Attached {
                owner: provider.owner,
                ds,
                target: Pointer {
                    selector,
                    offset: t.offset,
                },
                uninstall: false,
            });
        }
        Ok(())
    }

    pub(super) fn notify_providers(&mut self, rt: &mut Runtime, exit: bool) -> Status<bool> {
        if self.resident.attached.is_empty() || self.resident.exiting {
            return Ok(false);
        }
        if self.resident.pending.is_some() {
            return Err(0x8002);
        }
        self.resident.exiting = exit;
        let index = if exit {
            self.resident.attached.len() - 1
        } else {
            0
        };
        self.resident.pending = Some(Notification {
            saved: rt.cpu.regs.clone(),
            index,
            exit,
        });
        self.next_provider(rt)?;
        Ok(true)
    }

    fn next_provider(&mut self, rt: &mut Runtime) -> Status<()> {
        let item = self.resident.pending.as_ref().ok_or(0x8002u16)?;
        let provider = &self.resident.attached[item.index];
        let target = provider.target;
        let mut r = Registers {
            ds: provider.ds,
            eflags: 2 | IOPL,
            eax: item.exit as u32,
            ebx: u32::from(self.psp),
            ss: self.stack,
            ..Default::default()
        };
        r.esp = self.locked_top()?;
        let mut ret = [0; 8];
        let n = super::vectors::frame(
            self.wide,
            &mut ret,
            &[u32::from(RESIDENT_RETURN), u32::from(self.code_gate)],
        );
        self.dispatch(rt, target, r, &ret[..n])?;
        self.handlers.push(Handler::Resident);
        Ok(())
    }

    pub(super) fn provider_return(&mut self, rt: &mut Runtime) -> Machine<()> {
        if !matches!(self.handlers.pop(), Some(Handler::Resident)) {
            return Err(fault("unmatched DPMI provider return"));
        }
        let item = self
            .resident
            .pending
            .as_mut()
            .ok_or_else(|| fault("missing DPMI provider notification"))?;
        if item.exit {
            self.resident.attached[item.index].uninstall = rt.cpu.regs.carry();
        }
        let next = if item.exit {
            item.index.checked_sub(1)
        } else {
            (item.index + 1 < self.resident.attached.len()).then_some(item.index + 1)
        };
        if let Some(index) = next {
            item.index = index;
            self.next_provider(rt)
                .map_err(|_| fault("invalid DPMI resident callback"))
        } else {
            let item = self.resident.pending.take().unwrap();
            let result = if item.exit {
                self.enter_real(&mut rt.cpu, item.saved)
            } else {
                self.enter_protected(&mut rt.cpu, item.saved)
            };
            result.map_err(|_| fault("invalid DPMI provider continuation"))
        }
    }
}

impl Server {
    pub(super) fn finish_providers(&mut self, normal: bool) -> Machine<()> {
        let (c, ancestors) = self
            .clients
            .split_last_mut()
            .ok_or_else(|| fault("missing DPMI client"))?;
        if normal {
            for attached in &c.resident.attached {
                if !attached.uninstall
                    || ancestors.iter().any(|p| {
                        p.resident
                            .attached
                            .iter()
                            .any(|a| a.owner == attached.owner)
                    })
                {
                    continue;
                }
                self.providers.retain(|p| p.owner != attached.owner);
                self.pool.release_owner(attached.owner);
            }
            if c.resident.retain
                && let Some(entries) = c.resident.entries
            {
                let mut frames = Vec::new();
                for a in self.pool.mappings_for(c.owner) {
                    let count = a.size.div_ceil(PAGE);
                    frames
                        .try_reserve(count as usize)
                        .map_err(|_| fault("DPMI provider frame storage exhausted"))?;
                    for i in 0..count {
                        let addr = a.linear.0 + i * PAGE;
                        let pte = c.pages.entry(addr);
                        if pte & (PRESENT | pages::ALIAS) == PRESENT {
                            frames.push((addr, pte));
                        }
                    }
                }
                self.providers.push(Provider {
                    owner: c.owner,
                    entries,
                    frames,
                });
                return Ok(());
            }
        }
        self.pool.release_owner(c.owner);
        Ok(())
    }
}

impl Runtime {
    pub(crate) fn dpmi_notify_exit(&mut self) -> Machine<bool> {
        let Some(mut s) = self.dpmi.take() else {
            return Ok(false);
        };
        let result = if s.current(self.process_frames.len()) {
            s.clients.last_mut().unwrap().notify_providers(self, true)
        } else {
            Ok(false)
        };
        self.dpmi = Some(s);
        result.map_err(|_| fault("failed to call terminating DPMI resident provider"))
    }
}

pub(super) fn available(count: usize) -> bool {
    count < LIMIT
}

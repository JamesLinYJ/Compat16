//! Named blocks live within one virtual machine. Clients share guest frames,
//! never pointers, files or memory mappings in a Windows process.
use super::*;
use dpmi::Allocation;
use std::rc::Rc;
use x86_cpu::managed_pages::{PAGE, PRESENT, USER, WRITE};

const SHARED: OwnerId = OwnerId(u32::MAX);

#[derive(Default)]
struct References {
    count: u32,
    readers: u16,
    writers: u16,
}

struct Object {
    allocation: Option<Allocation>,
    owners: BTreeMap<OwnerId, References>,
}

#[derive(Default)]
pub(super) struct Registry {
    next: u32,
    handles: BTreeMap<u32, (OwnerId, Rc<[u8]>)>,
    objects: BTreeMap<Rc<[u8]>, Object>,
}

impl Registry {
    pub(super) fn service(
        &mut self,
        c: &mut Client,
        rt: &mut Runtime,
        pool: &mut DpmiMemory,
    ) -> Status<()> {
        let r = &rt.cpu.regs;
        if r.ax() == 0xd00 {
            return self.allocate(c, r, &mut rt.memory, pool);
        }
        let handle = pair(r.si(), r.di());
        let name = self
            .handles
            .get(&handle)
            .filter(|(owner, _)| *owner == c.owner)
            .map(|(_, name)| name.clone())
            .ok_or(0x8023u16)?;
        if r.ax() == 0xd01 {
            return self.free(c, pool, handle, &name);
        }
        let obj = self.objects.get_mut(&name).ok_or(0x8023u16)?;
        if r.dx() & !3 != 0 {
            return Err(0x8021);
        }
        if r.ax() == 0xd02 {
            let shared = r.dx() & 2 != 0;
            for (&owner, refs) in &obj.owners {
                if owner == c.owner {
                    continue;
                }
                if refs.writers != 0 || (!shared && refs.readers != 0) {
                    // Only the active EXEC leaf runs. A blocked ancestor cannot
                    // release its lock before this client exits.
                    return Err(if r.dx() & 1 == 0 {
                        0x8004
                    } else if refs.writers != 0 {
                        0x8018
                    } else {
                        0x8019
                    });
                }
            }
            let refs = obj.owners.get_mut(&c.owner).ok_or(0x8023u16)?;
            let count = if shared {
                &mut refs.readers
            } else {
                &mut refs.writers
            };
            *count = count.checked_add(1).ok_or(0x8017u16)?;
        } else {
            if r.dx() & 2 != 0 {
                return Err(0x8002);
            }
            let refs = obj.owners.get_mut(&c.owner).ok_or(0x8023u16)?;
            let count = if r.dx() & 1 != 0 {
                &mut refs.readers
            } else {
                &mut refs.writers
            };
            *count = count.checked_sub(1).ok_or(0x8002u16)?;
        }
        Ok(())
    }

    fn allocate(
        &mut self,
        c: &mut Client,
        r: &Registers,
        ram: &mut Memory,
        pool: &mut DpmiMemory,
    ) -> Status<()> {
        let ptr = c.buffer(r);
        ptr.advance(4)?.check_write(c, ram, 12)?;
        let mut data = [0; 28];
        ptr.read(c, ram, &mut data)?;
        let dword = |i: usize| u32::from_le_bytes(data[i..i + 4].try_into().unwrap());
        let size = dword(0);
        let offset = dword(16);
        let segment = u16::from_le_bytes([data[20], data[21]]);
        if (!c.wide && offset > 0xffff) || dword(24) != 0 {
            return Err(0x8021);
        }
        let mut name = [0; 128];
        let mut len = 0;
        while len < name.len() {
            Pointer::new(segment, offset).advance(len as u32)?.read(
                c,
                ram,
                &mut name[len..=len],
            )?;
            if name[len] == 0 {
                break;
            }
            len += 1;
        }
        if len == name.len() {
            return Err(0x8021);
        }
        let key: Rc<[u8]> = Rc::from(&name[..len]);
        let handle = self.next.checked_add(1).ok_or(0x8016u16)?;
        let obj = match self.objects.entry(key.clone()) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                let allocation = if size == 0 {
                    None
                } else {
                    Some(Backing::new(ram, pool).allocate(pool, SHARED, None, size, true)?)
                };
                entry.insert(Object {
                    allocation,
                    owners: BTreeMap::new(),
                })
            }
        };
        let refs = obj.owners.entry(c.owner).or_default();
        let (size, base) = if let Some(a) = obj.allocation {
            if refs.count == 0 {
                for i in 0..a.size.div_ceil(PAGE) {
                    let addr = a.linear.0 + i * PAGE;
                    c.page(addr, addr | PRESENT | USER | WRITE | pages::ALIAS)?;
                }
            }
            (a.size, a.linear.0)
        } else {
            (0, 0)
        };
        refs.count = refs.count.checked_add(1).ok_or(0x8016u16)?;
        self.next = handle;
        self.handles.insert(handle, (c.owner, key.clone()));
        data[4..8].copy_from_slice(&size.to_le_bytes());
        data[8..12].copy_from_slice(&handle.to_le_bytes());
        data[12..16].copy_from_slice(&base.to_le_bytes());
        if ptr.advance(4)?.write(c, ram, &data[4..16]).is_err() {
            self.free(c, pool, handle, &key)?;
            return Err(0x8025);
        }
        Ok(())
    }

    fn free(
        &mut self,
        c: &mut Client,
        pool: &mut DpmiMemory,
        handle: u32,
        name: &Rc<[u8]>,
    ) -> Status<()> {
        let obj = self.objects.get_mut(name).ok_or(0x8023u16)?;
        let refs = obj.owners.get_mut(&c.owner).ok_or(0x8023u16)?;
        self.handles.remove(&handle);
        refs.count -= 1;
        if refs.count != 0 {
            return Ok(());
        }
        obj.owners.remove(&c.owner);
        if let Some(a) = obj.allocation {
            for i in 0..a.size.div_ceil(PAGE) {
                let addr = a.linear.0 + i * PAGE;
                c.page(addr, 0)?;
                c.blocks.locks.remove(&(addr / PAGE));
            }
            if obj.owners.is_empty() {
                pool.free(SHARED, a.handle).map_err(linear::error)?;
            }
        }
        if obj.owners.is_empty() {
            self.objects.remove(name);
        }
        Ok(())
    }

    pub(super) fn release(&mut self, owner: OwnerId, pool: &mut DpmiMemory) -> Machine<()> {
        self.handles.retain(|_, (id, _)| *id != owner);
        for obj in self.objects.values_mut() {
            obj.owners.remove(&owner);
            if obj.owners.is_empty()
                && let Some(a) = obj.allocation
            {
                pool.free(SHARED, a.handle)
                    .map_err(|_| fault("invalid DPMI shared memory ownership"))?;
            }
        }
        self.objects.retain(|_, obj| !obj.owners.is_empty());
        Ok(())
    }
}

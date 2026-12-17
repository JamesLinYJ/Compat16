//! Per-task MIDI eligibility and exact native queue ownership.
use super::super::{MidiDeviceRecord, Win16GuestTaskIdentity};
use super::*;
use crate::win16_runtime::test_support::{reject_dos_host_calls, tiny_ne_executable};
use crate::{Runtime, Win16HostMidiDevice, Win16HostMidiDirection, Win16HostTaskQueue};
use devices::{keyboard::KeyStroke, video::ConsoleSnapshot};
use dos_kernel::{
    DosDirectoryEntry, DosFileAccess, DosFileSharing, DosHost, DosHostError, DosHostFile,
    DosHostSearch, DosSeekOrigin,
};
use guest_core::{OwnerId, PhysAddr};
use std::collections::BTreeSet;
use win16_abi::AccessRights;

#[derive(Default)]
struct TaskMidiHost {
    events: Vec<Win16HostMidiNotification>,
    retired: Vec<(Win16HostMidiDevice, u64, Disposition)>,
}

reject_dos_host_calls!(TaskMidiHost);
impl crate::RuntimeDdeHost for TaskMidiHost {
    fn win16_dde_abort(&mut self) -> crate::Win16DdeAbortReceipt {
        unreachable!()
    }
}
impl crate::RuntimeMciHost for TaskMidiHost {}
impl crate::RuntimeNetbiosHost for TaskMidiHost {}
impl RuntimeHost for TaskMidiHost {
    fn epoch_seconds(&self) -> i64 {
        unreachable!()
    }
    fn read_bios_key(&mut self) -> Result<KeyStroke, RuntimeError> {
        unreachable!()
    }
    fn render_text(&mut self, _: &ConsoleSnapshot) -> Result<(), RuntimeError> {
        unreachable!()
    }
    fn win16_initialize_user_queue(&mut self) -> Result<(), RuntimeError> {
        Ok(())
    }
    fn win16_bind_task_queue(
        &mut self,
        owner: OwnerId,
        _: u16,
        _: u64,
    ) -> Result<Option<Win16HostTaskQueue>, RuntimeError> {
        Ok(Some(Win16HostTaskQueue(u64::from(owner.0))))
    }
}

impl crate::RuntimeMidiHost for TaskMidiHost {
    fn win16_midi_peek_notification(
        &mut self,
    ) -> Result<Option<Win16HostMidiNotification>, RuntimeError> {
        Ok(self.events.first().cloned())
    }
    fn win16_midi_peek_notification_excluding(
        &mut self,
        deferred: &BTreeSet<Win16HostMidiDevice>,
    ) -> Result<Option<Win16HostMidiNotification>, RuntimeError> {
        Ok(self
            .events
            .iter()
            .find(|e| !deferred.contains(&e.device))
            .cloned())
    }
    fn win16_midi_ack_notification(
        &mut self,
        device: Win16HostMidiDevice,
        sequence: u64,
        disposition: Disposition,
    ) -> Result<(), RuntimeError> {
        let index = self.events.iter().position(|e| e.device == device).unwrap();
        assert_eq!(self.events[index].sequence, sequence);
        self.events.remove(index);
        self.retired.push((device, sequence, disposition));
        Ok(())
    }
}

fn add_device(
    state: &mut Win16State,
    task: Win16GuestTaskIdentity,
    guest: u16,
) -> Win16HostMidiNotification {
    // Both devices share a raw token value; only the full generation distinguishes them.
    let host = Win16HostMidiDevice {
        token: 1,
        generation: u64::from(guest),
    };
    state.midi.devices.push(MidiDeviceRecord {
        guest,
        direction: Win16HostMidiDirection::Input,
        host,
        callback: MidiCallbackRoute::Task(task),
        instance: 10,
        closing: false,
        reset_result: None,
        reset_failure_result: None,
        close_result: None,
        close_seen: false,
    });
    Win16HostMidiNotification {
        device: host,
        sequence: u64::from(guest),
        message: 0x3c3,
        parameter1: 0x773390,
        parameter2: 0,
        header: None,
        callback_instance: 10,
    }
}

#[test]
fn midi_polls_the_running_task_without_retiring_foreign_queue_fronts() {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\MIDI.NE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let first = state.current_midi_task_identity().unwrap();
    let other = OwnerId(2);
    state.tasks.create(other, Some(first.owner)).unwrap();
    let selector = state
        .selectors
        .alloc_block(
            PhysAddr(0x90000),
            16,
            AccessRights::read_write(),
            &runtime.memory,
        )
        .unwrap();
    state.task_handles.insert(other, selector.raw().0);
    let second = state.midi_task_identity(selector.raw().0).unwrap();
    let older = add_device(state, second, 1);
    let later = add_device(state, first, 2);
    let mut host = TaskMidiHost {
        events: vec![older.clone(), later.clone()],
        ..Default::default()
    };

    for (task, event) in [(first, &later), (second, &older)] {
        if state.tasks.current() != Some(task.owner) {
            state.tasks.dispatch(task.owner).unwrap();
        }
        let Some(Win16MidiNotificationTarget::Post {
            identity,
            notification,
        }) = state
            .poll_midi_notification_target(&mut runtime.memory, &mut host)
            .unwrap()
        else {
            panic!("current task's MIDI device must be eligible");
        };
        assert_eq!(identity.device, event.device);
        assert_eq!(
            notification.target,
            Win16GuestNotificationTarget::Task {
                owner: task.owner,
                guest_htask: task.handle,
                task_selector_generation: task.selector_generation,
                queue: Win16HostTaskQueue(u64::from(task.owner.0)),
            }
        );
        assert_eq!(notification.w_param, event.device.generation as u16);
        assert_eq!(notification.l_param, event.parameter1);
        // No USER post has run. Releasing the reservation retains both native events.
        state.cancel_midi_notification_target(identity).unwrap();
        assert_eq!(host.events, [older.clone(), later.clone()]);
        assert!(host.retired.is_empty());
    }
    state.tasks.dispatch(first.owner).unwrap();
    state.task_handles.remove(&second.owner);
    assert!(
        state
            .poll_midi_notification_target(&mut runtime.memory, &mut host)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        host.retired,
        [(
            older.device,
            older.sequence,
            Disposition::Cancelled(Win16HostMidiCancellationReason::TaskTargetRetired)
        )]
    );
    assert_eq!(host.events, [later]);
}

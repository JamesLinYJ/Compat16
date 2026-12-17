use crate::invocation::GuestExecution;

use super::*;
use crate::win16_runtime::test_support::{reject_dos_host_calls, tiny_ne_executable};
use crate::*;
use devices::{keyboard::KeyStroke, video::ConsoleSnapshot};
use dos_kernel::{
    DosDirectoryEntry, DosFileAccess, DosFileSharing, DosHost, DosHostError, DosHostFile,
    DosHostSearch, DosSeekOrigin,
};
use std::sync::Arc;

#[derive(Default)]
struct StrictHost {
    calls: Vec<(Win16ClassicDdeOperationIdentity, Win16HostClassicDdeCall)>,
    proofs: Vec<Win16HostClassicDdeSourceRetiredProof>,
    retired: Vec<u64>,
    begins: u64,
    omit_frame: bool,
    fail_ack: Option<u64>,
    replies: Vec<Win16HostClassicDdeCallbackReply>,
}

reject_dos_host_calls!(StrictHost);
impl RuntimeDdeHost for StrictHost {
    fn win16_dde_abort(&mut self) -> Win16DdeAbortReceipt {
        panic!("unexpected DDEML")
    }
}
impl RuntimeMciHost for StrictHost {}
impl RuntimeMidiHost for StrictHost {}
impl RuntimeNetbiosHost for StrictHost {}

fn callback(
    op: Win16ClassicDdeOperationIdentity,
    endpoint: Win16HostClassicDdeEndpoint,
    parents: Vec<Win16ClassicDdeOperationIdentity>,
) -> Win16HostClassicDdeStep {
    let callback = Win16HostCallback(50 + op.id.0);
    let frame = Win16HostClassicDdeCallbackFrame(70 + op.id.0);
    let event = Win16HostClassicDdeEvent {
        owner: op.owner,
        endpoint,
        worker_generation: op.worker_generation,
        event_id: Win16ClassicDdeEventId(90 + op.id.0),
        peer: Win16HostClassicDdePeer::GuestWindow(Win16HostWindow(17)),
        conversation: None,
        transaction: None,
        delivery: Win16ClassicDdeDeliveryKind::Synchronous {
            operation_id: op.id,
            callback,
            frame,
        },
        message: Win16ClassicDdeMessage::Initiate {
            application: Some(Win16ClassicDdeAtom::Integer(10)),
            topic: Some(Win16ClassicDdeAtom::Integer(20)),
        },
    };
    Win16HostClassicDdeStep::Callback(Arc::new(Win16HostClassicDdeCallbackStep {
        owner: op.owner,
        endpoint,
        worker_generation: op.worker_generation,
        operation_id: op.id,
        callback,
        frame,
        event,
        source: if parents.is_empty() {
            Win16ClassicDdeCallbackSource::ParkedUserWait
        } else {
            Win16ClassicDdeCallbackSource::HostOperation
        },
        causal_parents: parents,
    }))
}

impl RuntimeHost for StrictHost {
    fn epoch_seconds(&self) -> i64 {
        panic!("unexpected clock")
    }
    fn read_bios_key(&mut self) -> Result<KeyStroke, RuntimeError> {
        panic!("unexpected key")
    }
    fn render_text(&mut self, _: &ConsoleSnapshot) -> Result<(), RuntimeError> {
        panic!("unexpected video")
    }
    fn win16_global_find_atom(&mut self, _: Win16HostAtomName<'_>) -> Result<u16, RuntimeError> {
        Ok(0)
    }
    fn win16_classic_dde_begin(
        &mut self,
        call: Win16HostClassicDdeCall,
    ) -> Result<Win16HostClassicDdeStep, RuntimeError> {
        let owner = match &call {
            Win16HostClassicDdeCall::PollOwner { owner }
            | Win16HostClassicDdeCall::ForwardInitiateToChild { owner, .. }
            | Win16HostClassicDdeCall::ReplyInitiate { owner, .. } => *owner,
            _ => panic!("unexpected {call:?}"),
        };
        self.begins += 1;
        let operation = Win16ClassicDdeOperationIdentity {
            owner,
            id: Win16ClassicDdeOperationId(self.begins),
            worker_generation: 9,
        };
        self.calls.push((operation, call));
        Ok(Win16HostClassicDdeStep::Started(operation))
    }

    fn win16_classic_dde_resume(
        &mut self,
        resume: Win16HostClassicDdeResume,
    ) -> Result<Win16HostClassicDdeStep, RuntimeError> {
        let (op, call) = self.calls.last().unwrap().clone();
        assert_eq!(
            op, resume.operation,
            "an unacknowledged child still owns the native stack"
        );
        if let Some(reply) = resume.reply {
            assert_eq!(reply.operation_id, op.id);
            assert!(self.replies.iter().all(|r| r.operation_id != op.id));
            self.replies.push(reply);
            if op.id.0 == 1 {
                return Ok(Win16HostClassicDdeStep::Started(op));
            }
        }
        let replied = self.replies.iter().find(|r| r.operation_id == op.id);
        let result = match call {
            Win16HostClassicDdeCall::PollOwner { .. } => match replied {
                None => return Ok(callback(op, Win16HostClassicDdeEndpoint(11), vec![])),
                Some(reply) => Win16HostClassicDdeResult::CallbackResumed(reply.frame),
            },
            Win16HostClassicDdeCall::ForwardInitiateToChild {
                owner,
                parent,
                child,
                peer,
                ..
            } => {
                if replied.is_none() {
                    return Ok(callback(op, child, vec![self.calls[0].0]));
                }
                Win16HostClassicDdeResult::ForwardInitiateReturned {
                    owner,
                    parent,
                    child,
                    peer,
                    native_result: 0,
                }
            }
            Win16HostClassicDdeCall::ReplyInitiate {
                owner,
                endpoint,
                event_id,
                peer,
                accepted,
                application_atom,
                topic_atom,
                ..
            } => {
                assert!(accepted);
                Win16HostClassicDdeResult::InitiateReplied(
                    Win16HostClassicDdeInitiateReplyReceipt {
                        owner,
                        endpoint,
                        event_id,
                        peer,
                        accepted,
                        application_atom,
                        topic_atom,
                        native_result: Some(0),
                        conversation: Some(Win16ClassicDdeConversationId(19)),
                    },
                )
            }
            _ => unreachable!(),
        };
        let callbacks = replied
            .into_iter()
            .filter(|_| !(self.omit_frame && op.id.0 == 1))
            .map(|reply| Win16HostClassicDdeCallbackRetirement {
                callback: reply.callback,
                frame: reply.frame,
                event_id: reply.event_id,
                endpoint: reply.endpoint,
                peer: reply.peer,
                result: reply.result.clone(),
            })
            .collect();
        let proof = Win16HostClassicDdeSourceRetiredProof {
            operation: op,
            callbacks,
        };
        self.proofs.push(proof.clone());
        Ok(Win16HostClassicDdeStep::Complete {
            operation: op,
            result,
            source_retired: Arc::new(proof),
        })
    }

    fn win16_classic_dde_source_retirement_consumed(
        &mut self,
        proof: &Win16HostClassicDdeSourceRetiredProof,
    ) -> Result<(), RuntimeError> {
        assert_eq!(self.calls.last().unwrap().0, proof.operation);
        assert_eq!(self.proofs.last(), Some(proof));
        if self.fail_ack == Some(proof.operation.id.0) {
            self.fail_ack = None;
            return Err(RuntimeError::new(
                DiagnosticKind::HostFailure,
                "source acknowledgement retry",
            ));
        }
        self.retired.push(proof.operation.id.0);
        self.proofs.pop();
        self.calls.pop();
        Ok(())
    }
}

fn register_server(state: &mut Ole1ServerState, owner: guest_core::OwnerId) -> Ole1ServerHandle {
    state
        .register_server(
            owner,
            crate::win16_runtime::win16_ole1_server_state::ServerRegistration {
                class_name: b"Server".to_vec(),
                class_atom: 10,
                executable_atom: 12,
                server_far: 1,
                instance: 1,
                use_mode: Ole1ServerUse::Single,
                endpoint: Win16HostClassicDdeEndpoint(11),
                endpoint_worker_generation: 9,
                registered_server_value: b"OLE.EXE".to_vec(),
            },
        )
        .unwrap()
}

fn run_deferred_initiate(fail_ack: Option<u64>, omit_frame: bool) {
    let mut runtime = Runtime::load(&tiny_ne_executable(), &[], br"C:\OLE.EXE").unwrap();
    let state = runtime.win16.as_mut().unwrap();
    let owner = state.tasks.current().unwrap();
    let handle = register_server(&mut state.ole1_server_state, owner);
    let doc = state
        .ole1_server_state
        .register_document(
            owner,
            handle,
            (Win16HostClassicDdeEndpoint(13), 9),
            b"Doc".to_vec(),
            20,
            Some(1),
        )
        .unwrap();
    state.ole1_server_state.set_blocked(owner, handle).unwrap();
    let mut host = StrictHost {
        fail_ack,
        omit_frame,
        ..Default::default()
    };
    for _ in 0..3 {
        assert!(
            state
                .service_classic_dde_safe_point(
                    &mut runtime.cpu,
                    &mut runtime.dos,
                    &mut runtime.memory,
                    &mut host
                )
                .unwrap()
        );
    }
    assert!(
        !state
            .service_pending_classic_dde_work(
                &mut runtime.cpu,
                &mut runtime.dos,
                &mut runtime.memory,
                &mut host
            )
            .unwrap()
    );
    assert!(
        !state
            .service_classic_dde_safe_point(
                &mut runtime.cpu,
                &mut runtime.dos,
                &mut runtime.memory,
                &mut host
            )
            .unwrap()
    );
    let output = u32::from(runtime.cpu.regs.ss) << 16;
    let result = state.unblock_server_api(
        owner,
        handle.to_guest_long() as i32,
        output,
        GuestExecution {
            cpu: &mut runtime.cpu,
            dos: &mut runtime.dos,
            memory: &mut runtime.memory,
        },
        &mut host,
    );
    if matches!(fail_ack, Some(2 | 3)) {
        assert_eq!(result.unwrap_err().kind(), DiagnosticKind::HostFailure);
    } else {
        assert_eq!(result.unwrap(), u32::from(OLE_OK));
    }
    assert!(
        !state
            .ole1_server_state
            .has_deferred_classic_dde_event(owner, handle)
            .unwrap()
    );
    for _ in 0..12 {
        if state.classic_dde.operations.is_empty() {
            break;
        }
        let progress = state.service_pending_classic_dde_work(
            &mut runtime.cpu,
            &mut runtime.dos,
            &mut runtime.memory,
            &mut host,
        );
        if let Err(error) = progress {
            if omit_frame {
                assert_eq!(error.kind(), DiagnosticKind::InternalInvariant);
                assert_eq!(host.retired, [3, 2]);
                assert_eq!(host.calls.len(), 1);
                return;
            }
            assert_eq!(fail_ack, Some(1));
            assert_eq!(error.kind(), DiagnosticKind::HostFailure);
        }
    }
    assert!(!omit_frame, "missing parent callback receipt was accepted");
    assert!(host.calls.is_empty());
    assert_eq!(host.retired, [3, 2, 1]);
    assert_eq!(host.begins, 3);
    assert_eq!(host.replies.len(), 2);
    assert_eq!(
        state
            .ole1_server_state
            .document(owner, doc)
            .unwrap()
            .conversations
            .len(),
        1
    );
    assert_eq!(
        runtime.instructions, 0,
        "only DDE pump and API transitions were requested"
    );
}

#[test]
fn unblocked_forwarded_initiate_retires_child_then_parent_and_retries_exact_proof() {
    for failure in [None, Some(3), Some(2), Some(1)] {
        run_deferred_initiate(failure, false);
    }
}

#[test]
fn unblocked_parked_initiate_requires_its_exact_returned_callback() {
    run_deferred_initiate(None, true);
}

#[test]
fn restoring_another_event_preserves_the_in_flight_message_and_fifo_order() {
    let mut state = Ole1ServerState::new();
    let owner = guest_core::OwnerId(7);
    let handle = register_server(&mut state, owner);
    state.set_blocked(owner, handle).unwrap();
    let make_event = |id| {
        let op = Win16ClassicDdeOperationIdentity {
            owner,
            id: Win16ClassicDdeOperationId(id),
            worker_generation: 9,
        };
        let Win16HostClassicDdeStep::Callback(step) =
            callback(op, Win16HostClassicDdeEndpoint(11), vec![])
        else {
            unreachable!()
        };
        step
    };
    let first = make_event(1);
    let second = make_event(2);
    for step in [&first, &second] {
        state
            .defer_classic_dde_event(owner, &step.event, Arc::clone(step))
            .unwrap();
    }
    let entry = state
        .begin_unblock_classic_dde_event(owner, handle)
        .unwrap()
        .unwrap();
    assert_eq!(entry.step, first);
    let snapshot = state.server(owner, handle).unwrap().clone();
    assert_eq!(
        state.restore_unblock_classic_dde_event(owner, handle, second.event.event_id),
        Err(OLE_ERROR_PROTOCOL)
    );
    assert_eq!(state.server(owner, handle).unwrap(), &snapshot);

    state
        .restore_unblock_classic_dde_event(owner, handle, first.event.event_id)
        .unwrap();
    let restored = state.server(owner, handle).unwrap();
    assert!(restored.in_flight_deferred.is_none());
    assert!(!restored.processing_deferred_message);
    assert_eq!(restored.deferred_events.len(), 2);
    assert_eq!(restored.deferred_events[0].step, first);
    assert_eq!(restored.deferred_events[1].step, second);
}

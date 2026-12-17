//! Synchronous OLESVR effects and their independent classic DDE source receipts.
use super::*;
use crate::win16_runtime::win16_ole1_server_state::{
    Ole1ConversationBinding, Ole1TerminationTarget,
};
use crate::*;
use devices::{keyboard::KeyStroke, video::ConsoleSnapshot};
use dos_kernel::{
    DosDirectoryEntry, DosFileAccess, DosFileSharing, DosHost, DosHostError, DosHostFile,
    DosHostSearch, DosSeekOrigin,
};
use guest_core::OwnerId;
use std::sync::Arc;

const OWNER: OwnerId = OwnerId(1);
const ENDPOINT: Win16HostClassicDdeEndpoint = Win16HostClassicDdeEndpoint(17);
const PEER: Win16HostClassicDdePeer =
    Win16HostClassicDdePeer::Endpoint(Win16HostClassicDdeEndpoint(18));
const GENERATION: u64 = 7;

#[derive(Default)]
struct SourceHost {
    begins: u64,
    responses: u64,
    started_failure: bool,
    foreign_proof: bool,
    with_callback: bool,
    refuse_acks: u8,
    active: Option<(Win16ClassicDdeOperationIdentity, Win16HostClassicDdeResult)>,
    returned: Vec<Arc<Win16HostClassicDdeSourceRetiredProof>>,
    acknowledged: Vec<u64>,
    deleted_atoms: Vec<u16>,
}
crate::win16_runtime::test_support::reject_dos_host_calls!(SourceHost);
impl RuntimeDdeHost for SourceHost {
    fn win16_dde_abort(&mut self) -> Win16DdeAbortReceipt {
        panic!("unexpected DDEML abort")
    }
}
impl RuntimeMidiHost for SourceHost {}
impl RuntimeMciHost for SourceHost {}
impl RuntimeNetbiosHost for SourceHost {}
impl RuntimeHost for SourceHost {
    fn epoch_seconds(&self) -> i64 {
        panic!("unexpected clock")
    }
    fn read_bios_key(&mut self) -> Result<KeyStroke, RuntimeError> {
        panic!("unexpected keyboard")
    }
    fn render_text(&mut self, _: &ConsoleSnapshot) -> Result<(), RuntimeError> {
        panic!("unexpected display")
    }
    fn win16_global_delete_atom(&mut self, atom: u16) -> Result<(), RuntimeError> {
        assert!(!self.deleted_atoms.contains(&atom));
        self.deleted_atoms.push(atom);
        Ok(())
    }
    fn win16_classic_dde_begin(
        &mut self,
        call: Win16HostClassicDdeCall,
    ) -> Result<Win16HostClassicDdeStep, RuntimeError> {
        assert!(self.active.is_none());
        assert!(
            self.returned.is_empty(),
            "preceding callback-free operation still has an unconsumed source"
        );
        self.begins += 1;
        let (owner, result) = match call {
            Win16HostClassicDdeCall::CreateEndpoint { owner, .. } => {
                (owner, Win16HostClassicDdeResult::Endpoint(ENDPOINT))
            }
            Win16HostClassicDdeCall::Post {
                owner,
                endpoint,
                target,
                conversation,
                transaction,
                message: Win16ClassicDdeMessage::Terminate,
            } => (
                owner,
                Win16HostClassicDdeResult::Posted(Win16HostClassicDdePostReceipt {
                    owner,
                    endpoint,
                    peer: target,
                    conversation: Some(conversation),
                    message: WM_DDE_TERMINATE,
                    queued: true,
                    transfer: None,
                    transaction,
                }),
            ),
            Win16HostClassicDdeCall::RetireEndpoint { owner, endpoint } => (
                owner,
                Win16HostClassicDdeResult::Retired(Win16HostClassicDdeRetirementReceipt {
                    owner,
                    endpoint,
                    worker_generation: GENERATION,
                    retired: true,
                    pending_events: vec![],
                    retained_callbacks: vec![],
                    retained_transfers: vec![],
                }),
            ),
            other => panic!("unexpected classic DDE call {other:?}"),
        };
        let operation = Win16ClassicDdeOperationIdentity {
            owner,
            id: Win16ClassicDdeOperationId(self.begins),
            worker_generation: GENERATION,
        };
        self.active = Some((operation, result));
        Ok(Win16HostClassicDdeStep::Started(operation))
    }
    fn win16_classic_dde_resume(
        &mut self,
        resume: Win16HostClassicDdeResume,
    ) -> Result<Win16HostClassicDdeStep, RuntimeError> {
        let (operation, result) = self.active.take().unwrap();
        assert_eq!(resume.operation, operation);
        assert!(resume.reply.is_none());
        self.responses += 1;
        let mut proof = Win16HostClassicDdeSourceRetiredProof {
            operation,
            callbacks: Vec::new(),
        };
        if self.foreign_proof {
            proof.operation.worker_generation += 1;
        }
        if self.with_callback {
            proof.callbacks.push(Win16HostClassicDdeCallbackRetirement {
                callback: Win16HostCallback(2),
                frame: Win16HostClassicDdeCallbackFrame(3),
                event_id: Win16ClassicDdeEventId(4),
                endpoint: ENDPOINT,
                peer: PEER,
                result: Win16HostClassicDdeCallbackResult::Untranslated,
            });
        }
        let proof = Arc::new(proof);
        self.returned.push(Arc::clone(&proof));
        Ok(if self.started_failure {
            Win16HostClassicDdeStep::StartedFailure(Arc::new(Win16HostClassicDdeStartedFailure {
                operation,
                source_retired: proof,
                cause: Arc::new(RuntimeError::new(
                    DiagnosticKind::ResourceExhausted,
                    "test native failure",
                )),
            }))
        } else {
            Win16HostClassicDdeStep::Complete {
                operation,
                result,
                source_retired: proof,
            }
        })
    }
    fn win16_classic_dde_source_retirement_consumed(
        &mut self,
        proof: &Win16HostClassicDdeSourceRetiredProof,
    ) -> Result<(), RuntimeError> {
        assert_eq!(self.returned.last().map(Arc::as_ref), Some(proof));
        if self.refuse_acks != 0 {
            self.refuse_acks -= 1;
            return Err(RuntimeError::new(
                DiagnosticKind::HostFailure,
                "source not acknowledged yet",
            ));
        }
        self.returned.pop();
        self.acknowledged.push(proof.operation.id.0);
        Ok(())
    }
}

#[test]
fn ole1_sync_create_post_and_retire_consume_the_exact_returned_sources() {
    let mut state = Ole1ServerState::new();
    let mut host = SourceHost::default();
    let info = create_endpoint_checked(&mut state, OWNER, None, &mut host)
        .unwrap()
        .unwrap();
    assert_eq!(info, (ENDPOINT, GENERATION));
    assert!(host.acknowledged.is_empty());
    state.acknowledge_committed_sync_source(&mut host);
    let target = Ole1TerminationTarget::Server {
        handle: Ole1ServerHandle::from_guest_long(1),
        generation: 1,
        endpoint: ENDPOINT,
        worker_generation: GENERATION,
    };
    let binding = Ole1ConversationBinding {
        id: Win16ClassicDdeConversationId(42),
        generation: 1,
        peer: PEER,
    };
    post_termination_host_call(&mut state, OWNER, target, binding, &mut host).unwrap();
    assert_eq!(host.acknowledged, vec![1]);
    state.acknowledge_committed_sync_source(&mut host);
    let retired =
        retire_endpoint_receipt(&mut state, OWNER, ENDPOINT, GENERATION, &mut host).unwrap();
    assert!(retired_exact(OWNER, ENDPOINT, GENERATION, &retired));
    assert_eq!(host.acknowledged, vec![1, 2]);
    state.acknowledge_committed_sync_source(&mut host);
    assert_eq!(host.acknowledged, vec![1, 2, 3]);
    assert!(host.returned.is_empty());
}

#[test]
fn ole1_sync_retries_only_the_source_after_a_native_effect() {
    let mut state = Ole1ServerState::new();
    let mut host = SourceHost {
        refuse_acks: 2,
        ..Default::default()
    };
    assert_eq!(
        create_endpoint_checked(&mut state, OWNER, None, &mut host)
            .unwrap()
            .unwrap(),
        (ENDPOINT, GENERATION)
    );
    state.acknowledge_committed_sync_source(&mut host);
    assert!(state.needs_scheduler_progress());
    assert_eq!(host.returned.len(), 1);
    assert!(retire_endpoint_receipt(&mut state, OWNER, ENDPOINT, GENERATION, &mut host).is_err());
    assert_eq!((host.begins, host.responses), (1, 1));
    assert!(
        retire_endpoint_receipt(&mut state, OWNER, ENDPOINT, GENERATION, &mut host)
            .unwrap()
            .retired
    );
    state.acknowledge_committed_sync_source(&mut host);
    assert_eq!(host.acknowledged, vec![1, 2]);
    assert!(!state.needs_scheduler_progress());
}

#[test]
fn ole1_sync_native_failure_retains_its_cause_and_consumes_only_valid_proof() {
    for (foreign, callback) in [(false, false), (true, false), (false, true)] {
        let mut state = Ole1ServerState::new();
        let mut host = SourceHost {
            started_failure: true,
            foreign_proof: foreign,
            with_callback: callback,
            ..Default::default()
        };
        let error = create_endpoint_checked(&mut state, OWNER, None, &mut host).unwrap_err();
        if foreign || callback {
            assert_eq!(error.kind(), DiagnosticKind::InternalInvariant);
            assert_eq!(host.returned.len(), 1);
            assert!(host.acknowledged.is_empty());
        } else {
            assert_eq!(error.kind(), DiagnosticKind::ResourceExhausted);
            assert!(host.returned.is_empty());
            assert_eq!(host.acknowledged, vec![1]);
        }
    }
}

#[test]
fn ole1_sync_failed_source_ack_does_not_repost_a_committed_terminate() {
    let mut state = Ole1ServerState::new();
    let server = state
        .register_server(
            OWNER,
            crate::win16_runtime::win16_ole1_server_state::ServerRegistration {
                class_name: b"TEST".to_vec(),
                class_atom: 1,
                executable_atom: 2,
                server_far: 0x1000_0080,
                instance: 1,
                use_mode: Ole1ServerUse::Multi,
                endpoint: ENDPOINT,
                endpoint_worker_generation: GENERATION,
                registered_server_value: b"SERVER.EXE".to_vec(),
            },
        )
        .unwrap();
    let binding = Ole1ConversationBinding {
        id: Win16ClassicDdeConversationId(42),
        generation: 1,
        peer: PEER,
    };
    state
        .bind_server_document_conversation(OWNER, server, None, binding)
        .unwrap();
    state.mark_server_revoking(OWNER, server).unwrap();
    let posts = state.pending_termination_posts(OWNER, server).unwrap();
    assert_eq!(posts.len(), 1);
    let mut host = SourceHost {
        refuse_acks: 1,
        ..Default::default()
    };
    post_termination_exact(&mut state, OWNER, posts[0], &mut host).unwrap();
    assert!(
        state
            .pending_termination_posts(OWNER, server)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        (host.begins, host.responses, host.returned.len()),
        (1, 1, 1)
    );
    assert!(state.retry_sync_source_retirement(&mut host).unwrap());
    assert!(!state.retry_sync_source_retirement(&mut host).unwrap());
    assert_eq!((host.begins, host.responses), (1, 1));
    assert_eq!(host.acknowledged, [1]);
}

#[test]
fn ole1_sync_failed_retirement_ack_preserves_registry_commit_and_atom_deletions() {
    let mut state = Ole1ServerState::new();
    let server = state
        .register_server(
            OWNER,
            crate::win16_runtime::win16_ole1_server_state::ServerRegistration {
                class_name: b"TEST".to_vec(),
                class_atom: 1,
                executable_atom: 2,
                server_far: 0x1000_0080,
                instance: 1,
                use_mode: Ole1ServerUse::Multi,
                endpoint: ENDPOINT,
                endpoint_worker_generation: GENERATION,
                registered_server_value: b"SERVER.EXE".to_vec(),
            },
        )
        .unwrap();
    state.mark_server_revoking(OWNER, server).unwrap();
    let target = state.server_release_target(OWNER, server).unwrap();
    state
        .begin_release_completion(8, OWNER, target, OLE_OK)
        .unwrap();
    let mut host = SourceHost {
        refuse_acks: 1,
        ..Default::default()
    };
    assert_eq!(
        finish_server_release_completion_core(&mut state, 8, target, &mut host).unwrap(),
        Ole1ReleaseEndpointOutcome::Complete
    );
    assert!(state.server(OWNER, server).is_none());
    assert_eq!(
        (host.begins, host.responses, host.returned.len()),
        (1, 1, 1)
    );
    let mut deleted = host.deleted_atoms.clone();
    deleted.sort();
    assert_eq!(deleted, [1, 2]);
    assert!(state.retry_sync_source_retirement(&mut host).unwrap());
    assert_eq!(
        finish_server_release_completion_core(&mut state, 8, target, &mut host).unwrap(),
        Ole1ReleaseEndpointOutcome::Complete
    );
    assert_eq!((host.begins, host.responses), (1, 1));
    assert_eq!(host.acknowledged, [1]);
}

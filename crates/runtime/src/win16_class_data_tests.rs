//! Host-independent USER.129–132 service-gate and class-lifetime coverage.

#[path = "win16_dispatch_arrange_iconic_windows_tests.rs"]
mod arrange_iconic_windows_tests;

#[path = "win16_dispatch_set_parent_tests.rs"]
mod set_parent_tests;

#[path = "win16_dispatch_open_icon_tests.rs"]
mod open_icon_tests;

#[path = "win16_class_procedure_tests.rs"]
mod class_procedure_tests;

#[path = "win16_creation_class_procedure_tests.rs"]
mod creation_class_procedure_tests;

#[path = "win16_unregister_class_tests.rs"]
mod class_data_unregister_tests;

#[path = "win16_callback_class_retention_tests.rs"]
mod callback_class_retention_tests;

#[path = "win16_parent_callback_tests.rs"]
mod parent_callback_tests;

#[path = "win16_dispatch_system_colors_tests.rs"]
mod system_colors_tests;

use super::super::{ImportBinding, test_support::tiny_ne_executable, windows::WindowProcedure};
use crate::{
    Diagnostic, DiagnosticKind as Kind, Runtime, RuntimeError, RuntimeHost, Win16ClassBackground,
    Win16HostClass, Win16HostClassResource, Win16HostClassSpec, Win16HostCursor,
    Win16HostGdiObject, Win16HostIcon, Win16HostProcedure, Win16HostSystemClass,
    Win16HostSystemClassInfo, Win16HostWindow, Win16RegisteredClass,
};
use devices::{keyboard::KeyStroke, video::ConsoleSnapshot};
use dos_kernel::{
    DosDirectoryEntry, DosFileAccess, DosFileSharing, DosHost, DosHostError, DosHostFile,
    DosHostSearch, DosSeekOrigin,
};
use guest_core::Selector;
use win16_abi::{
    ExportLookupTarget, Win16ClassName, Win16ExportStackCleanup, Win16ResourceName,
    Win16ReturnKind, WndClass16, lookup_export,
};

#[derive(Clone, Copy, Default)]
enum HostResult {
    #[default]
    Success,
    Refused,
    Error,
}

#[derive(Default)]
struct ClassDataHost {
    registrations: Vec<(Win16HostClassSpec, Win16RegisteredClass)>,
    registration_result: HostResult,
    unregistrations: Vec<Win16HostClass>,
    unregistration_result: HostResult,
    class_resources: Vec<(Win16HostClass, Win16HostWindow, Win16HostClassResource)>,
    resource_attempts: usize,
    resource_result: HostResult,
    diagnostics: Vec<Kind>,
    atom_name: Option<(u16, Vec<u8>)>,
    dbcs_case: bool,
    unencodable_global: Option<u16>,
    subclass_window: Option<Win16HostWindow>,
    subclass_set_succeeded: bool,
    subclass_sources: Vec<std::sync::Arc<crate::Win16WindowSourceRetiredProof>>,
    subclass_consumed: Vec<u64>,
    subclass_callback_source: Option<crate::Win16NativeCallbackSource>,
    subclass_replies: Vec<crate::Win16WindowReply>,
}

impl DosHost for ClassDataHost {
    fn read_stdin(&mut self, _output: &mut [u8]) -> Result<usize, DosHostError> {
        panic!("unexpected host call")
    }
    fn try_read_stdin(&mut self) -> Result<Option<u8>, DosHostError> {
        panic!("unexpected host call")
    }
    fn write_stdout(&mut self, _input: &[u8]) -> Result<usize, DosHostError> {
        panic!("unexpected host call")
    }
    fn write_stderr(&mut self, _input: &[u8]) -> Result<usize, DosHostError> {
        panic!("unexpected host call")
    }
    fn flush_stdin(&mut self) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn file_create(&mut self, _path: &[u8], _attributes: u8) -> Result<DosHostFile, DosHostError> {
        panic!("unexpected host call")
    }
    fn file_open(
        &mut self,
        _path: &[u8],
        _access: DosFileAccess,
    ) -> Result<DosHostFile, DosHostError> {
        panic!("unexpected host call")
    }
    fn file_open_with_sharing(
        &mut self,
        _path: &[u8],
        _access: DosFileAccess,
        _sharing: DosFileSharing,
    ) -> Result<DosHostFile, DosHostError> {
        panic!("unexpected host call")
    }
    fn file_duplicate(&mut self, _file: DosHostFile) -> Result<DosHostFile, DosHostError> {
        panic!("unexpected host call")
    }
    fn file_close(&mut self, _file: DosHostFile) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn file_read(&mut self, _file: DosHostFile, _output: &mut [u8]) -> Result<usize, DosHostError> {
        panic!("unexpected host call")
    }
    fn file_write(&mut self, _file: DosHostFile, _input: &[u8]) -> Result<usize, DosHostError> {
        panic!("unexpected host call")
    }
    fn file_seek(
        &mut self,
        _file: DosHostFile,
        _offset: i32,
        _origin: DosSeekOrigin,
    ) -> Result<u32, DosHostError> {
        panic!("unexpected host call")
    }
    fn file_set_len(&mut self, _file: DosHostFile, _length: u32) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn file_delete(&mut self, _path: &[u8]) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn directory_create(&mut self, _path: &[u8]) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn directory_remove(&mut self, _path: &[u8]) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn directory_set_current(&mut self, _path: &[u8]) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn directory_get_current(
        &mut self,
        _drive: u8,
        _output: &mut [u8],
    ) -> Result<usize, DosHostError> {
        panic!("unexpected host call")
    }
    fn file_rename(&mut self, _old_path: &[u8], _new_path: &[u8]) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn file_get_attributes(&mut self, _path: &[u8]) -> Result<u8, DosHostError> {
        panic!("unexpected host call")
    }
    fn file_set_attributes(&mut self, _path: &[u8], _attributes: u8) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn directory_search_open(&mut self, _directory: &[u8]) -> Result<DosHostSearch, DosHostError> {
        panic!("unexpected host call")
    }
    fn directory_search_next(
        &mut self,
        _search: DosHostSearch,
    ) -> Result<Option<DosDirectoryEntry>, DosHostError> {
        panic!("unexpected host call")
    }
    fn directory_search_close(&mut self, _search: DosHostSearch) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn guest_code_page(&self) -> text_codec::CodePage {
        panic!("unexpected host call")
    }
    fn current_drive(&self) -> u8 {
        panic!("unexpected host call")
    }
    fn select_drive(&mut self, _drive: u8) -> Result<(), DosHostError> {
        panic!("unexpected host call")
    }
    fn logical_drive_count(&self) -> u8 {
        panic!("unexpected host call")
    }
}

impl RuntimeHost for ClassDataHost {
    fn win16_window_begin(
        &mut self,
        operation: crate::Win16WindowOperation,
    ) -> Result<crate::Win16WindowStep, RuntimeError> {
        let kind = operation.native_operation_kind();
        let native = self
            .subclass_window
            .expect("unexpected native USER operation");
        let previous = Win16HostProcedure(0x1234_5678_9abc_def0);
        let callback_message = match &operation {
            crate::Win16WindowOperation::Send { window, message } => {
                Some((*window, message.clone()))
            }
            crate::Win16WindowOperation::MessageCall(crate::Win16MessageCall::SendMessage {
                window,
                message: 0x100,
                w_param,
                l_param: crate::Win16MessageParam::Scalar(l_param),
                ..
            }) => Some((
                *window,
                crate::Win16HostMessage::Scalar {
                    kind: crate::Win16ScalarMessage::KeyDown,
                    w_param: *w_param,
                    l_param: *l_param,
                },
            )),
            _ => None,
        };
        if let Some((window, message)) = callback_message {
            assert_eq!(window, native);
            let operation_id =
                crate::Win16HostWindowOperationId(self.subclass_sources.len() as u64 + 1);
            self.subclass_sources
                .push(std::sync::Arc::new(crate::Win16WindowSourceRetiredProof {
                    operation: crate::Win16NativeWindowOperationProof { operation_id, kind },
                    worker_generation: 1,
                    state: crate::Win16NativeWindowOperationState::Returned,
                }));
            return Ok(crate::Win16WindowStep::Started {
                operation_id,
                worker_generation: 1,
                kind,
                step: Box::new(crate::Win16WindowStep::NativeSubclassCallback {
                    operation_id,
                    callback: crate::Win16HostCallback(operation_id.0),
                    window,
                    message,
                    source: self.subclass_callback_source.expect("test callback source"),
                }),
            });
        }
        let result = match operation {
            crate::Win16WindowOperation::QuerySubclassProcedure { window } => {
                assert_eq!(window, native);
                assert!(self.subclass_sources.is_empty());
                crate::Win16WindowResult::SubclassProcedure {
                    procedure: Some(previous),
                    instance: Some(0x2222),
                }
            }
            crate::Win16WindowOperation::SetProcedure {
                window,
                previous: actual,
                restore,
            } => {
                assert_eq!(window, native);
                assert_eq!(actual, previous);
                assert!(!restore);
                assert_eq!(self.subclass_sources.len(), 1);
                crate::Win16WindowResult::Procedure(self.subclass_set_succeeded.then_some(previous))
            }
            crate::Win16WindowOperation::WindowCall(crate::Win16WindowCall::GetClassName {
                window: crate::Win16WindowTarget::Mapped(window),
                ..
            }) => {
                assert_eq!(window, native);
                let (_, class) = self.registrations.last().unwrap();
                crate::Win16WindowResult::WindowCall(crate::Win16WindowCallResult::ClassName {
                    count: 0,
                    bytes: Vec::new(),
                    registered_class: Some(class.class),
                })
            }
            _ => panic!("unexpected subclass operation"),
        };
        let operation_id =
            crate::Win16HostWindowOperationId(self.subclass_sources.len() as u64 + 1);
        let proof = std::sync::Arc::new(crate::Win16WindowSourceRetiredProof {
            operation: crate::Win16NativeWindowOperationProof { operation_id, kind },
            worker_generation: 1,
            state: crate::Win16NativeWindowOperationState::Returned,
        });
        self.subclass_sources.push(proof.clone());
        Ok(crate::Win16WindowStep::Started {
            operation_id,
            worker_generation: 1,
            kind,
            step: Box::new(crate::Win16WindowStep::SourceRetired {
                proof,
                result: Box::new(crate::Win16WindowStep::Complete(result)),
            }),
        })
    }
    fn win16_window_resume(
        &mut self,
        reply: Option<crate::Win16WindowReply>,
    ) -> Result<crate::Win16WindowStep, RuntimeError> {
        let reply = reply.expect("native subclass callback reply");
        let proof = self.subclass_sources.last().cloned().ok_or_else(|| {
            RuntimeError::new(
                Kind::HostFailure,
                "test host has no active native subclass callback operation",
            )
        })?;
        assert_eq!(reply.callback.0, proof.operation.operation_id.0);
        let result = if proof.operation.kind == crate::Win16NativeWindowOperationKind::MessageCall {
            crate::Win16WindowResult::MessageCall(crate::Win16MessageCallResult::Long(
                reply.result.value as i32,
            ))
        } else {
            crate::Win16WindowResult::Message(Some(reply.result.clone()))
        };
        self.subclass_replies.push(reply);
        Ok(crate::Win16WindowStep::SourceRetired {
            proof,
            result: Box::new(crate::Win16WindowStep::Complete(result)),
        })
    }
    fn win16_window_source_retirement(
        &mut self,
        operation: crate::Win16NativeWindowOperationProof,
        worker_generation: u64,
    ) -> Result<Option<std::sync::Arc<crate::Win16WindowSourceRetiredProof>>, RuntimeError> {
        assert_eq!(worker_generation, 1);
        Ok(self
            .subclass_sources
            .iter()
            .find(|proof| proof.operation == operation)
            .cloned())
    }
    fn win16_window_source_retirement_consumed(
        &mut self,
        proof: &crate::Win16WindowSourceRetiredProof,
    ) -> Result<(), RuntimeError> {
        assert!(self.subclass_sources.iter().any(|known| **known == *proof));
        assert!(
            !self
                .subclass_consumed
                .contains(&proof.operation.operation_id.0)
        );
        self.subclass_consumed.push(proof.operation.operation_id.0);
        Ok(())
    }
    fn win16_ansi_lower_string(&mut self, source: &[u8]) -> Result<Vec<u8>, RuntimeError> {
        if self.dbcs_case {
            let mut lower = source.to_vec();
            let mut index = 0;
            while index < lower.len() {
                if lower[index] == 0x82 && index + 1 < lower.len() {
                    index += 2;
                } else {
                    lower[index] = lower[index].to_ascii_lowercase();
                    index += 1;
                }
            }
            return Ok(lower);
        }
        Ok(source.to_ascii_lowercase())
    }
    fn win16_register_window_class(
        &mut self,
        spec: Win16HostClassSpec,
    ) -> Result<Option<Win16RegisteredClass>, RuntimeError> {
        match self.registration_result {
            HostResult::Refused => return Ok(None),
            HostResult::Error => {
                return Err(RuntimeError::new(
                    Kind::HostFailure,
                    "test class registration failure",
                ));
            }
            HostResult::Success => {}
        }
        let sequence = self.registrations.len() as u16 + 1;
        let registered = Win16RegisteredClass {
            class: Win16HostClass(0x1234_5678_abcd_0000 + u64::from(sequence)),
            atom: 0xa000 + sequence,
        };
        self.registrations.push((spec, registered));
        Ok(Some(registered))
    }
    fn win16_unregister_window_class(
        &mut self,
        class: Win16HostClass,
    ) -> Result<bool, RuntimeError> {
        self.unregistrations.push(class);
        match self.unregistration_result {
            HostResult::Success => Ok(true),
            HostResult::Refused => Ok(false),
            HostResult::Error => Err(RuntimeError::new(
                Kind::HostFailure,
                "test class removal failure",
            )),
        }
    }
    fn win16_replace_class_resource(
        &mut self,
        class: Win16HostClass,
        window: Win16HostWindow,
        resource: Win16HostClassResource,
    ) -> Result<bool, RuntimeError> {
        assert!(
            self.registrations
                .iter()
                .any(|(_, registered)| registered.class == class),
            "class resource replacement must name a registered class"
        );
        self.resource_attempts += 1;
        match self.resource_result {
            HostResult::Refused => return Ok(false),
            HostResult::Error => {
                return Err(RuntimeError::new(
                    Kind::HostFailure,
                    "test class resource replacement failure",
                ));
            }
            HostResult::Success => {}
        }
        self.class_resources.push((class, window, resource));
        Ok(true)
    }
    fn win16_global_find_atom(
        &mut self,
        name: crate::Win16HostAtomName<'_>,
    ) -> Result<u16, RuntimeError> {
        let crate::Win16HostAtomName::String(bytes) = name else {
            return Ok(0);
        };
        Ok(self
            .atom_name
            .as_ref()
            .filter(|(_, native_name)| native_name.eq_ignore_ascii_case(bytes))
            .map_or(0, |(atom, _)| *atom))
    }
    fn win16_global_get_atom_name(
        &mut self,
        atom: u16,
        capacity: u16,
    ) -> Result<(Vec<u8>, u16), RuntimeError> {
        let Some((_, name)) = self.atom_name.as_ref().filter(|(id, _)| atom == *id) else {
            return Ok((Vec::new(), 0));
        };
        if capacity == 0 {
            return Ok((Vec::new(), 0));
        }
        // A native name may exist even when its leading DBCS character does not fit.
        let mut copied = name.len().min(usize::from(capacity - 1));
        if self.dbcs_case && copied == 1 && name.first() == Some(&0x81) {
            copied = 0;
        }
        let mut bytes = name[..copied].to_vec();
        bytes.push(0);
        Ok((bytes, copied as u16))
    }
    fn win16_query_global_atom_name(
        &mut self,
        atom: u16,
        capacity: u16,
    ) -> Result<Option<(Vec<u8>, u16)>, RuntimeError> {
        if self.unencodable_global == Some(atom) {
            return Ok(Some((vec![], 0)));
        }
        let name = self.win16_global_get_atom_name(atom, capacity)?;
        Ok((!name.0.is_empty()).then_some(name))
    }
    fn win16_ansi_next_probe(
        &mut self,
        source: &[u8],
    ) -> Result<crate::Win16AnsiNextProbe, RuntimeError> {
        use crate::Win16AnsiNextProbe::{Complete, NeedMore};
        match source {
            [] => Ok(NeedMore),
            [0x81] if self.dbcs_case => Ok(NeedMore),
            [0x81, _, ..] if self.dbcs_case => Ok(Complete(2)),
            _ => Ok(Complete(1)),
        }
    }
    fn win16_system_class_info(
        &mut self,
        class: Win16HostSystemClass,
    ) -> Result<Option<Win16HostSystemClassInfo>, RuntimeError> {
        Ok(Some(Win16HostSystemClassInfo {
            spec: Win16HostClassSpec {
                style: 0x2000,
                class_extra: 8,
                window_extra: if class == Win16HostSystemClass::Dialog {
                    30
                } else {
                    8
                },
                icon: None,
                cursor: None,
                background: None,
                system_class: Some(class),
            },
            procedure: Win16HostProcedure(0xffff_0123_4567_89ab),
        }))
    }
    fn report_diagnostic(&mut self, diagnostic: &Diagnostic) {
        self.diagnostics.push(diagnostic.kind());
    }
    fn epoch_seconds(&self) -> i64 {
        panic!("unexpected host call")
    }
    fn read_bios_key(&mut self) -> Result<KeyStroke, RuntimeError> {
        panic!("unexpected host call")
    }
    fn render_text(&mut self, _screen: &ConsoleSnapshot) -> Result<(), RuntimeError> {
        panic!("unexpected host call")
    }
}

impl crate::RuntimeDdeHost for ClassDataHost {
    fn win16_dde_abort(&mut self) -> crate::Win16DdeAbortReceipt {
        panic!("unexpected host call")
    }
}
impl crate::RuntimeMciHost for ClassDataHost {}
impl crate::RuntimeMidiHost for ClassDataHost {}
impl crate::RuntimeNetbiosHost for ClassDataHost {}

#[derive(Clone, Copy)]
struct Registered {
    class: Win16HostClass,
    atom: u16,
    info: WndClass16,
}

fn fixture() -> Runtime {
    Runtime::load(&tiny_ne_executable(), &[], br"C:\CLASSDATA.NE").unwrap()
}

fn class_info(runtime: &Runtime, extra: i16) -> WndClass16 {
    let state = runtime.win16.as_ref().unwrap();
    WndClass16 {
        style: 0x8123,
        lpfn_wnd_proc: (u32::from(runtime.cpu.regs.cs) << 16) | 0x20,
        cb_cls_extra: extra,
        cb_wnd_extra: 6,
        h_instance: state.modules.records[&state.modules.main].instance,
        ..WndClass16::default()
    }
}

fn register(
    runtime: &mut Runtime,
    host: &mut ClassDataHost,
    info: WndClass16,
    name: Win16ClassName,
) -> Registered {
    let atom = runtime
        .win16
        .as_mut()
        .unwrap()
        .register_class(
            info,
            name,
            Some(Win16ResourceName::Id(7)),
            &runtime.memory,
            host,
        )
        .unwrap();
    assert_ne!(atom, 0);
    let registered = host.registrations.last().unwrap().1;
    assert_eq!(atom, registered.atom);
    Registered {
        class: registered.class,
        atom,
        info,
    }
}

fn named_class(
    runtime: &mut Runtime,
    host: &mut ClassDataHost,
    name: &[u8],
    extra: i16,
) -> Registered {
    let info = class_info(runtime, extra);
    register(runtime, host, info, Win16ClassName::Name(name.to_vec()))
}

fn window(runtime: &mut Runtime, class: Registered, native: u64) -> u16 {
    let state = runtime.win16.as_mut().unwrap();
    let window = state
        .allocate_window_handle(Win16HostWindow(0xfedc_0000_0000 + native))
        .unwrap();
    state
        .initialize_window_data(
            window,
            Some(class.class),
            class.info.h_instance,
            false,
            Some(class.info.cb_wnd_extra as usize),
        )
        .unwrap();
    state.window_procedures.insert(
        window,
        WindowProcedure {
            class: class.class,
            address: class.info.lpfn_wnd_proc,
            instance: class.info.h_instance,
        },
    );
    window
}

// Install the physical Pascal frame and dispatch through the real import gate.
// The same helper covers window subclassing so no class test changes the
// procedure table in place to simulate SetWindowLong.
fn call(
    runtime: &mut Runtime,
    host: &mut ClassDataHost,
    ordinal: u16,
    window: u16,
    index: i16,
    value: Option<u32>,
) -> u32 {
    let (name, kind, argument_bytes, setter) = match ordinal {
        129 => (b"GetClassWord".as_slice(), Win16ReturnKind::Word, 4, false),
        130 => (b"SetClassWord".as_slice(), Win16ReturnKind::Word, 6, true),
        131 => (b"GetClassLong".as_slice(), Win16ReturnKind::Dword, 4, false),
        132 => (b"SetClassLong".as_slice(), Win16ReturnKind::Dword, 8, true),
        135 => (
            b"GetWindowLong".as_slice(),
            Win16ReturnKind::Dword,
            4,
            false,
        ),
        136 => (b"SetWindowLong".as_slice(), Win16ReturnKind::Dword, 8, true),
        _ => panic!("unexpected test export"),
    };
    assert_eq!(value.is_some(), setter);
    let descriptor = lookup_export(b"USER", ExportLookupTarget::Ordinal(ordinal)).unwrap();
    assert_eq!(
        descriptor.id,
        lookup_export(b"USER", ExportLookupTarget::Name(name))
            .unwrap()
            .id
    );
    assert_eq!(descriptor.return_kind, kind);
    let Win16ExportStackCleanup::Fixed(cleanup) = descriptor.stack_cleanup else {
        panic!("class data requires a fixed Pascal frame");
    };
    assert_eq!(cleanup.callee_pop_bytes, argument_bytes);
    assert_eq!(cleanup.caller_pop_bytes, 0);
    let return_cs = runtime.cpu.regs.cs;
    let return_ip = 0x12_u16;
    let stack = runtime.cpu.regs.sp();
    let mut bytes = Vec::from(return_ip.to_le_bytes());
    bytes.extend_from_slice(&return_cs.to_le_bytes());
    if let Some(value) = value {
        if kind == Win16ReturnKind::Word {
            bytes.extend_from_slice(&(value as u16).to_le_bytes());
        } else {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    bytes.extend_from_slice(&index.to_le_bytes());
    bytes.extend_from_slice(&window.to_le_bytes());
    assert_eq!(bytes.len(), usize::from(argument_bytes) + 4);
    let state = runtime.win16.as_mut().unwrap();
    let pointer = state
        .selectors
        .pointer_from_raw(Selector(runtime.cpu.regs.ss), stack)
        .unwrap();
    state
        .selectors
        .write(&mut runtime.memory, pointer, &bytes)
        .unwrap();
    let slot = state.bindings.len();
    state.bindings.push(ImportBinding::Supported(descriptor));
    runtime.cpu.regs.cs = state.gate_selector.0;
    runtime.cpu.regs.set_ip((slot * 2) as u16);
    runtime.cpu.regs.set_ax(0xa55a);
    runtime.cpu.regs.set_dx(0x5aa5);
    assert_eq!(
        state
            .dispatch(
                &mut runtime.cpu,
                &mut runtime.memory,
                &mut runtime.dos,
                host,
                0
            )
            .unwrap(),
        None
    );
    assert_eq!(
        (
            runtime.cpu.regs.cs,
            runtime.cpu.regs.ip(),
            runtime.cpu.regs.sp()
        ),
        (return_cs, return_ip, stack + bytes.len() as u16)
    );
    let result = if kind == Win16ReturnKind::Word {
        assert_eq!(runtime.cpu.regs.dx(), 0x5aa5, "WORD returns preserve DX");
        u32::from(runtime.cpu.regs.ax())
    } else {
        u32::from(runtime.cpu.regs.ax()) | (u32::from(runtime.cpu.regs.dx()) << 16)
    };
    // Reuse the caller's test stack area for the next independent invocation.
    runtime.cpu.regs.set_sp(stack);
    result
}

fn gap(
    runtime: &mut Runtime,
    host: &mut ClassDataHost,
    ordinal: u16,
    window: u16,
    index: i16,
    value: Option<u32>,
) {
    host.diagnostics.clear();
    assert_eq!(call(runtime, host, ordinal, window, index, value), 0);
    assert!(
        host.diagnostics.contains(&Kind::CompatibilityGap),
        "USER.{ordinal} at index {index} must report its unsupported contract"
    );
}

#[test]
fn class_data_shares_bytes_between_windows_but_not_registrations() {
    let mut runtime = fixture();
    let mut host = ClassDataHost::default();
    let first = named_class(&mut runtime, &mut host, b"First", 9);
    let second = named_class(&mut runtime, &mut host, b"Second", 9);
    let a = window(&mut runtime, first, 1);
    let b = window(&mut runtime, first, 2);
    let c = window(&mut runtime, second, 3);
    assert_eq!(call(&mut runtime, &mut host, 131, a, 1, None), 0);
    assert_eq!(
        call(&mut runtime, &mut host, 132, a, 1, Some(0x89ab_cdef)),
        0
    );
    assert_eq!(call(&mut runtime, &mut host, 129, b, 1, None), 0xcdef);
    assert_eq!(call(&mut runtime, &mut host, 129, b, 3, None), 0x89ab);
    assert_eq!(
        call(&mut runtime, &mut host, 130, b, 2, Some(0x1234)),
        0xabcd
    );
    assert_eq!(call(&mut runtime, &mut host, 131, a, 1, None), 0x8912_34ef);
    assert_eq!(
        call(&mut runtime, &mut host, 132, b, 1, Some(0xfedc_ba98)),
        0x8912_34ef
    );
    assert_eq!(call(&mut runtime, &mut host, 131, a, 1, None), 0xfedc_ba98);
    assert_eq!(call(&mut runtime, &mut host, 131, c, 1, None), 0);
    assert_eq!(call(&mut runtime, &mut host, 130, c, 1, Some(0x7654)), 0);
    assert_eq!(call(&mut runtime, &mut host, 131, a, 1, None), 0xfedc_ba98);
    assert!(host.diagnostics.is_empty());
}

#[test]
fn class_data_full_span_bounds_never_partially_modify_storage() {
    for length in [0, 1, 2, 3, 4, 5, 7] {
        let mut runtime = fixture();
        let mut host = ClassDataHost::default();
        let class = named_class(&mut runtime, &mut host, b"Bounds", length);
        let hwnd = window(&mut runtime, class, 1);
        let mut expected = vec![0_u8; length as usize];
        for offset in (0..=length + 1).chain(std::iter::once(i16::MAX)) {
            for (get, set, width, value) in [(129, 130, 2, 0xa1b2_u32), (131, 132, 4, 0xfedc_9876)]
            {
                let range = offset as usize..offset as usize + width;
                let old = expected.get(range.clone()).map_or(0, |bytes| {
                    let mut raw = [0; 4];
                    raw[..width].copy_from_slice(bytes);
                    u32::from_le_bytes(raw)
                });
                assert_eq!(call(&mut runtime, &mut host, get, hwnd, offset, None), old);
                assert_eq!(
                    call(&mut runtime, &mut host, set, hwnd, offset, Some(value)),
                    old
                );
                if let Some(bytes) = expected.get_mut(range) {
                    bytes.copy_from_slice(&value.to_le_bytes()[..width]);
                }
                for (index, bytes) in expected.windows(2).enumerate() {
                    assert_eq!(
                        call(&mut runtime, &mut host, 129, hwnd, index as i16, None),
                        u32::from(u16::from_le_bytes([bytes[0], bytes[1]]))
                    );
                }
            }
        }
    }
}

#[test]
fn class_data_signed_index_limit_checks_the_entire_access() {
    let mut runtime = fixture();
    let mut host = ClassDataHost::default();
    let class = named_class(&mut runtime, &mut host, b"Maximum", i16::MAX);
    let hwnd = window(&mut runtime, class, 1);
    assert_eq!(
        call(&mut runtime, &mut host, 132, hwnd, 32763, Some(0x1122_3344)),
        0
    );
    assert_eq!(
        call(&mut runtime, &mut host, 129, hwnd, 32765, None),
        0x1122
    );
    for offset in [32764, 32765, 32766, 32767] {
        assert_eq!(
            call(&mut runtime, &mut host, 132, hwnd, offset, Some(u32::MAX)),
            0
        );
        assert_eq!(call(&mut runtime, &mut host, 131, hwnd, offset, None), 0);
    }
    for offset in [32766, 32767] {
        assert_eq!(
            call(&mut runtime, &mut host, 130, hwnd, offset, Some(0xffff)),
            0
        );
        assert_eq!(call(&mut runtime, &mut host, 129, hwnd, offset, None), 0);
    }
    assert_eq!(
        call(&mut runtime, &mut host, 131, hwnd, 32763, None),
        0x1122_3344
    );
}

#[test]
fn class_data_metadata_returns_guest_resources_and_registration_atom() {
    let mut runtime = fixture();
    let mut host = ClassDataHost::default();
    let mut info = class_info(&runtime, 7);
    let icon = Win16HostIcon(0x1122_3344_5566_aa11);
    let cursor = Win16HostCursor(0x2233_4455_6677_bb22);
    let brush = Win16HostGdiObject(0x3344_5566_7788_cc33);
    let state = runtime.win16.as_mut().unwrap();
    info.h_icon = state.guest_images.allocate_icon(icon).unwrap().0;
    info.h_cursor = state.guest_images.allocate_cursor(cursor).unwrap();
    info.hbr_background = state.guest_gdi.allocate_object(brush).unwrap();
    host.atom_name = Some((0xc123, b"AtomNamedClass".to_vec()));
    let class = register(&mut runtime, &mut host, info, Win16ClassName::Atom(0xc123));
    assert_ne!(class.atom, 0xc123);
    let spec = host.registrations.last().unwrap().0;
    assert_eq!(spec.icon, Some(icon));
    assert_eq!(spec.cursor, Some(cursor));
    assert_eq!(spec.background, Some(Win16ClassBackground::Brush(brush)));
    let hwnd = window(&mut runtime, class, 1);
    for (index, expected) in [
        (-32, class.atom),
        (-26, info.style),
        (-20, 7),
        (-18, 6),
        (-14, info.h_icon),
        (-12, info.h_cursor),
        (-10, info.hbr_background),
    ] {
        assert_eq!(
            call(&mut runtime, &mut host, 129, hwnd, index, None),
            u32::from(expected)
        );
    }
    assert_eq!(
        call(&mut runtime, &mut host, 131, hwnd, -24, None),
        info.lpfn_wnd_proc
    );
    assert!(host.diagnostics.is_empty());
}

#[test]
fn class_data_system_color_background_keeps_guest_encoding() {
    let mut runtime = fixture();
    let mut host = ClassDataHost::default();
    let mut info = class_info(&runtime, 0);
    info.hbr_background = 31;
    let class = register(
        &mut runtime,
        &mut host,
        info,
        Win16ClassName::Name(b"Color".to_vec()),
    );
    assert_eq!(
        host.registrations.last().unwrap().0.background,
        Some(Win16ClassBackground::SystemColor(30))
    );
    let hwnd = window(&mut runtime, class, 1);
    assert_eq!(call(&mut runtime, &mut host, 129, hwnd, -10, None), 31);
}

#[test]
fn class_data_wndproc_remains_the_registered_procedure_after_window_subclassing() {
    let mut runtime = fixture();
    let mut host = ClassDataHost::default();
    let class = named_class(&mut runtime, &mut host, b"Subclass", 4);
    let first = window(&mut runtime, class, 1);
    let second = window(&mut runtime, class, 2);
    let subclass = (class.info.lpfn_wnd_proc & 0xffff_0000) | 0x60;
    assert_eq!(
        call(&mut runtime, &mut host, 136, first, -4, Some(subclass)),
        class.info.lpfn_wnd_proc
    );
    assert_eq!(
        call(&mut runtime, &mut host, 135, first, -4, None),
        subclass
    );
    for hwnd in [first, second] {
        assert_eq!(
            call(&mut runtime, &mut host, 131, hwnd, -24, None),
            class.info.lpfn_wnd_proc
        );
        assert_eq!(call(&mut runtime, &mut host, 129, hwnd, -24, None), 0x20);
    }
    assert_eq!(
        call(&mut runtime, &mut host, 135, second, -4, None),
        class.info.lpfn_wnd_proc
    );
    assert_eq!(
        runtime.win16.as_ref().unwrap().class_code_references(),
        vec![class.info.lpfn_wnd_proc]
    );
}

#[test]
fn class_data_uncommitted_fields_and_partial_writes_report_gaps() {
    let mut runtime = fixture();
    let mut host = ClassDataHost::default();
    let class = named_class(&mut runtime, &mut host, b"Unsupported", 4);
    let hwnd = window(&mut runtime, class, 1);
    assert_eq!(
        call(&mut runtime, &mut host, 132, hwnd, 0, Some(0x7654_3210)),
        0
    );
    // SetClassWord refuses the fields whose storage the registration already
    // committed, and narrows nothing: the two LONG fields have no WORD setter.
    // GCW_STYLE is a documented 16-bit setter and is covered below.
    for index in [-32, -24, -20, -18, -8, -1, i16::MIN] {
        gap(&mut runtime, &mut host, 130, hwnd, index, Some(0xffff));
    }
    for index in [-32, -26, -20, -18, -16, -14, -12, -10, -1, i16::MIN] {
        gap(&mut runtime, &mut host, 132, hwnd, index, Some(u32::MAX));
    }
    for index in [-1, i16::MIN] {
        gap(&mut runtime, &mut host, 129, hwnd, index, None);
        gap(&mut runtime, &mut host, 131, hwnd, index, None);
    }
    assert!(host.class_resources.is_empty());
    assert_eq!(
        call(&mut runtime, &mut host, 131, hwnd, 0, None),
        0x7654_3210
    );
    // Volume 2 SetClassWord replaces the whole GCW_STYLE word and returns the
    // previous word. The native class must accept that word before publication.
    let diagnostics = host.diagnostics.len();
    assert_eq!(
        call(&mut runtime, &mut host, 130, hwnd, -26, Some(0x00ab)),
        0x8123
    );
    assert_eq!(host.diagnostics.len(), diagnostics);
    assert_eq!(call(&mut runtime, &mut host, 129, hwnd, -26, None), 0x00ab);
    assert_eq!(
        host.class_resources.last().map(|entry| entry.2),
        Some(Win16HostClassResource::Style(0x00ab)),
    );
    // SetClassLong at the style index is the wrong width. It fails with zero
    // and must not truncate a long into the 16-bit style word.
    gap(&mut runtime, &mut host, 132, hwnd, -26, Some(0x1111_2222));
    assert_eq!(call(&mut runtime, &mut host, 129, hwnd, -26, None), 0x00ab);
    host.resource_result = HostResult::Refused;
    let published = host.class_resources.len();
    assert_eq!(
        call(&mut runtime, &mut host, 130, hwnd, -26, Some(0x1111)),
        0
    );
    assert_eq!(host.class_resources.len(), published);
    assert_eq!(call(&mut runtime, &mut host, 129, hwnd, -26, None), 0x00ab);
    host.resource_result = HostResult::Success;
}

#[test]
fn class_data_word_fields_do_not_invent_cross_width_long_access_semantics() {
    let mut runtime = fixture();
    let mut host = ClassDataHost::default();
    let module = runtime.win16.as_ref().unwrap().modules.main;
    let mut info = class_info(&runtime, 0);
    let icon = Win16HostIcon(0x1122_3344_5566_aa11);
    let cursor = Win16HostCursor(0x2233_4455_6677_bb22);
    let brush = Win16HostGdiObject(0x3344_5566_7788_cc33);
    let state = runtime.win16.as_mut().unwrap();
    info.h_icon = state.guest_images.allocate_icon(icon).unwrap().0;
    info.h_cursor = state.guest_images.allocate_cursor(cursor).unwrap();
    info.hbr_background = state.guest_gdi.allocate_object(brush).unwrap();
    let class = register(
        &mut runtime,
        &mut host,
        info,
        Win16ClassName::Name(b"Widths".to_vec()),
    );
    let hwnd = window(&mut runtime, class, 1);
    // A shared constant table does not make a LONG read a zero-extended WORD.
    // The documented WORD access works; cross-width access must report a gap.
    for (index, value) in [
        (-32, class.atom),
        (-26, info.style),
        (-20, 0),
        (-18, 6),
        (-16, module),
        (-14, info.h_icon),
        (-12, info.h_cursor),
        (-10, info.hbr_background),
    ] {
        let expected = u32::from(value);
        assert_eq!(
            call(&mut runtime, &mut host, 129, hwnd, index, None),
            expected,
            "GetClassWord reports field {index}"
        );
        gap(&mut runtime, &mut host, 131, hwnd, index, None);
    }
}

#[test]
fn class_data_setclassword_module_handle_reports_the_owner_without_replacing_it() {
    let mut runtime = fixture();
    let mut host = ClassDataHost::default();
    let class = named_class(&mut runtime, &mut host, b"Module", 0);
    let hwnd = window(&mut runtime, class, 1);
    let owner = runtime.win16.as_ref().unwrap().modules.main;
    assert_ne!(
        owner, class.info.h_instance,
        "the module handle must not be confused with its instance/data selector"
    );
    assert_eq!(
        call(&mut runtime, &mut host, 129, hwnd, -16, None),
        u32::from(owner)
    );
    // USER keeps its own refusal for this index, so a replacement reports the
    // current handle and leaves the class owner alone.
    for replacement in [0_u32, 0x4321, u32::MAX] {
        assert_eq!(
            call(&mut runtime, &mut host, 130, hwnd, -16, Some(replacement)),
            u32::from(owner)
        );
        assert_eq!(
            call(&mut runtime, &mut host, 129, hwnd, -16, None),
            u32::from(owner)
        );
    }
    assert!(host.class_resources.is_empty());
    assert!(host.diagnostics.is_empty());
}

#[test]
fn class_data_resource_replacement_publishes_the_guest_encoding_after_the_host_accepts() {
    let mut runtime = fixture();
    let mut host = ClassDataHost::default();
    let class = named_class(&mut runtime, &mut host, b"Resources", 0);
    let first = window(&mut runtime, class, 1);
    let second = window(&mut runtime, class, 2);
    let icon = Win16HostIcon(0x1122_3344_5566_aa11);
    let cursor = Win16HostCursor(0x2233_4455_6677_bb22);
    let brush = Win16HostGdiObject(0x3344_5566_7788_cc33);
    let (icon_handle, cursor_handle, brush_handle) = {
        let state = runtime.win16.as_mut().unwrap();
        (
            state.guest_images.allocate_icon(icon).unwrap().0,
            state.guest_images.allocate_cursor(cursor).unwrap(),
            state.guest_gdi.allocate_object(brush).unwrap(),
        )
    };
    assert_eq!(
        call(
            &mut runtime,
            &mut host,
            130,
            first,
            -14,
            Some(u32::from(icon_handle))
        ),
        0
    );
    assert_eq!(
        call(
            &mut runtime,
            &mut host,
            130,
            first,
            -12,
            Some(u32::from(cursor_handle))
        ),
        0
    );
    assert_eq!(
        call(
            &mut runtime,
            &mut host,
            130,
            first,
            -10,
            Some(u32::from(brush_handle))
        ),
        0
    );
    assert_eq!(
        call(&mut runtime, &mut host, 130, first, -10, Some(3)),
        u32::from(brush_handle)
    );
    // Class fields are shared: another window of the same class reports them.
    for (index, handle) in [
        (-14, u32::from(icon_handle)),
        (-12, u32::from(cursor_handle)),
        (-10, 3),
    ] {
        assert_eq!(
            call(&mut runtime, &mut host, 129, second, index, None),
            handle
        );
    }
    let native = Win16HostWindow(0xfedc_0000_0000 + 1);
    assert_eq!(
        host.class_resources,
        vec![
            (
                class.class,
                native,
                Win16HostClassResource::Icon(Some(icon))
            ),
            (
                class.class,
                native,
                Win16HostClassResource::Cursor(Some(cursor))
            ),
            (
                class.class,
                native,
                Win16HostClassResource::Background(Some(Win16ClassBackground::Brush(brush)))
            ),
            (
                class.class,
                native,
                Win16HostClassResource::Background(Some(Win16ClassBackground::SystemColor(2)))
            ),
        ]
    );
    // Clearing a field is a replacement too, and reports the previous handle.
    for (index, previous) in [
        (-14, u32::from(icon_handle)),
        (-12, u32::from(cursor_handle)),
        (-10, 3),
    ] {
        assert_eq!(
            call(&mut runtime, &mut host, 130, first, index, Some(0)),
            previous
        );
        assert_eq!(call(&mut runtime, &mut host, 129, first, index, None), 0);
    }
    assert!(host.class_resources.iter().skip(4).all(|entry| matches!(
        entry.2,
        Win16HostClassResource::Icon(None)
            | Win16HostClassResource::Cursor(None)
            | Win16HostClassResource::Background(None)
    )));
    assert_eq!(host.class_resources.len(), 7);
    assert!(host.diagnostics.is_empty());
}

#[test]
fn class_data_resource_replacement_publishes_nothing_the_host_refused() {
    let mut runtime = fixture();
    let mut host = ClassDataHost::default();
    let mut info = class_info(&runtime, 0);
    let icon = Win16HostIcon(0x1122_3344_5566_aa11);
    let state = runtime.win16.as_mut().unwrap();
    info.h_icon = state.guest_images.allocate_icon(icon).unwrap().0;
    let class = register(
        &mut runtime,
        &mut host,
        info,
        Win16ClassName::Name(b"Atomic".to_vec()),
    );
    let hwnd = window(&mut runtime, class, 1);
    let replacement = runtime
        .win16
        .as_mut()
        .unwrap()
        .guest_images
        .allocate_icon(Win16HostIcon(0x1122_3344_5566_bb22))
        .unwrap()
        .0;
    host.resource_result = HostResult::Refused;
    assert_eq!(
        call(
            &mut runtime,
            &mut host,
            130,
            hwnd,
            -14,
            Some(u32::from(replacement))
        ),
        0
    );
    assert_eq!(
        host.resource_attempts, 1,
        "a valid replacement must reach host refusal"
    );
    assert!(host.diagnostics.contains(&Kind::CompatibilityGap));
    assert!(host.class_resources.is_empty());
    host.diagnostics.clear();
    host.resource_result = HostResult::Error;
    let error = runtime
        .win16
        .as_mut()
        .unwrap()
        .access_class_data(
            win16_abi::Win16ClassDataRequest::SetClassWord {
                window: hwnd,
                index: -14,
                value: replacement,
            },
            &runtime.memory,
            &mut host,
        )
        .unwrap_err();
    assert_eq!(error.kind(), Kind::HostFailure);
    assert_eq!(
        host.resource_attempts, 2,
        "a valid replacement must reach host error"
    );
    host.resource_result = HostResult::Success;
    assert_eq!(
        call(&mut runtime, &mut host, 129, hwnd, -14, None),
        u32::from(info.h_icon)
    );
    let (cursor_handle, dc_handle) = {
        let state = runtime.win16.as_mut().unwrap();
        (
            state
                .guest_images
                .allocate_cursor(Win16HostCursor(0x3344))
                .unwrap(),
            state
                .guest_gdi
                .allocate_dc(crate::Win16HostDc(0x5566))
                .unwrap(),
        )
    };
    // A live handle of the wrong namespace is not interchangeable with the
    // requested image or brush, even when its numeric value is valid.
    for (index, handle) in [(-14, cursor_handle), (-12, info.h_icon), (-10, dc_handle)] {
        assert_eq!(
            call(
                &mut runtime,
                &mut host,
                130,
                hwnd,
                index,
                Some(u32::from(handle))
            ),
            0
        );
        assert_eq!(host.resource_attempts, 2);
        assert!(host.diagnostics.contains(&Kind::CompatibilityGap));
        host.diagnostics.clear();
    }
    // A guest handle with no owned resource has nothing to publish either.
    for (index, handle) in [(-14, 0x7777_u32), (-12, 0x7777), (-10, 0x7777)] {
        assert_eq!(
            call(&mut runtime, &mut host, 130, hwnd, index, Some(handle)),
            0
        );
        assert!(host.diagnostics.contains(&Kind::CompatibilityGap));
        host.diagnostics.clear();
    }
    assert!(host.class_resources.is_empty());
    assert_eq!(
        host.resource_attempts, 2,
        "invalid guest handles must not reach the host"
    );
    assert_eq!(
        call(&mut runtime, &mut host, 129, hwnd, -14, None),
        u32::from(info.h_icon)
    );
}

#[test]
fn class_data_resource_replacement_reaches_only_the_selected_windows_own_class() {
    let mut runtime = fixture();
    let mut host = ClassDataHost::default();
    let first = named_class(&mut runtime, &mut host, b"First", 0);
    let second = named_class(&mut runtime, &mut host, b"Second", 0);
    let a = window(&mut runtime, first, 1);
    let b = window(&mut runtime, second, 2);
    let icon = Win16HostIcon(0x44);
    let icon_handle = {
        let state = runtime.win16.as_mut().unwrap();
        state.guest_images.allocate_icon(icon).unwrap().0
    };
    assert_eq!(
        call(
            &mut runtime,
            &mut host,
            130,
            b,
            -14,
            Some(u32::from(icon_handle))
        ),
        0
    );
    assert_eq!(
        call(&mut runtime, &mut host, 129, b, -14, None),
        u32::from(icon_handle)
    );
    assert_eq!(
        call(&mut runtime, &mut host, 129, a, -14, None),
        0,
        "the other registration keeps its own class resources"
    );
    assert_eq!(
        host.class_resources,
        vec![(
            second.class,
            Win16HostWindow(0xfedc_0000_0000 + 2),
            Win16HostClassResource::Icon(Some(icon))
        )]
    );
    // A predefined class has no guest registration metadata to publish, but its
    // private native fields are still not reachable through this accessor.
    let state = runtime.win16.as_mut().unwrap();
    let builtin = state
        .resolve_window_class_for_create(0, &Win16ClassName::Name(b"BUTTON".to_vec()), &mut host)
        .unwrap()
        .unwrap();
    let button = state
        .allocate_window_handle(Win16HostWindow(0xb0b0))
        .unwrap();
    state
        .initialize_window_data(
            button,
            Some(builtin.host_class),
            builtin.instance,
            false,
            Some(8),
        )
        .unwrap();
    host.diagnostics.clear();
    assert_eq!(
        call(
            &mut runtime,
            &mut host,
            130,
            button,
            -14,
            Some(u32::from(icon_handle))
        ),
        0
    );
    assert!(host.diagnostics.contains(&Kind::CompatibilityGap));
    assert_eq!(host.class_resources.len(), 1);
}

#[test]
fn class_data_invalid_hwnds_return_zero_in_the_declared_register_width() {
    let mut runtime = fixture();
    let mut host = ClassDataHost::default();
    for hwnd in [0, 1, 0x7777, 0xfffe, 0xffff] {
        for index in [0, 1, -24, -26, i16::MAX] {
            for (ordinal, value) in [
                (129, None),
                (130, Some(0xffff)),
                (131, None),
                (132, Some(u32::MAX)),
            ] {
                assert_eq!(
                    call(&mut runtime, &mut host, ordinal, hwnd, index, value),
                    0
                );
            }
        }
    }
    assert!(host.registrations.is_empty());
}

#[test]
fn class_data_builtin_and_missing_class_storage_report_gaps() {
    let mut runtime = fixture();
    let mut host = ClassDataHost::default();
    let state = runtime.win16.as_mut().unwrap();
    let builtin = state
        .resolve_window_class_for_create(0, &Win16ClassName::Name(b"BUTTON".to_vec()), &mut host)
        .unwrap()
        .unwrap();
    let mut windows = Vec::new();
    for (native, class, initialize) in [
        (1, Some(builtin.host_class), true),
        (2, Some(Win16HostClass(0xdead_beef_1234_5678)), true),
        (3, None, true),
        (4, None, false),
    ] {
        let hwnd = state
            .allocate_window_handle(Win16HostWindow(native))
            .unwrap();
        if initialize {
            state
                .initialize_window_data(hwnd, class, builtin.instance, false, Some(8))
                .unwrap();
        }
        windows.push(hwnd);
    }
    assert_eq!(host.registrations.len(), 1);
    assert_eq!(
        host.registrations[0].0.system_class,
        Some(Win16HostSystemClass::Button)
    );
    for hwnd in windows {
        for index in [0, 1, 4, -24, -26, -32] {
            for (ordinal, value) in [
                (129, None),
                (130, Some(0x1234)),
                (131, None),
                (132, Some(0x5678_1234)),
            ] {
                gap(&mut runtime, &mut host, ordinal, hwnd, index, value);
            }
        }
    }
    assert_eq!(host.registrations.len(), 1);
    assert!(host.unregistrations.is_empty());
}

#[test]
fn class_data_last_window_retirement_preserves_bytes_and_reused_hwnd_changes_class() {
    let mut runtime = fixture();
    let mut host = ClassDataHost::default();
    let first = named_class(&mut runtime, &mut host, b"Retained", 4);
    let second = named_class(&mut runtime, &mut host, b"Replacement", 4);
    let hwnd = window(&mut runtime, first, 1);
    assert_eq!(
        call(&mut runtime, &mut host, 132, hwnd, 0, Some(0x1234_5678)),
        0
    );
    let state = runtime.win16.as_mut().unwrap();
    state.retire_window_handle(hwnd).unwrap();
    assert!(state.window_handles.is_empty());
    assert!(state.is_registered_class_atom(first.atom));
    state.next_window_handle = hwnd;
    let reused = window(&mut runtime, second, 2);
    assert_eq!(reused, hwnd);
    assert_eq!(call(&mut runtime, &mut host, 131, reused, 0, None), 0);
    assert_eq!(
        call(&mut runtime, &mut host, 129, reused, -32, None),
        u32::from(second.atom)
    );
    assert_eq!(
        call(&mut runtime, &mut host, 132, reused, 0, Some(0x8765_4321)),
        0
    );
    let recreated = window(&mut runtime, first, 3);
    assert_eq!(
        call(&mut runtime, &mut host, 131, recreated, 0, None),
        0x1234_5678
    );
    assert_eq!(
        call(&mut runtime, &mut host, 131, reused, 0, None),
        0x8765_4321
    );
}

#[test]
fn class_data_registration_failures_publish_no_class_or_storage() {
    for result in [HostResult::Refused, HostResult::Error] {
        let mut runtime = fixture();
        let mut host = ClassDataHost {
            registration_result: result,
            ..ClassDataHost::default()
        };
        let info = class_info(&runtime, 4);
        let state = runtime.win16.as_mut().unwrap();
        let registration = state.register_class(
            info,
            Win16ClassName::Name(b"Retry".to_vec()),
            None,
            &runtime.memory,
            &mut host,
        );
        match result {
            HostResult::Refused => assert_eq!(registration.unwrap(), 0),
            HostResult::Error => assert_eq!(registration.unwrap_err().kind(), Kind::HostFailure),
            HostResult::Success => unreachable!(),
        }
        assert_eq!(state.window_classes.entries().count(), 0);
        assert!(state.class_code_references().is_empty());
        host.registration_result = HostResult::Success;
        let class = named_class(&mut runtime, &mut host, b"Retry", 4);
        let hwnd = window(&mut runtime, class, 1);
        assert_eq!(call(&mut runtime, &mut host, 131, hwnd, 0, None), 0);
        assert_eq!(
            runtime
                .win16
                .as_ref()
                .unwrap()
                .window_classes
                .entries()
                .count(),
            1
        );
    }
}

#[test]
fn class_data_cleanup_failure_retains_bytes_and_successful_reregistration_zeroes_them() {
    for module_cleanup in [false, true] {
        for failure in [HostResult::Refused, HostResult::Error] {
            let mut runtime = fixture();
            let mut host = ClassDataHost::default();
            let class = named_class(&mut runtime, &mut host, b"Cleanup", 4);
            let hwnd = window(&mut runtime, class, 1);
            assert_eq!(
                call(&mut runtime, &mut host, 132, hwnd, 0, Some(0xabcd_1234)),
                0
            );
            host.unregistration_result = failure;
            let state = runtime.win16.as_mut().unwrap();
            if module_cleanup {
                // Automatic cleanup must not ask even a permissive host to
                // unregister while the runtime still owns a live window.
                state
                    .release_module_classes(&[state.modules.main], &mut host)
                    .unwrap();
                assert!(host.unregistrations.is_empty());
                state.retire_window_handle(hwnd).unwrap();
            }
            let result = if module_cleanup {
                state.release_module_classes(&[state.modules.main], &mut host)
            } else {
                state.close_classes(&mut host)
            };
            if module_cleanup && matches!(failure, HostResult::Refused) {
                result.unwrap();
            } else {
                assert_eq!(result.unwrap_err().kind(), Kind::HostFailure);
            }
            assert!(state.is_registered_class_atom(class.atom));
            assert_eq!(
                state.class_code_references(),
                vec![class.info.lpfn_wnd_proc]
            );
            assert_eq!(
                state
                    .window_classes
                    .guest_class_extra_mut(class.class)
                    .unwrap(),
                &0xabcd_1234u32.to_le_bytes()
            );
            if !module_cleanup {
                assert_eq!(
                    call(&mut runtime, &mut host, 131, hwnd, 0, None),
                    0xabcd_1234
                );
                runtime
                    .win16
                    .as_mut()
                    .unwrap()
                    .retire_window_handle(hwnd)
                    .unwrap();
            }
            host.unregistration_result = HostResult::Success;
            let state = runtime.win16.as_mut().unwrap();
            if module_cleanup {
                state
                    .release_module_classes(&[state.modules.main], &mut host)
                    .unwrap();
            } else {
                state.close_classes(&mut host).unwrap();
            }
            assert!(!state.is_registered_class_atom(class.atom));
            assert_eq!(state.window_classes.entries().count(), 0);
            assert!(state.class_code_references().is_empty());
            assert_eq!(host.unregistrations, vec![class.class, class.class]);
            let replacement = named_class(&mut runtime, &mut host, b"Cleanup", 4);
            assert_ne!(replacement.class, class.class);
            let recreated = window(&mut runtime, replacement, 2);
            assert_eq!(call(&mut runtime, &mut host, 131, recreated, 0, None), 0);
        }
    }
}

#[path = "win16_dispatch_close_window_tests.rs"]
mod close_window_tests;

#[path = "win16_dispatch_set_window_text_tests.rs"]
mod set_window_text_tests;

#[path = "win16_dispatch_flash_window_tests.rs"]
mod flash_window_tests;

#[test]
fn global_find_atom_uses_a_live_global_name_before_the_guest_class_alias() {
    let mut runtime = fixture();
    let mut host = ClassDataHost::default();
    let info = class_info(&runtime, 0);
    let class = register(
        &mut runtime,
        &mut host,
        info,
        Win16ClassName::Name(b"DdePop1".to_vec()),
    );
    let state = runtime.win16.as_ref().unwrap();
    let native = 0xd123;
    assert_ne!(class.atom, native);
    // A native application may add or delete the public name while the class lives.
    for (public_name, expected) in [
        (None, class.atom),
        (Some((native, b"DDEPOP1".to_vec())), native),
        (Some((native, b"Other".to_vec())), class.atom),
        (None, class.atom),
    ] {
        host.atom_name = public_name;
        assert_eq!(
            state
                .global_find_atom(
                    win16_abi::Win16AtomName::String(b"DdePop1".to_vec()),
                    &mut host,
                )
                .unwrap(),
            expected
        );
    }
}

#[test]
fn global_get_atom_name_returns_the_live_global_spelling_before_the_class_fallback() {
    let mut runtime = fixture();
    let mut host = ClassDataHost::default();
    let class = named_class(&mut runtime, &mut host, b"ProbeClass", 0);
    let state = runtime.win16.as_ref().unwrap();
    let pointer = state
        .selectors
        .pointer_from_raw(Selector(runtime.cpu.regs.ds), 0x20)
        .unwrap();
    for (name, capacity, expected) in [
        (Some(b"pROBEcLASS".as_slice()), 16, b"pROBEcLASS".as_slice()),
        (Some(b"SecondName".as_slice()), 5, b"Seco".as_slice()),
        (None, 16, b"ProbeClass".as_slice()),
        (Some([0x81, 0x40].as_slice()), 2, b"".as_slice()),
    ] {
        host.atom_name = name.map(|name| (class.atom, name.to_vec()));
        host.dbcs_case = true;
        let mut buffer = [0xcc; 18];
        state
            .selectors
            .write(&mut runtime.memory, pointer, &buffer)
            .unwrap();
        let count = state
            .global_get_atom_name(
                class.atom,
                Some(win16_abi::Win16OutputBuffer { pointer, capacity }),
                &mut runtime.memory,
                &mut host,
            )
            .unwrap();
        assert_eq!(usize::from(count), expected.len());
        state
            .selectors
            .read(&runtime.memory, pointer, &mut buffer)
            .unwrap();
        assert_eq!(&buffer[..expected.len()], expected);
        assert_eq!(buffer[expected.len()], 0);
        assert!(
            buffer[expected.len() + 1..]
                .iter()
                .all(|byte| *byte == 0xcc)
        );
        assert_eq!(
            state.registered_class_name(class.atom),
            Some(b"ProbeClass".as_slice())
        );
    }
    host.unencodable_global = Some(class.atom);
    let mut output = [0xcc; 18];
    state
        .selectors
        .write(&mut runtime.memory, pointer, &output)
        .unwrap();
    assert_eq!(
        state
            .global_get_atom_name(
                class.atom,
                Some(win16_abi::Win16OutputBuffer {
                    pointer,
                    capacity: 16,
                }),
                &mut runtime.memory,
                &mut host
            )
            .unwrap(),
        0
    );
    state
        .selectors
        .read(&runtime.memory, pointer, &mut output)
        .unwrap();
    assert_eq!(output, [0xcc; 18]);
}

#[test]
fn global_get_atom_name_class_fallback_clips_at_ansi_boundaries() {
    let mut runtime = fixture();
    let mut host = ClassDataHost {
        dbcs_case: true,
        ..ClassDataHost::default()
    };
    let name = [b'X', 0x81, 0x61, b'Y', 0x81, 0x40];
    let class = named_class(&mut runtime, &mut host, &name, 0);
    let state = runtime.win16.as_ref().unwrap();
    let pointer = state
        .selectors
        .pointer_from_raw(Selector(runtime.cpu.regs.ds), 0x20)
        .unwrap();
    for (capacity, expected) in [
        (0, 0),
        (1, 0),
        (2, 1),
        (3, 1),
        (4, 3),
        (5, 4),
        (6, 4),
        (7, 6),
        (8, 6),
    ] {
        let mut buffer = [0xcc; 9];
        state
            .selectors
            .write(&mut runtime.memory, pointer, &buffer)
            .unwrap();
        assert_eq!(
            state
                .global_get_atom_name(
                    class.atom,
                    Some(win16_abi::Win16OutputBuffer { pointer, capacity }),
                    &mut runtime.memory,
                    &mut host
                )
                .unwrap(),
            expected as u16
        );
        state
            .selectors
            .read(&runtime.memory, pointer, &mut buffer)
            .unwrap();
        assert_eq!(&buffer[..expected], &name[..expected]);
        if capacity != 0 {
            assert_eq!(buffer[expected], 0);
        }
        let untouched = expected + usize::from(capacity != 0);
        assert!(buffer[untouched..].iter().all(|&b| b == 0xcc));
    }
}

#[test]
fn global_get_atom_name_and_get_class_name_choose_their_own_domains_on_collision() {
    let mut runtime = fixture();
    let mut host = ClassDataHost {
        dbcs_case: true,
        ..ClassDataHost::default()
    };
    let class = named_class(&mut runtime, &mut host, &[b'X', 0x81, 0x61, b'Y'], 0);
    let hwnd = window(&mut runtime, class, 2);
    let state = runtime.win16.as_mut().unwrap();
    host.subclass_window = state.window_handles.get(&hwnd).copied();
    host.atom_name = Some((class.atom, b"Public".to_vec()));
    let ds = runtime.cpu.regs.ds;
    let output = state
        .selectors
        .pointer_from_raw(Selector(ds), 0x20)
        .unwrap();
    // GetClassName takes a window, a FAR output and a signed capacity.
    let descriptor = lookup_export(b"USER", ExportLookupTarget::Name(b"GetClassName")).unwrap();
    let slot = state.bindings.len();
    state.bindings.push(ImportBinding::Supported(descriptor));
    let cs = runtime.cpu.regs.cs;
    let sp = runtime.cpu.regs.sp();
    for (capacity, expected) in [(3, b"X".as_slice()), (4, [b'X', 0x81, 0x61].as_slice())] {
        let mut output_bytes = [0xcc; 8];
        state
            .selectors
            .write(&mut runtime.memory, output, &output_bytes)
            .unwrap();
        let frame: Vec<u8> = [0x12, cs, capacity, 0x20, ds, hwnd]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        let stack = state
            .selectors
            .pointer_from_raw(Selector(runtime.cpu.regs.ss), sp)
            .unwrap();
        state
            .selectors
            .write(&mut runtime.memory, stack, &frame)
            .unwrap();
        runtime.cpu.regs.set_sp(sp);
        runtime.cpu.regs.cs = state.gate_selector.0;
        runtime.cpu.regs.set_ip((slot * 2) as u16);
        assert_eq!(
            state
                .dispatch(
                    &mut runtime.cpu,
                    &mut runtime.memory,
                    &mut runtime.dos,
                    &mut host,
                    0
                )
                .unwrap(),
            None
        );
        assert_eq!(runtime.cpu.regs.ax(), expected.len() as u16);
        assert_eq!(runtime.cpu.regs.sp(), sp + frame.len() as u16);
        state
            .selectors
            .read(&runtime.memory, output, &mut output_bytes)
            .unwrap();
        assert_eq!(&output_bytes[..expected.len()], expected);
        assert_eq!(output_bytes[expected.len()], 0);
        assert!(
            output_bytes[expected.len() + 1..]
                .iter()
                .all(|&byte| byte == 0xcc)
        );
    }
    assert_eq!(
        state
            .global_get_atom_name(
                class.atom,
                Some(win16_abi::Win16OutputBuffer {
                    pointer: output,
                    capacity: 7,
                }),
                &mut runtime.memory,
                &mut host
            )
            .unwrap(),
        6
    );
    let mut public = [0; 7];
    state
        .selectors
        .read(&runtime.memory, output, &mut public)
        .unwrap();
    assert_eq!(&public, b"Public\0");
}

#[test]
fn class_data_wc_dialog_atom_and_name_return_one_callable_guest_procedure() {
    let mut runtime = fixture();
    let mut host = ClassDataHost::default();
    let state = runtime.win16.as_mut().unwrap();
    let output = (u32::from(runtime.cpu.regs.ds) << 16) | 0x20;
    let pointer = state.selectors.pointer_from_far(output).unwrap();
    let sentinel = [0xa5; WndClass16::SIZE];
    let user = state.modules.by_name(b"USER").unwrap();
    let mut first = None;
    for name in [
        Win16ClassName::Atom(0x8002),
        Win16ClassName::Name(b"#32770".to_vec()),
    ] {
        state
            .selectors
            .write(&mut runtime.memory, pointer, &sentinel)
            .unwrap();
        assert_eq!(
            state
                .get_class_info(0, name.clone(), output, &mut runtime.memory, &mut host)
                .unwrap(),
            1
        );
        let mut actual = [0; WndClass16::SIZE];
        state
            .selectors
            .read(&runtime.memory, pointer, &mut actual)
            .unwrap();
        let wc = WndClass16::decode(&actual);
        assert_eq!(wc.h_instance, state.modules.records[&user].instance);
        assert_eq!(wc.cb_wnd_extra, 30);
        assert_eq!(
            (wc.lpsz_menu_name, wc.lpsz_class_name),
            (0xa5a5_a5a5, 0xa5a5_a5a5)
        );
        assert_eq!(
            state.native_procedure_for_address(wc.lpfn_wnd_proc),
            Some(Win16HostProcedure(0xffff_0123_4567_89ab))
        );
        assert_eq!(*first.get_or_insert(wc), wc);
        let class = state
            .resolve_window_class_for_create(0, &name, &mut host)
            .unwrap()
            .unwrap();
        assert_eq!(class.system_kind, Some(Win16HostSystemClass::Dialog));
        assert_eq!(class.window_extra_bytes, 30);
        assert_eq!(class.host_class, host.registrations[0].1.class);
    }
    assert_eq!(host.registrations.len(), 1);
    assert_eq!(
        host.registrations[0].0.system_class,
        Some(Win16HostSystemClass::Dialog)
    );
}

#[test]
fn class_data_wc_dialog_rejects_other_atoms_and_respects_local_class_precedence() {
    let mut runtime = fixture();
    let mut host = ClassDataHost::default();
    let class = named_class(&mut runtime, &mut host, b"#32770", 4);
    let state = runtime.win16.as_mut().unwrap();
    let output = (u32::from(runtime.cpu.regs.ds) << 16) | 0x20;
    let pointer = state.selectors.pointer_from_far(output).unwrap();
    let sentinel = [0xa5; WndClass16::SIZE];
    state
        .selectors
        .write(&mut runtime.memory, pointer, &sentinel)
        .unwrap();
    for name in [
        Win16ClassName::Atom(0x8001),
        Win16ClassName::Atom(0x8003),
        Win16ClassName::Name(b"#32770x".to_vec()),
    ] {
        assert_eq!(
            state
                .get_class_info(0, name, output, &mut runtime.memory, &mut host)
                .unwrap(),
            0
        );
    }
    let mut actual = [0; WndClass16::SIZE];
    state
        .selectors
        .read(&runtime.memory, pointer, &mut actual)
        .unwrap();
    assert_eq!(actual, sentinel);
    assert_eq!(
        state
            .get_class_info(
                class.info.h_instance,
                Win16ClassName::Name(b"#32770".to_vec()),
                output,
                &mut runtime.memory,
                &mut host
            )
            .unwrap(),
        1
    );
    state
        .selectors
        .read(&runtime.memory, pointer, &mut actual)
        .unwrap();
    assert_eq!(
        WndClass16::decode(&actual).lpfn_wnd_proc,
        class.info.lpfn_wnd_proc
    );
    assert_eq!(host.registrations.len(), 1);
    assert_eq!(host.registrations[0].0.system_class, None);
}

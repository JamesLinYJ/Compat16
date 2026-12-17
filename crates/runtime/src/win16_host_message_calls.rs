//! Typed native USER calls for Win16 messages, input state, timers and focus.
//!
//! The worker owns USER queue/thread semantics and native handles. This
//! protocol carries only checked window tokens, copied scalar data, and
//! guest-bit values kept numeric for a verified guest WndProc or the current
//! task's thread queue.

use crate::win16_runtime::guest_ranges::GuestOutputRange;
use crate::{Win16HostClass, Win16HostWindow, Win16MessageParam, Win16ScalarMessage};

/// A system-assigned registered message number returned by USER.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Win16RegisteredMessageId(u16);

impl Win16RegisteredMessageId {
    pub(crate) const fn from_result(value: u16) -> Option<Self> {
        if value >= 0xc000 {
            Some(Self(value))
        } else {
            None
        }
    }

    pub(crate) fn registered_zero(
        receipts: &std::collections::BTreeSet<Self>,
        number: u16,
        w_param: u16,
        l_param: u32,
    ) -> Option<Self> {
        if w_param != 0 || l_param != 0 {
            return None;
        }
        let id = Self::from_result(number)?;
        receipts.get(&id).copied()
    }

    pub const fn get(self) -> u16 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Win16RegisteredMessageTarget {
    Window(Win16HostWindow),
    Broadcast,
}

/// Global application and topic string atoms in a synchronous USER DDE handshake.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Win16DdeAtomPair {
    pub application: u16,
    pub topic: u16,
}

impl Win16DdeAtomPair {
    pub const fn is_request(self) -> bool {
        (self.application == 0 || self.application >= 0xc000)
            && (self.topic == 0 || self.topic >= 0xc000)
    }

    pub const fn accepts(self, reply: Self) -> bool {
        reply.application >= 0xc000
            && reply.topic >= 0xc000
            && (self.application == 0 || self.application == reply.application)
            && (self.topic == 0 || self.topic == reply.topic)
    }
}

/// Correlation of a DATA or negative ACK with an earlier WM_DDE_REQUEST.
/// The reply can contain a new global atom number for the same item name.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Win16DdeRequestMatch {
    pub transfer: crate::Win16ClassicDdeTransferId,
    pub original_item: u16,
}

/// A USER operation executed on the dedicated native window thread.
#[derive(Clone, Debug)]
pub enum Win16MessageCall {
    PostDdeUnadvise {
        window: Win16HostWindow,
        sender: Win16HostWindow,
        item: u16,
        format: u16,
    },
    PostDdeRequest {
        window: Win16HostWindow,
        sender: Win16HostWindow,
        item: u16,
        format: u16,
    },
    /// DATA response carrying the server worker's exact received-request receipt.
    PostDdeRequestResponse {
        window: Win16HostWindow,
        sender: Win16HostWindow,
        item: u16,
        bytes: Vec<u8>,
        request: Win16DdeRequestMatch,
    },
    /// None carries a warm notification. Some contains a complete shared DDEDATA snapshot.
    PostDdeData {
        window: Win16HostWindow,
        sender: Win16HostWindow,
        item: u16,
        bytes: Option<Vec<u8>>,
    },
    /// Complete Win16 DDEPOKE block, including its inline value and allocation padding.
    PostDdePoke {
        window: Win16HostWindow,
        sender: Win16HostWindow,
        item: u16,
        bytes: Vec<u8>,
    },
    /// Full GlobalSize bytes of a shared Win16 DDEADVISE options block.
    PostDdeAdvise {
        window: Win16HostWindow,
        sender: Win16HostWindow,
        item: u16,
        options: Vec<u8>,
    },
    /// Receive pending sent messages for this exact task without removing a
    /// posted message, then offer the native thread's remaining time slice.
    Yield {
        task_queue: crate::Win16HostTaskQueue,
    },
    /// Only an explicit HWND_BROADCAST is represented by an absent server.
    DdeInitiate {
        server: Option<Win16HostWindow>,
        client: Win16HostWindow,
        atoms: Win16DdeAtomPair,
    },
    DdeInitiateAck {
        client: Win16HostWindow,
        server: Win16HostWindow,
        atoms: Win16DdeAtomPair,
    },
    /// HWND_BROADCAST is an explicit target, never an opaque window token.
    /// Scalar broadcasts use only messages with a checked scalar layout.
    SendBroadcast {
        kind: Win16ScalarMessage,
        w_param: u16,
        l_param: u32,
    },
    PostBroadcast {
        kind: Win16ScalarMessage,
        w_param: u16,
        l_param: u32,
    },
    /// WM_HSCROLL or WM_VSCROLL to HWND_BROADCAST. A non-null control is a
    /// checked host identity. The worker resolves its HWND before sending or posting.
    ScrollBroadcast {
        post: bool,
        vertical: bool,
        request: u16,
        position: u16,
        control: Option<Win16HostWindow>,
    },
    /// A synchronous settings notification owns its optional Win16 ANSI name.
    SendSettingBroadcast {
        kind: crate::Win16SettingChange,
        name: Option<Vec<u8>>,
    },
    /// A successfully registered message with zero WPARAM and LPARAM.
    RegisteredMessage {
        target: Win16RegisteredMessageTarget,
        post: bool,
        message: Win16RegisteredMessageId,
    },
    SendMessage {
        window: Win16HostWindow,
        message: u16,
        w_param: u16,
        l_param: Win16MessageParam,
        /// Present only when the runtime has a registered guest WndProc for
        /// this HWND. The host verifies it against the native window identity
        /// before accepting custom guest LPARAM bits.
        guest_class: Option<Win16HostClass>,
    },
    PostMessage {
        window: Win16HostWindow,
        message: u16,
        w_param: u16,
        l_param: Win16MessageParam,
        guest_class: Option<Win16HostClass>,
    },
    /// Post to the current Win16 task's native worker queue. The guest HTASK
    /// is validated by runtime and is never interpreted as a native TID.
    PostThreadMessage {
        message: u16,
        w_param: u16,
        l_param: Win16MessageParam,
        guest_class: Option<Win16HostClass>,
    },
    WaitMessage,
    SetTimer {
        window: Option<Win16HostWindow>,
        timer_id: u16,
        interval_ms: u16,
        /// Opaque generation token returned by the prior SetTimer for this
        /// Win16 (HWND, timer ID), if one is being replaced.
        native_timer_id: Option<u64>,
        /// Install a host-owned TIMERPROC thunk. No guest code address crosses
        /// this boundary; the runtime resolves its callback registration.
        guest_callback: bool,
        /// SetSystemTimer stays in its own kill namespace. Native scheduling
        /// still posts WM_TIMER; the guest message is rewritten from this flag.
        system: bool,
    },
    KillTimer {
        window: Option<Win16HostWindow>,
        host_timer_id: u64,
    },
    /// None is the documented NULL target that clears this queue's focus;
    /// an unknown nonzero guest HWND must never be translated to None.
    SetFocus {
        window: Option<Win16HostWindow>,
    },
    GetFocus,
    SetCapture {
        window: Win16HostWindow,
    },
    GetCapture,
    ReleaseCapture,
    GetMessagePos,
    GetMessageTime,
    /// Scalar queue metadata; no native or guest pointer is dereferenced.
    GetMessageExtraInfo,
    /// Query InSendMessage on the native worker owning the active guest WndProc.
    InSendMessage,
    /// Same native send state as InSendMessage, plus the message time and
    /// cursor point used to fill a guest MSG16. No guest address is read.
    QuerySendMessage,
    /// Run on the same native WndProc stack as InSendMessage. The LONG stays
    /// signed when widened to native LRESULT; no guest address is forwarded.
    ReplyMessage {
        result: i32,
    },
    GetInputState,
    GetQueueStatus {
        flags: u16,
    },
    GetKeyboardState,
    SetKeyboardState {
        state: Box<[u8; 256]>,
    },
}

/// Result from one native USER message/input operation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Win16MessageCallResult {
    /// None means the native queue rejected the transaction. A successful
    /// post supplies a nonzero sender-worker transaction identity.
    DdeAdvisePosted(Option<crate::Win16ClassicDdeTransferId>),
    DdeDataPosted(Option<crate::Win16ClassicDdeTransferId>),
    DdePokePosted(Option<crate::Win16ClassicDdeTransferId>),
    DdeUnadvisePosted(Option<crate::Win16ClassicDdeTransferId>),
    DdeRequestPosted(Option<crate::Win16ClassicDdeTransferId>),
    /// The accepted warm subscription requested an ACK. A NULL hData alone
    /// provides no such information.
    DdeWarmDataAckRequested(crate::Win16ClassicDdeTransferId),
    Yielded,
    Boolean(bool),
    /// `in_send` is native InSendMessage. Time and point are meaningful only
    /// when that flag is set; they are GetMessageTime and GetMessagePos.
    QuerySend {
        in_send: bool,
        time: u32,
        x: i16,
        y: i16,
    },
    Window(Option<Win16HostWindow>),
    Dword(u32),
    Long(i32),
    Timer(Option<u64>),
    KeyboardState {
        succeeded: bool,
        state: Box<[u8; 256]>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DdeScalarPost {
    Request,
    Unadvise,
}

/// Guest-side bookkeeping required to finish an asynchronous Win16 call.
/// This is intentionally separate from the host operation: return width and
/// timer-ID translation belong to the Win16 ABI, not USER's native handle.
#[derive(Debug)]
pub(crate) enum Win16MessageCallContinuation {
    DdeScalarPost {
        kind: DdeScalarPost,
        owner: guest_core::OwnerId,
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
        format: u16,
    },
    DdeDataPost {
        request: Option<Win16DdeRequestMatch>,
        owner: guest_core::OwnerId,
        server: Win16HostWindow,
        client: Win16HostWindow,
        item: u16,
        block: Option<(
            crate::Win16ClassicDdeGuestGlobal,
            win16_abi::dde_abi::DdeData16,
        )>,
    },
    DdePokePost {
        sender: Win16HostWindow,
        recipient: Win16HostWindow,
        item: u16,
        global: crate::Win16ClassicDdeGuestGlobal,
        release: bool,
    },
    DdeAdvisePost {
        client: Win16HostWindow,
        server: Win16HostWindow,
        item: u16,
        options: crate::Win16ClassicDdeGuestGlobal,
    },
    DdeItemAckPost {
        owner: guest_core::OwnerId,
        recipient: Win16HostWindow,
        ack: crate::Win16DdeItemAck,
    },
    DdeTerminatePost {
        sender: Win16HostWindow,
        recipient: Win16HostWindow,
        guest_peer: u16,
    },
    Yield,
    Boolean {
        return_kind: win16_abi::Win16ReturnKind,
    },
    /// Keep queue waits distinct so guest work cannot complete a BOOL call.
    WaitMessage {
        return_kind: win16_abi::Win16ReturnKind,
    },
    Window {
        return_kind: win16_abi::Win16ReturnKind,
    },
    Dword {
        return_kind: win16_abi::Win16ReturnKind,
    },
    DdeInitiate {
        client: Win16HostWindow,
        atoms: Win16DdeAtomPair,
    },
    SetTimer {
        guest_window: u16,
        host_window: Option<Win16HostWindow>,
        guest_timer_id: u16,
        callback: Option<u32>,
        system: bool,
    },
    KillTimer {
        guest_window: u16,
        guest_timer_id: u16,
        system: bool,
    },
    GetKeyboardState {
        output_far: u32,
        output_range: Option<GuestOutputRange>,
    },
    SetKeyboardState,
    /// USER.184. The optional range is captured before the host call. The
    /// window word is the guest HWND of the active sent message, when one
    /// is on the callback stack.
    QuerySendMessage {
        output: Option<GuestOutputRange>,
        window: Option<u16>,
        message: u16,
        w_param: u16,
        l_param: u32,
    },
}

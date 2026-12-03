//! Queue identity and validated wire properties shared by DDEDATA and DDEPOKE.
use super::{
    DdeDispatchKind, Id, RuntimeError, Win16HostQueuedDdeData, Win16HostWindow, Win16MessageParam,
    invalid,
};
use crate::{Win16DdeRequestMatch, Win16HostQueuedDdePoke};
use win16_abi::dde_abi::{DdeData16, DdePoke16};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum PayloadId {
    Data(Id),
    Poke(Id),
}

impl PayloadId {
    pub(super) fn from_param(param: Win16MessageParam) -> Option<(Self, Win16HostWindow, u16)> {
        match param {
            Win16MessageParam::DdeData {
                peer,
                item,
                receipt,
            } => Some((Self::Data(receipt), peer, item)),
            Win16MessageParam::DdePoke {
                peer,
                item,
                receipt,
            } => Some((Self::Poke(receipt), peer, item)),
            _ => None,
        }
    }

    pub(super) fn dispatch(self) -> DdeDispatchKind {
        match self {
            Self::Data(_) => DdeDispatchKind::Data,
            Self::Poke(_) => DdeDispatchKind::Poke,
        }
    }

    pub(super) fn message(self) -> u16 {
        match self {
            Self::Data(_) => crate::WM_DDE_DATA,
            Self::Poke(_) => crate::WM_DDE_POKE,
        }
    }

    pub(super) fn transfer(self) -> Id {
        match self {
            Self::Data(id) | Self::Poke(id) => id,
        }
    }
}

pub(super) struct Payload {
    pub id: PayloadId,
    pub bytes: Option<Vec<u8>>,
    pub removed: bool,
    pub acknowledge: bool,
    pub release: bool,
    pub response_format: Option<u16>,
    pub request: Option<Win16DdeRequestMatch>,
}

impl Payload {
    pub(super) fn data(wire: Win16HostQueuedDdeData) -> Result<Self, RuntimeError> {
        let header = wire
            .bytes
            .as_deref()
            .map(|bytes| {
                DdeData16::decode_inline(bytes)
                    .ok_or_else(|| invalid("WM_DDE_DATA does not contain a supported inline value"))
            })
            .transpose()?;
        if header.is_some() && wire.acknowledge_notification {
            return Err(invalid(
                "non-null DDEDATA cannot carry warm-link acknowledgment metadata",
            ));
        }
        Ok(Self {
            id: PayloadId::Data(wire.receipt),
            bytes: wire.bytes,
            removed: wire.native_removed,
            acknowledge: header
                .map_or(wire.acknowledge_notification, |h| h.acknowledge_requested()),
            release: header.is_some_and(|h| h.release_after_receive()),
            response_format: header.filter(|h| h.response()).map(|h| h.format),
            request: wire.request,
        })
    }

    pub(super) fn poke(wire: Win16HostQueuedDdePoke) -> Result<Self, RuntimeError> {
        let header = DdePoke16::decode_inline(&wire.bytes)
            .ok_or_else(|| invalid("WM_DDE_POKE does not contain a supported CF_TEXT value"))?;
        Ok(Self {
            id: PayloadId::Poke(wire.receipt),
            bytes: Some(wire.bytes),
            removed: wire.native_removed,
            acknowledge: true,
            release: header.release(),
            response_format: None,
            request: None,
        })
    }
}

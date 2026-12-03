//! A warm DATA notification has no DDEDATA header. Its ACK policy comes from
//! the confirmed ADVISE, and the notification does not identify its format.

use std::rc::{Rc, Weak};

use runtime::Win16HostWindow as Window;
use win16_abi::dde_abi::{DdeAdvise16, DdeItemFormat16};
use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
use windows_sys::Win32::System::DataExchange::{GlobalFindAtomW, GlobalGetAtomNameW};

#[derive(PartialEq)]
pub(super) enum Item {
    Integer(u16),
    Name(Vec<u16>),
}

impl Item {
    pub(super) fn capture(atom: u16) -> Option<Self> {
        if atom < 0xc000 {
            return (atom != 0).then_some(Self::Integer(atom));
        }
        let mut name = [0; 256];
        // SAFETY: The live message supplies the atom. The buffer holds the
        // maximum string-atom name (255 UTF-16 units) and its terminator.
        let len = unsafe { GlobalGetAtomNameW(atom, name.as_mut_ptr(), name.len() as i32) };
        let len = usize::try_from(len).ok()?;
        if len == 0 || len >= name.len() {
            return None;
        }
        let mut owned = Vec::new();
        owned.try_reserve_exact(len + 1).ok()?;
        owned.extend_from_slice(&name[..len]);
        owned.push(0);
        Some(Self::Name(owned))
    }

    pub(super) fn matches(&self, atom: u16) -> bool {
        match self {
            Self::Integer(value) => *value == atom,
            Self::Name(name) if atom >= 0xc000 => {
                // SAFETY: The snapshot is NUL-terminated. Windows compares
                // names using its atom table; this lookup borrows no new ref.
                unsafe { GlobalFindAtomW(name.as_ptr()) == atom }
            }
            Self::Name(_) => false,
        }
    }

    fn same(&self, other: &Self) -> bool {
        if self == other {
            return true;
        }
        if let (Self::Name(left), Self::Name(right)) = (self, other) {
            // SAFETY: Both recorded spellings are NUL-terminated UTF-16.
            return unsafe {
                CompareStringOrdinal(left.as_ptr(), -1, right.as_ptr(), -1, 1) == CSTR_EQUAL
            };
        }
        false
    }
}

struct Link {
    client: Window,
    server: Window,
    item: Item,
    options: DdeAdvise16,
}

impl Link {
    fn same_format(&self, other: &Self) -> bool {
        self.client == other.client
            && self.server == other.server
            && self.options.format == other.options.format
            && self.item.same(&other.item)
    }

    fn warm_policy(&self) -> Option<bool> {
        self.options
            .defer_updates()
            .then(|| self.options.acknowledge_each_update())
    }
}

pub(super) struct Proposal(Rc<Link>);

/// A stop selects the exact active links and older outstanding proposals at
/// its observation point. Weak identities cannot retain a rejected proposal
/// or match a later incarnation of the same logical subscription.
pub(super) struct Cancellation(Rc<Vec<Weak<Link>>>);

struct Confirmed {
    active: bool,
    link: Rc<Link>,
    // Old unconsumed warm notifications have no session or format marker.
    // Keep an ambiguity if two accepted policies for this format disagree.
    previous_warm: Option<bool>,
    conflicting_warm: bool,
}

#[derive(Default)]
pub(super) struct Subscriptions {
    pending: Vec<Weak<Link>>,
    confirmed: Vec<Confirmed>,
    stopping: Vec<Weak<Vec<Weak<Link>>>>,
}

impl Subscriptions {
    pub(super) fn capture(
        &mut self,
        client: Window,
        server: Window,
        atom: u16,
        bytes: &[u8],
    ) -> Option<Proposal> {
        self.pending.retain(|link| link.strong_count() != 0);
        let header = DdeAdvise16::decode_prefix(bytes).filter(|header| header.format != 0);
        let Some((item, options)) = Item::capture(atom).zip(header) else {
            self.retire_pair(client, server);
            return None;
        };
        // Every surviving proposal can add one confirmed format. Reserve that
        // capacity before publishing an ADVISE or accepting its reply.
        if self
            .confirmed
            .try_reserve(self.pending.len().saturating_add(1))
            .is_err()
            || self.pending.try_reserve(1).is_err()
        {
            self.retire_pair(client, server);
            return None;
        }
        let link = Rc::new(Link {
            client,
            server,
            item,
            options,
        });
        self.pending.push(Rc::downgrade(&link));
        Some(Proposal(link))
    }

    /// Consume only the proposal associated with this successful positive ACK.
    /// Dropping the proposal after a NACK, failed post or retirement grants no link.
    pub(super) fn confirm(&mut self, proposal: Proposal) {
        let link = proposal.0;
        let Some(index) = self
            .pending
            .iter()
            .position(|weak| std::ptr::eq(weak.as_ptr(), Rc::as_ptr(&link)))
        else {
            return;
        };
        self.pending.swap_remove(index);
        if let Some(entry) = self
            .confirmed
            .iter_mut()
            .find(|entry| entry.link.same_format(&link))
        {
            if let Some(ack) = link.warm_policy() {
                entry.conflicting_warm |=
                    entry.previous_warm.is_some_and(|previous| previous != ack);
                entry.previous_warm = Some(ack);
            }
            entry.link = link;
            entry.active = true;
        } else {
            self.confirmed.push(Confirmed {
                active: true,
                previous_warm: link.warm_policy(),
                conflicting_warm: false,
                link,
            });
        }
    }

    pub(super) fn warm_ack(&self, server: Window, client: Window, item: u16) -> Option<bool> {
        let matches =
            |link: &Link| link.server == server && link.client == client && link.item.matches(item);
        let mut current = None;
        let mut prior = None;
        for entry in self.confirmed.iter().filter(|entry| matches(&entry.link)) {
            if let Some(ack) = entry.previous_warm {
                if entry.conflicting_warm || prior.is_some_and(|previous| previous != ack) {
                    return None;
                }
                prior = Some(ack);
            }
            if entry.active
                && let Some(ack) = entry.link.warm_policy()
            {
                // A server may have already stopped this link before attempting
                // its ACK. The old record remains available after a negative ACK.
                if self.stopping.iter().filter_map(Weak::upgrade).any(|scope| {
                    scope
                        .iter()
                        .any(|w| std::ptr::eq(w.as_ptr(), Rc::as_ptr(&entry.link)))
                }) {
                    return None;
                }
                current = Some(ack);
            }
        }
        let ack = current?;
        for link in self
            .pending
            .iter()
            .filter_map(Weak::upgrade)
            .filter(|link| matches(link))
        {
            if link.warm_policy().is_some_and(|pending| pending != ack) {
                return None;
            }
            if link.warm_policy().is_none()
                && self.confirmed.iter().any(|entry| {
                    entry.active
                        && entry.link.same_format(&link)
                        && entry.link.warm_policy().is_some()
                })
            {
                return None;
            }
        }
        Some(ack)
    }

    pub(super) fn capture_cancellation(
        &mut self,
        client: Window,
        server: Window,
        selector: DdeItemFormat16,
        item: Option<&Item>,
    ) -> Result<Cancellation, std::collections::TryReserveError> {
        let selected = |l: &Link| {
            l.client == client
                && l.server == server
                && selector
                    .selects_unadvise_link(item.is_some_and(|i| l.item.same(i)), l.options.format)
        };
        let mut links = Vec::new();
        for entry in self
            .confirmed
            .iter()
            .filter(|entry| entry.active && selected(&entry.link))
        {
            links.try_reserve(1)?;
            links.push(Rc::downgrade(&entry.link));
        }
        for weak in self
            .pending
            .iter()
            .filter(|weak| weak.upgrade().is_some_and(|link| selected(&link)))
        {
            links.try_reserve(1)?;
            links.push(weak.clone());
        }
        self.stopping.retain(|s| s.strong_count() != 0);
        self.stopping.try_reserve(1)?;
        let scope = Rc::new(links);
        self.stopping.push(Rc::downgrade(&scope));
        Ok(Cancellation(scope))
    }

    pub(super) fn cancel(&mut self, cancellation: Cancellation) {
        let selected = |p: *const Link| cancellation.0.iter().any(|w| std::ptr::eq(w.as_ptr(), p));
        self.pending
            .retain(|w| w.strong_count() != 0 && !selected(w.as_ptr()));
        self.confirmed.retain_mut(|entry| {
            if selected(Rc::as_ptr(&entry.link)) {
                entry.active = false;
            }
            // An old, still unread warm notification has no generation or format.
            // Preserve its policy for cross-generation conflict detection.
            entry.active || entry.previous_warm.is_some()
        });
    }

    pub(super) fn retire_pair(&mut self, a: Window, b: Window) {
        self.retire(|link| {
            (link.client == a && link.server == b) || (link.client == b && link.server == a)
        });
    }

    pub(super) fn retire_window(&mut self, window: Window) {
        self.retire(|link| link.client == window || link.server == window);
    }

    fn retire(&mut self, retired: impl Fn(&Link) -> bool) {
        self.confirmed.retain(|entry| !retired(&entry.link));
        self.pending
            .retain(|weak| weak.upgrade().is_some_and(|link| !retired(&link)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLIENT: Window = Window(1);
    const SERVER: Window = Window(2);
    const ITEM: u16 = 17;

    fn propose(links: &mut Subscriptions, item: u16, format: u16, flags: u16) -> Proposal {
        links
            .capture(
                CLIENT,
                SERVER,
                item,
                &DdeAdvise16 { flags, format }.encode(),
            )
            .unwrap()
    }

    #[test]
    fn only_positive_advise_commits_warm_policy_for_its_endpoints_and_item() {
        let mut links = Subscriptions::default();
        let negative = propose(&mut links, ITEM, 1, 0xc000);
        assert_eq!(links.warm_ack(SERVER, CLIENT, ITEM), None);
        drop(negative);
        assert_eq!(links.warm_ack(SERVER, CLIENT, ITEM), None);
        let positive = propose(&mut links, ITEM, 1, 0x4000);
        links.confirm(positive);
        assert_eq!(links.warm_ack(SERVER, CLIENT, ITEM), Some(false));
        assert_eq!(links.warm_ack(CLIENT, SERVER, ITEM), None);
        assert_eq!(links.warm_ack(SERVER, CLIENT, ITEM + 1), None);
        assert_eq!(links.warm_ack(Window(3), CLIENT, ITEM), None);
    }

    #[test]
    fn null_data_cannot_select_between_formats_with_different_ack_requirements() {
        let mut links = Subscriptions::default();
        for (format, flags) in [(1, 0xc000), (7, 0xc000), (9, 0)] {
            let proposal = propose(&mut links, ITEM, format, flags);
            links.confirm(proposal);
        }
        assert_eq!(links.warm_ack(SERVER, CLIENT, ITEM), Some(true));
        let negative = propose(&mut links, ITEM, 3, 0x4000);
        assert_eq!(links.warm_ack(SERVER, CLIENT, ITEM), None);
        drop(negative);
        assert_eq!(links.warm_ack(SERVER, CLIENT, ITEM), Some(true));
        let positive = propose(&mut links, ITEM, 3, 0x4000);
        links.confirm(positive);
        assert_eq!(links.warm_ack(SERVER, CLIENT, ITEM), None);
    }

    #[test]
    fn changed_policy_on_same_format_cannot_identify_older_queued_updates() {
        let mut links = Subscriptions::default();
        for flags in [0x4000, 0x4000, 0, 0xc000] {
            let proposal = propose(&mut links, ITEM, 1, flags);
            links.confirm(proposal);
            assert_eq!(links.confirmed.len(), 1);
            assert_eq!(
                links.warm_ack(SERVER, CLIENT, ITEM),
                (flags == 0x4000).then_some(false)
            );
        }
        links.retire_pair(CLIENT, SERVER);
        let fresh = propose(&mut links, ITEM, 1, 0xc000);
        links.confirm(fresh);
        assert_eq!(links.warm_ack(SERVER, CLIENT, ITEM), Some(true));
    }

    #[test]
    fn window_or_conversation_retirement_blocks_a_late_positive_ack() {
        let mut links = Subscriptions::default();
        let stale = propose(&mut links, ITEM, 1, 0x4000);
        links.retire_pair(SERVER, CLIENT);
        let fresh = propose(&mut links, ITEM, 1, 0xc000);
        links.confirm(stale);
        assert_eq!(links.warm_ack(SERVER, CLIENT, ITEM), None);
        links.confirm(fresh);
        let other = links
            .capture(
                CLIENT,
                Window(3),
                ITEM,
                &DdeAdvise16 {
                    flags: 0x4000,
                    format: 2,
                }
                .encode(),
            )
            .unwrap();
        let stale = propose(&mut links, ITEM + 1, 1, 0xc000);
        links.retire_window(SERVER);
        links.confirm(stale);
        links.confirm(other);
        assert_eq!(links.warm_ack(SERVER, CLIENT, ITEM), None);
        assert_eq!(links.warm_ack(SERVER, CLIENT, ITEM + 1), None);
        assert_eq!(links.warm_ack(Window(3), CLIENT, ITEM), Some(false));
    }

    #[cfg(windows)]
    #[test]
    fn confirmed_string_item_compares_live_atom_name_without_pinning_it() {
        use windows_sys::Win32::System::DataExchange::{GlobalAddAtomW, GlobalDeleteAtom};

        let name = format!("Compat16-WarmLink-{}", std::process::id());
        let add = |s: &str| {
            let wide = s.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
            // SAFETY: The UTF-16 buffer is live and NUL-terminated.
            let atom = unsafe { GlobalAddAtomW(wide.as_ptr()) };
            assert!(atom >= 0xc000);
            atom
        };
        let first = add(&name);
        let mut links = Subscriptions::default();
        let proposal = propose(&mut links, first, 1, 0xc000);
        links.confirm(proposal);
        // SAFETY: This test owns the one reference returned by add.
        unsafe { GlobalDeleteAtom(first) };
        assert_eq!(links.warm_ack(SERVER, CLIENT, first), None);
        let unrelated = add(&(name.clone() + "-other"));
        let same = add(&name.to_ascii_lowercase());
        assert_eq!(links.warm_ack(SERVER, CLIENT, unrelated), None);
        assert_eq!(links.warm_ack(SERVER, CLIENT, same), Some(true));
        // SAFETY: Release the two independent references from add above.
        unsafe {
            GlobalDeleteAtom(same);
            GlobalDeleteAtom(unrelated);
        }
    }
}

#[cfg(test)]
#[path = "win16_public_dde_unadvise_link_tests.rs"]
mod unadvise_tests;

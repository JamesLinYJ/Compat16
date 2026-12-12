//! A posted DDE confirmation can outlive the sender's conversation window.

use super::*;
use runtime::Win16MessageParam;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Route {
    local: Win16HostWindow,
    local_hwnd: usize,
    local_cookie: usize,
    peer: Win16HostWindow,
    peer_hwnd: usize,
    peer_cookie: Option<usize>,
    peer_owner: (u32, u32),
}

impl Route {
    pub(super) fn new(
        state: &Rc<RefCell<WorkerState>>,
        local: Win16HostWindow,
        local_hwnd: HWND,
        peer: Win16HostWindow,
        peer_hwnd: HWND,
    ) -> Option<Self> {
        let peer_owner = identity::native_owner_identity(peer_hwnd)?;
        let worker = state.borrow();
        let bind = worker.window_identity_cookies.get(&local)?;
        if bind.hwnd != local_hwnd as usize {
            return None;
        }
        Some(Self {
            local,
            local_hwnd: bind.hwnd,
            local_cookie: bind.value,
            peer,
            peer_hwnd: peer_hwnd as usize,
            peer_cookie: worker.window_identity_cookies.get(&peer).map(|b| b.value),
            peer_owner,
        })
    }
}

#[derive(Default)]
pub(in crate::windows::win16_windows) struct TerminationPosts {
    awaiting: Vec<RouteCount>,
    received: Vec<RouteCount>,
}

struct RouteCount {
    route: Route,
    count: usize,
    peer_reused: bool,
}

fn can_add(records: &mut Vec<RouteCount>, route: Route) -> bool {
    if let Some(entry) = records.iter().find(|entry| entry.route == route) {
        return entry.count < usize::MAX;
    }
    records.try_reserve(1).is_ok()
}

fn add(records: &mut Vec<RouteCount>, route: Route) {
    if let Some(entry) = records.iter_mut().find(|entry| entry.route == route) {
        entry.count += 1;
    } else {
        records.push(RouteCount {
            route,
            count: 1,
            peer_reused: false,
        });
    }
}

fn consume(records: &mut Vec<RouteCount>, index: usize) {
    records[index].count -= 1;
    if records[index].count == 0 {
        records.swap_remove(index);
    }
}

impl TerminationPosts {
    pub(super) fn reserve_post(&mut self, route: Route) -> bool {
        self.received.iter().any(|entry| entry.route == route) || can_add(&mut self.awaiting, route)
    }

    pub(super) fn posted(&mut self, route: Route) {
        if let Some(index) = self.received.iter().position(|entry| entry.route == route) {
            consume(&mut self.received, index);
        } else {
            add(&mut self.awaiting, route);
        }
    }

    pub(in crate::windows::win16_windows) fn retire_window(
        &mut self,
        window: Win16HostWindow,
        hwnd: usize,
    ) {
        // An exited local window cannot receive a confirmation. An exited
        // peer can still have posted the final reply immediately before exit.
        self.awaiting.retain(|entry| entry.route.local != window);
        self.observe_peer(hwnd, Some(window), None);
        self.received
            .retain(|entry| entry.route.local != window && entry.route.peer != window);
    }

    fn observe_peer(
        &mut self,
        hwnd: usize,
        token: Option<Win16HostWindow>,
        current: Option<Route>,
    ) {
        for entry in &mut self.awaiting {
            let previous = entry.route;
            if previous.peer_hwnd == hwnd
                && (token.is_some_and(|now| now != previous.peer)
                    || current.is_some_and(|now| {
                        now.peer_owner != previous.peer_owner
                            || now.peer_cookie != previous.peer_cookie
                    }))
            {
                entry.peer_reused = true;
            }
        }
    }
}

pub(super) fn queued_peer(
    state: &Rc<RefCell<WorkerState>>,
    local: Win16HostWindow,
    local_hwnd: HWND,
    raw_peer: usize,
    removed: bool,
) -> Result<Option<Win16MessageParam>, RuntimeError> {
    let hwnd = raw_peer as HWND;
    let live = terminate_peer(state, raw_peer, 0)?
        .and_then(|peer| Route::new(state, local, local_hwnd, peer, hwnd));
    let dead = crate::windows::win32_safe::is_window(hwnd) == 0;
    let mut worker = state.borrow_mut();
    let Some(cookie) = worker.window_identity_cookies.get(&local).map(|b| b.value) else {
        return Ok(None);
    };
    let mapped = worker
        .windows_by_native
        .get(&raw_peer)
        .map(|identity| identity.window);
    let records = &mut worker.public_dde_terminations;
    records.observe_peer(raw_peer, mapped, live);
    let mut matches = records.awaiting.iter().enumerate().filter(|(_, entry)| {
        let r = entry.route;
        r.local == local
            && r.local_hwnd == local_hwnd as usize
            && r.local_cookie == cookie
            && r.peer_hwnd == raw_peer
    });
    if let Some((index, entry)) = matches.next() {
        let expected = entry.route;
        if entry.peer_reused || matches.next().is_some() {
            return Ok(None);
        }
        let parameter = match live {
            Some(current) if current == expected => Win16MessageParam::DdeTerminate {
                peer: expected.peer,
            },
            None if dead => Win16MessageParam::DdeTerminateRetired {
                peer: expected.peer,
            },
            _ => return Ok(None),
        };
        if removed {
            consume(&mut records.awaiting, index);
        }
        return Ok(Some(parameter));
    }
    let Some(route) = live else { return Ok(None) };
    if removed {
        if !can_add(&mut records.received, route) {
            return Err(RuntimeError::new(
                DiagnosticKind::ResourceExhausted,
                "reserve public DDE termination response",
            ));
        }
        add(&mut records.received, route);
    }
    Ok(Some(Win16MessageParam::DdeTerminate { peer: route.peer }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observing_the_reuse_of_a_peer_hwnd_invalidates_the_original_receipt() {
        let route = Route {
            local: Win16HostWindow(1),
            local_hwnd: 11,
            local_cookie: 5,
            peer: Win16HostWindow(2),
            peer_hwnd: 22,
            peer_cookie: Some(6),
            peer_owner: (31, 41),
        };
        let mut records = TerminationPosts::default();
        for _ in 0..2 {
            assert!(records.reserve_post(route));
            records.posted(route);
        }
        assert_eq!(records.awaiting.len(), 1);
        assert_eq!(records.awaiting[0].count, 2);
        records.retire_window(route.peer, route.peer_hwnd);
        assert!(!records.awaiting[0].peer_reused);
        records.retire_window(Win16HostWindow(3), route.peer_hwnd);
        assert!(records.awaiting[0].peer_reused);
        records.observe_peer(route.peer_hwnd, None, None);
        assert!(records.awaiting[0].peer_reused);
        records.retire_window(route.local, route.local_hwnd);
        assert!(records.awaiting.is_empty());
    }
}

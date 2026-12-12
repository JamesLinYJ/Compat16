use super::*;

const CLIENT: Window = Window(1);
const SERVER: Window = Window(2);

fn establish(
    links: &mut Subscriptions,
    client: Window,
    server: Window,
    item: u16,
    format: u16,
    wants_ack: bool,
) {
    let options = DdeAdvise16 {
        format,
        flags: if wants_ack { 0xc000 } else { 0x4000 },
    }
    .encode();
    let link = links.capture(client, server, item, &options).unwrap();
    links.confirm(link);
}
fn scope(links: &mut Subscriptions, item: u16, format: u16) -> Cancellation {
    links
        .capture_cancellation(
            CLIENT,
            SERVER,
            DdeItemFormat16 { item, format },
            Item::capture(item).as_ref(),
        )
        .unwrap()
}
fn active(links: &Subscriptions, client: Window, server: Window) -> Vec<(u16, u16)> {
    let mut pairs = links
        .confirmed
        .iter()
        .filter(|e| e.active && e.link.client == client && e.link.server == server)
        .map(|e| {
            let Item::Integer(i) = e.link.item else {
                panic!("integer item expected")
            };
            (i, e.link.options.format)
        })
        .collect::<Vec<_>>();
    pairs.sort_unstable();
    pairs
}

#[test]
fn zero_item_overrides_the_format_and_cancellation_only_selects_the_directed_conversation() {
    for (item, format, expected) in [
        (0, 0, vec![]),
        (0, 7, vec![]),
        (5, 0, vec![(6, 1)]),
        (5, 7, vec![(5, 1), (6, 1)]),
        (7, 0, vec![(5, 1), (5, 7), (6, 1)]),
    ] {
        let mut links = Subscriptions::default();
        for (i, f) in [(5, 1), (5, 7), (6, 1)] {
            establish(&mut links, CLIENT, SERVER, i, f, true);
        }
        establish(&mut links, SERVER, CLIENT, 5, 1, true);
        let cancel = scope(&mut links, item, format);
        assert_eq!(active(&links, CLIENT, SERVER).len(), 3);
        links.cancel(cancel);
        assert_eq!(active(&links, CLIENT, SERVER), expected);
        assert_eq!(active(&links, SERVER, CLIENT), [(5, 1)]);
    }
}

#[test]
fn rejected_stop_restores_warm_evidence_and_a_late_positive_cannot_erase_newer_advice() {
    let mut links = Subscriptions::default();
    establish(&mut links, CLIENT, SERVER, 5, 1, true);
    establish(&mut links, CLIENT, SERVER, 6, 1, false);
    let pending = scope(&mut links, 5, 0);
    assert_eq!(links.warm_ack(SERVER, CLIENT, 5), None);
    assert_eq!(links.warm_ack(SERVER, CLIENT, 6), Some(false));
    drop(pending);
    assert_eq!(links.warm_ack(SERVER, CLIENT, 5), Some(true));

    let older = links
        .capture(
            CLIENT,
            SERVER,
            5,
            &DdeAdvise16 {
                format: 7,
                flags: 0xc000,
            }
            .encode(),
        )
        .unwrap();
    let stop = scope(&mut links, 5, 0);
    establish(&mut links, CLIENT, SERVER, 5, 1, true);
    establish(&mut links, CLIENT, SERVER, 5, 11, true);
    links.cancel(stop);
    links.confirm(older);
    assert_eq!(active(&links, CLIENT, SERVER), [(5, 1), (5, 11), (6, 1)]);
    assert_eq!(links.warm_ack(SERVER, CLIENT, 5), Some(true));
}

#[test]
fn cancellation_keeps_history_for_unseen_null_data_without_reviving_the_stopped_link() {
    let mut links = Subscriptions::default();
    establish(&mut links, CLIENT, SERVER, 5, 1, true);
    let stop = scope(&mut links, 5, 1);
    links.cancel(stop);
    assert_eq!(links.warm_ack(SERVER, CLIENT, 5), None);
    establish(&mut links, CLIENT, SERVER, 5, 1, false);
    assert_eq!(active(&links, CLIENT, SERVER), [(5, 1)]);
    // A queued NULL DATA has no format, generation or bits that select the old/new policy.
    assert_eq!(links.warm_ack(SERVER, CLIENT, 5), None);
    links.retire_pair(CLIENT, SERVER);
    establish(&mut links, CLIENT, SERVER, 5, 1, false);
    assert_eq!(links.warm_ack(SERVER, CLIENT, 5), Some(false));
}

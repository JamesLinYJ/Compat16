use formats::{NeResource, NeResourceId, NeResourceType, NeStringTable, parse_ne};

#[test]
fn every_word_string_id_resolves_to_its_own_length_prefixed_slot() {
    let mut bytes = super::minimal_ne();
    let mut module = parse_ne(&bytes).unwrap();
    let mut blocks = Vec::new();
    let mut ids = 0..=u16::MAX;
    for block_id in 1..=4096 {
        let start = bytes.len();
        for _ in 0..16 {
            let id = ids.next().unwrap();
            let text = id.to_string();
            bytes.push(text.len() as u8);
            bytes.extend_from_slice(text.as_bytes());
        }
        blocks.push(NeResource {
            id: NeResourceId::Numeric(block_id),
            file_offset: start,
            byte_length: bytes.len() - start,
            flags: 0,
            handle: 0,
            usage: 0,
        });
    }
    assert_eq!(ids.next(), None);
    // The table number is the numeric resource ID, independent of on-disk order.
    blocks.reverse();
    module.resource_types.push(NeResourceType {
        id: NeResourceId::Numeric(6),
        resources: blocks,
    });
    let strings = NeStringTable::from_module(&bytes, &module).unwrap();
    for id in 0..=u16::MAX {
        assert_eq!(
            strings.get(id).unwrap().unwrap(),
            id.to_string().as_bytes(),
            "ID {id}"
        );
    }
}

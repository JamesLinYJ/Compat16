//! Windows 3.0 resource compilers can replace type and resource names with
//! ordinals and preserve the original names in RT_NAMETABLE (15). See the
//! Windows 3.1 SDK Programmer's Reference, Volume 4, section 7.11.

use super::{LookupId, NeModule, NeResourceId, RuntimeError, RuntimeHost};

pub(super) fn resolve<'a>(
    image: &[u8],
    module: &NeModule,
    resource_type: LookupId<'a>,
    name: LookupId<'a>,
    host: &mut impl RuntimeHost,
) -> Result<(LookupId<'a>, LookupId<'a>), RuntimeError> {
    if matches!(
        (resource_type, name),
        (LookupId::Number(_), LookupId::Number(_))
    ) {
        return Ok((resource_type, name));
    }
    for ty in &module.resource_types {
        if !matches!(ty.id, NeResourceId::Numeric(id) if id & 0x7fff == 15) {
            continue;
        }
        for table in &ty.resources {
            let Some(bytes) = image
                .get(table.file_offset..)
                .and_then(|tail| tail.get(..table.byte_length))
            else {
                continue;
            };
            if let Some((ty, id)) = resolve_table(bytes, resource_type, name, host)? {
                return Ok((LookupId::Number(ty), LookupId::Number(id)));
            }
        }
    }
    Ok((resource_type, name))
}

fn resolve_table(
    mut bytes: &[u8],
    resource_type: LookupId<'_>,
    name: LookupId<'_>,
    host: &mut impl RuntimeHost,
) -> Result<Option<(u16, u16)>, RuntimeError> {
    while let Some((size, _)) = bytes.split_first_chunk::<2>() {
        let size = usize::from(u16::from_le_bytes(*size));
        // Zero terminates the table. All entries contain three WORD fields
        // and two terminated strings, even for an originally numeric field.
        if size < 8 {
            break;
        }
        let Some((entry, remaining)) = bytes.split_at_checked(size) else {
            break;
        };
        bytes = remaining;
        let type_id = u16::from_le_bytes([entry[2], entry[3]]);
        let name_id = u16::from_le_bytes([entry[4], entry[5]]);
        let mut strings = entry[6..].splitn(3, |byte| *byte == 0);
        let (Some(type_string), Some(name_string), Some(_)) =
            (strings.next(), strings.next(), strings.next())
        else {
            continue;
        };
        if matches_field(resource_type, type_id, type_string, host)?
            && matches_field(name, name_id, name_string, host)?
        {
            return Ok(Some((type_id & 0x7fff, name_id & 0x7fff)));
        }
    }
    Ok(None)
}

fn matches_field(
    requested: LookupId<'_>,
    encoded: u16,
    spelling: &[u8],
    host: &mut impl RuntimeHost,
) -> Result<bool, RuntimeError> {
    match requested {
        LookupId::Number(id) => {
            Ok(encoded & 0x8000 == 0 && spelling.is_empty() && encoded == (id & 0x7fff))
        }
        LookupId::Name(name) if encoded & 0x8000 != 0 => {
            Ok(host.win16_ansi_compare(name, spelling, true)? == 0)
        }
        _ => Ok(false),
    }
}

//! Clipboard format and update flags of a Win16 WM_DDE_ADVISE options block.

use zerocopy::{FromBytes, byteorder::little_endian::U16};

/// Windows 3.1 SDK, Programmer's Reference, Volume 3, p. 271.
/// The first WORD contains the bitfields. The next carries the clipboard format,
/// including the full WORD value of a registered format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DdeAdvise16 {
    pub flags: u16,
    pub format: u16,
}

impl DdeAdvise16 {
    pub const SIZE: usize = 4;

    /// GlobalSize may exceed sizeof(DDEADVISE). Decode just the fixed header.
    pub fn decode_prefix(bytes: &[u8]) -> Option<Self> {
        let ([flags, format], _) = <[U16; 2]>::read_from_prefix(bytes).ok()?;
        Some(Self {
            flags: flags.get(),
            format: format.get(),
        })
    }

    pub fn encode(self) -> [u8; Self::SIZE] {
        zerocopy::transmute!([U16::new(self.flags), U16::new(self.format)])
    }

    pub const fn defer_updates(self) -> bool {
        self.flags & 0x4000 != 0
    }

    pub const fn acknowledge_each_update(self) -> bool {
        self.flags & 0x8000 != 0
    }

    /// Preserve these bits when copying an existing guest block.
    pub const fn reserved_bits(self) -> u16 {
        self.flags & 0x3fff
    }
}

#[cfg(test)]
mod tests {
    use super::DdeAdvise16;

    #[test]
    fn dde_advise16_decodes_showpop_cf_text_and_ignores_allocation_padding() {
        let bytes = [0x00, 0x80, 0x01, 0x00, 0xed, 0xcb];
        let options = DdeAdvise16::decode_prefix(&bytes).unwrap();
        assert_eq!(options.encode(), bytes[..DdeAdvise16::SIZE]);
        assert_eq!(options.format, 1);
        assert!(!options.defer_updates());
        assert!(options.acknowledge_each_update());
        assert_eq!(options.reserved_bits(), 0);
        for size in 0..DdeAdvise16::SIZE {
            assert!(DdeAdvise16::decode_prefix(&bytes[..size]).is_none());
        }
    }

    #[test]
    fn dde_advise16_preserves_all_bits_of_flags_and_registered_formats() {
        // Complements run through all format WORDs once without coupling the
        // flag and format fields in the expected byte layout.
        for flags in 0..=u16::MAX {
            let format = !flags;
            let options = DdeAdvise16 { flags, format };
            let [flags_lo, flags_hi] = flags.to_le_bytes();
            let [format_lo, format_hi] = format.to_le_bytes();
            let bytes = [flags_lo, flags_hi, format_lo, format_hi];
            assert_eq!(options.encode(), bytes);
            assert_eq!(DdeAdvise16::decode_prefix(&bytes), Some(options));
            assert_eq!(options.defer_updates(), flags_hi & 0x40 != 0);
            assert_eq!(options.acknowledge_each_update(), flags_hi & 0x80 != 0);
            assert_eq!(
                options.reserved_bits(),
                u16::from_le_bytes([flags_lo, flags_hi & 0x3f])
            );
        }
    }
}

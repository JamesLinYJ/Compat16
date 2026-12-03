//! Win16 classic DDE message parameters and global-memory headers.

use zerocopy::{FromBytes, byteorder::little_endian::U16};

/// WM_DDE_REQUEST and WM_DDE_UNADVISE carry cfFormat in LOWORD and aItem in HIWORD.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DdeItemFormat16 {
    pub format: u16,
    pub item: u16,
}

/// Format and item of a Win16 data request.
pub type DdeRequest16 = DdeItemFormat16;

impl DdeItemFormat16 {
    pub const fn from_lparam(raw: u32) -> Self {
        Self {
            format: raw as u16,
            item: (raw >> 16) as u16,
        }
    }

    pub const fn to_lparam(self) -> u32 {
        (self.item as u32) << 16 | self.format as u32
    }

    /// Windows 3.1 SDK, vol. 3, p. 117. A null item stops every link
    /// on this conversation, even when cfFormat is nonzero. For a named
    /// item the caller compares atom identities across their lifetimes.
    pub const fn selects_unadvise_link(self, same_item: bool, link_format: u16) -> bool {
        self.item == 0 || (same_item && (self.format == 0 || self.format == link_format))
    }
}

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
        let (flags, format) = decode_header(bytes)?;
        Some(Self { flags, format })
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

fn decode_header(bytes: &[u8]) -> Option<(u16, u16)> {
    let ([flags, format], _) = <[U16; 2]>::read_from_prefix(bytes).ok()?;
    Some((flags.get(), format.get()))
}

/// DDEPOKE, Windows 3.1 SDK volume 3, p. 273. Every POKE requires an
/// acknowledgment. The fRelease bit governs ownership after acceptance.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DdePoke16 {
    pub flags: u16,
    pub format: u16,
}

impl DdePoke16 {
    pub const SIZE: usize = 4;

    pub fn decode_prefix(bytes: &[u8]) -> Option<Self> {
        let (flags, format) = decode_header(bytes)?;
        Some(Self { flags, format })
    }

    /// Classic POKE and DATA share the representation of the clipboard value.
    pub const fn supports_inline_format(format: u16) -> bool {
        DdeData16::supports_inline_format(format)
    }

    /// Validate the value while retaining the entire original allocation.
    pub fn decode_inline(bytes: &[u8]) -> Option<Self> {
        let (flags, format) = decode_inline_header(bytes)?;
        Some(Self { flags, format })
    }

    pub const fn release(self) -> bool {
        self.flags & 0x2000 != 0
    }
}

/// DDE.H places Value immediately after the flags and cfFormat WORDs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DdeData16 {
    pub flags: u16,
    pub format: u16,
}

impl DdeData16 {
    pub const SIZE: usize = 4;

    pub fn decode_prefix(bytes: &[u8]) -> Option<Self> {
        let (flags, format) = decode_header(bytes)?;
        Some(Self { flags, format })
    }

    pub fn encode(self) -> [u8; Self::SIZE] {
        zerocopy::transmute!([U16::new(self.flags), U16::new(self.format)])
    }

    pub const fn response(self) -> bool {
        self.flags & 0x1000 != 0
    }

    pub const fn release_after_receive(self) -> bool {
        self.flags & 0x2000 != 0
    }

    pub const fn acknowledge_requested(self) -> bool {
        self.flags & 0x8000 != 0
    }

    /// Known byte-stream formats shared by both endpoints. Other formats can
    /// require translation of embedded GDI or memory handles.
    pub const fn supports_inline_format(format: u16) -> bool {
        // CF_TEXT, CF_SYLK, CF_DIF, CF_TIFF, CF_OEMTEXT, CF_RIFF, CF_WAVE.
        matches!(format, 1 | 4..=7 | 11..=12)
    }

    /// Validate a transportable block without truncating its payload or padding.
    /// GlobalSize may exceed the length of the NUL-terminated text.
    pub fn decode_inline(bytes: &[u8]) -> Option<Self> {
        let (flags, format) = decode_inline_header(bytes)?;
        Some(Self { flags, format })
    }
}

// DDE.H places both Value arrays after the same pair of WORDs.
fn decode_inline_header(bytes: &[u8]) -> Option<(u16, u16)> {
    let (flags, format) = decode_header(bytes)?;
    if !DdeData16::supports_inline_format(format) {
        return None;
    }
    if matches!(format, 1 | 7) && !bytes[DdeData16::SIZE..].contains(&0) {
        return None;
    }
    Some((flags, format))
}

#[cfg(test)]
mod tests {
    use super::{DdeAdvise16, DdeData16, DdeItemFormat16, DdePoke16, DdeRequest16};

    #[test]
    fn poke_text_uses_the_data_terminator_and_preserves_every_flag_bit() {
        let mut block = [0, 0, 1, 0, b'x', 0, 0xfd];
        for length in 0..6 {
            assert!(DdePoke16::decode_inline(&block[..length]).is_none());
        }
        for flags in 0..=u16::MAX {
            block[..2].copy_from_slice(&flags.to_le_bytes());
            let header = DdePoke16::decode_inline(&block).unwrap();
            assert_eq!(header, DdePoke16 { flags, format: 1 });
            assert_eq!(header.release(), (flags >> 13) & 1 == 1);
        }
        assert!(DdePoke16::decode_inline(&[0, 0, 1, 0, 0]).is_some());
    }

    #[test]
    fn poke_value_uses_the_clipboard_format_independently_of_the_flag_word() {
        let mut block = [0xee, 0xff, 0, 0, 0x82, 0, 0xfd];
        for format in 0..=u16::MAX {
            block[2..4].copy_from_slice(&format.to_le_bytes());
            let binary = [4, 5, 6, 11, 12].contains(&format);
            let supported = binary || [1, 7].contains(&format);
            assert_eq!(DdePoke16::decode_prefix(&block).unwrap().format, format);
            assert_eq!(DdePoke16::supports_inline_format(format), supported);
            assert_eq!(DdePoke16::decode_inline(&block).is_some(), supported);
            assert_eq!(DdePoke16::decode_inline(&block[..5]).is_some(), binary);
            assert_eq!(DdePoke16::decode_inline(&block[..4]).is_some(), binary);
        }
    }

    #[test]
    fn request_parameter_preserves_high_format_and_atom_words_independently() {
        for word in 0..=u16::MAX {
            for request in [
                DdeRequest16 {
                    format: word,
                    item: 0xc123,
                },
                DdeRequest16 {
                    format: 0xc082,
                    item: word,
                },
            ] {
                let [fmt_lo, fmt_hi] = request.format.to_le_bytes();
                let [item_lo, item_hi] = request.item.to_le_bytes();
                let raw = u32::from_le_bytes([fmt_lo, fmt_hi, item_lo, item_hi]);
                assert_eq!(DdeRequest16::from_lparam(raw), request);
                assert_eq!(request.to_lparam(), raw);
            }
        }
    }

    #[test]
    fn unadvise_null_item_takes_precedence_over_format() {
        for format in 0..=u16::MAX {
            let all = DdeItemFormat16 { format, item: 0 };
            assert!(all.selects_unadvise_link(false, !format));
            let named = DdeItemFormat16 {
                format,
                item: 0xc020,
            };
            assert!(named.selects_unadvise_link(true, format));
            assert_eq!(named.selects_unadvise_link(true, !format), format == 0);
            assert!(!named.selects_unadvise_link(false, format));
        }
    }

    #[test]
    fn data_flags_and_format_keep_every_guest_bit() {
        for bits in 0..=u16::MAX {
            let header = DdeData16 {
                flags: bits,
                format: !bits,
            };
            let [lo, hi] = bits.to_le_bytes();
            let bytes = [lo, hi, !lo, !hi];
            assert_eq!(header.encode(), bytes);
            assert_eq!(DdeData16::decode_prefix(&bytes), Some(header));
            assert_eq!(header.response(), hi & 0x10 != 0);
            assert_eq!(header.release_after_receive(), hi & 0x20 != 0);
            assert_eq!(header.acknowledge_requested(), hi & 0x80 != 0);
            assert_eq!(
                DdeData16::supports_inline_format(bits),
                [1, 4, 5, 6, 7, 11, 12].contains(&bits)
            );
        }
    }

    #[test]
    fn data_inline_text_begins_after_header_and_may_end_before_allocation() {
        let first = [
            0, 0xa0, 1, 0, b'3', b'6', b'5', b'6', b'0', b'5', b'6', 13, 10, 0,
        ];
        for end in 0..first.len() {
            assert!(DdeData16::decode_inline(&first[..end]).is_none());
        }
        let header = DdeData16::decode_inline(&first).unwrap();
        assert!(header.release_after_receive() && header.acknowledge_requested());
        assert!(!header.response());
        assert!(DdeData16::decode_inline(&[0, 0, 7, 0, 0, 0xbc]).is_some());
        assert!(DdeData16::decode_inline(&[0, 0, 4, 0, 1, 2, 3]).is_some());
        for format in [2, 3, 8, 9, 10, 0xc001] {
            let [lo, hi] = u16::to_le_bytes(format);
            assert!(DdeData16::decode_inline(&[0, 0, lo, hi, 0, 0]).is_none());
        }
    }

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

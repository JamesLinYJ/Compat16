//! Bounded framing for the fixed Windows 3.1 METAHEADER/METARECORD layout.
//!
//! GDI interprets drawing records. Return just the bytes validated by the
//! shared WMF parser. Record filtering runs at the playback boundary.

pub(super) const HEADER_BYTES: usize = formats::WMF_HEADER_BYTES;

pub(super) fn byte_length(header: &[u8]) -> Option<usize> {
    formats::parse_wmf_header(header)
        .ok()
        .map(|header| header.byte_length())
}

pub(super) fn validate(bytes: &[u8]) -> Option<&[u8]> {
    Some(formats::parse_wmf(bytes).ok()?.bytes())
}

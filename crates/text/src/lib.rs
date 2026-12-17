//! Strict, byte-aware text conversion for DOS and Win16 code pages.
#![forbid(unsafe_code)]

mod cells;
mod characters;
mod codepage;
mod convert;
mod detection;
mod dos_tables;
mod name;
mod stream;

pub use cells::{CellRole, DecodedCell, decode_text_row};
pub use characters::{EncodedCharacter, EncodedCharacters, encoded_characters};
pub use codepage::{CodePage, TextError};
pub use convert::{decode, encode};
pub use detection::{
    TextEncodingConflict, TextEncodingEvidence, TextEncodingSelection, detect_ansi_code_page,
    detect_program_ansi_code_page,
};
pub use dos_tables::{DosCodePageTables, dos_code_page_tables};
pub use name::uppercase_oem_name;
pub use stream::StreamDecoder;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod detection_tests;

//! Give the private metadata types Rust names without changing the COM ABI.

use proc_macro2::{TokenStream, TokenTree};
use std::ops::Range;

pub(super) fn project(source: &str) -> String {
    let mut names = Vec::new();
    collect(
        source.parse().expect("parse generated COM declarations"),
        &mut names,
    );
    let mut result = String::with_capacity(source.len());
    let mut offset = 0;
    for (span, name) in names {
        result.push_str(&source[offset..span.start]);
        result.push_str(name);
        offset = span.end;
    }
    result.push_str(&source[offset..]);
    result
}

// Recurse into link! signatures as well as ordinary Rust definitions. Only
// rename identifier tokens, preserving SDK symbols, string literals, layout,
// calling conventions, and the generator's original source locations by line.
fn collect(tokens: TokenStream, names: &mut Vec<(Range<usize>, &'static str)>) {
    let mut colons = 0;
    for token in tokens {
        // Qualified names such as T::IID belong to windows_core.
        let qualified = colons == 2;
        colons = match &token {
            TokenTree::Punct(p) if p.as_char() == ':' => colons + 1,
            _ => 0,
        };
        match token {
            TokenTree::Group(group) => collect(group.stream(), names),
            TokenTree::Ident(ident) => {
                if qualified {
                    continue;
                }
                let name = match ident.to_string().as_str() {
                    "BYTE" => "Byte",
                    "CLIPFORMAT" => "ClipFormat",
                    "CLSID" => "ClassId",
                    "DEVMODEW" => "DevModeW",
                    "DVTARGETDEVICE" => "DvTargetDevice",
                    "DWORD" => "DWord",
                    "FILETIME" => "FileTime",
                    "FORMATETC" => "FormatEtc",
                    "HBITMAP" => "HBitmap",
                    "HENHMETAFILE" => "HEnhMetafile",
                    "HGLOBAL" => "HGlobal",
                    "HMETAFILEPICT" => "HMetafilePict",
                    "HWND" => "HWnd",
                    "IID" => "InterfaceId",
                    "LOGPALETTE" => "LogPalette",
                    "LONG" => "Long",
                    "LONGLONG" => "LongLong",
                    "LPARAM" => "LParam",
                    "LPCOLESTR" => "ConstOleStrPtr",
                    "LPCRECT" => "ConstRectPtr",
                    "LPMSG" => "MsgPtr",
                    "LPOLESTR" => "OleStrPtr",
                    "LPSTGMEDIUM" => "StorageMediumPtr",
                    "LPVOID" => "VoidPtr",
                    "MSG" => "Msg",
                    "OLECHAR" => "OleChar",
                    "PALETTEENTRY" => "PaletteEntry",
                    "POINT" => "Point",
                    "POINTL" => "PointL",
                    "RECT" => "Rect",
                    "SIZE" => "Size",
                    "SIZEL" => "SizeL",
                    "SNB" => "StringNameBlock",
                    "STATSTG" => "StatStg",
                    "STGMEDIUM" => "StorageMedium",
                    "UINT" => "UInt",
                    "ULONG" => "ULong",
                    "ULONGLONG" => "ULongLong",
                    "WCHAR" => "WChar",
                    "WORD" => "Word",
                    "WPARAM" => "WParam",
                    _ => continue,
                };
                names.push((ident.span().byte_range(), name));
            }
            TokenTree::Punct(_) | TokenTree::Literal(_) => {}
        }
    }
}

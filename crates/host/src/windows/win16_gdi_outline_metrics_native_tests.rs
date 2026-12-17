//! Opt-in native oracle using only a private memory DC and owned font.

use crate::windows::{
    guest_text::GuestTextCodec, win16_drawing, win16_gdi::Win16Dcs,
    win16_gdi_objects::Win16Objects, win16_images::Win16Images,
};
use runtime::{
    Win16DrawingOperation as Op, Win16DrawingResult as DrawResult, Win16HostDc,
    Win16HostOutlineTextMetrics,
};
use std::{mem::size_of, ptr};
use windows_sys::Win32::Foundation::SIZE;
use windows_sys::Win32::Graphics::Gdi::{
    ANSI_CHARSET, CreateFontIndirectW, GetMapMode, GetOutlineTextMetricsW, GetTextMetricsW,
    GetViewportExtEx, GetWindowExtEx, HDC, HGDIOBJ, LOGFONTW, MM_ANISOTROPIC, MM_HIENGLISH,
    MM_HIMETRIC, MM_ISOTROPIC, MM_LOENGLISH, MM_LOMETRIC, MM_TEXT, MM_TWIPS, OUTLINETEXTMETRICW,
    SelectObject, SetMapMode, TEXTMETRICW, TMPF_TRUETYPE,
};
use zerocopy::{FromBytes, IntoBytes};

struct MemoryDc {
    dcs: Win16Dcs,
    token: Win16HostDc,
}

impl Drop for MemoryDc {
    fn drop(&mut self) {
        self.dcs.delete(self.token);
    }
}

struct OwnedSelectedFont {
    dc: HDC,
    font: HGDIOBJ,
    previous: HGDIOBJ,
}

impl OwnedSelectedFont {
    fn arial(dc: HDC) -> Self {
        let mut description = LOGFONTW {
            lfHeight: -24,
            lfCharSet: ANSI_CHARSET,
            ..Default::default()
        };
        let face: Vec<u16> = "Arial".encode_utf16().collect();
        description.lfFaceName[..face.len()].copy_from_slice(&face);
        // SAFETY: Fully initialized LOGFONTW, including terminated face name.
        let font = unsafe { CreateFontIndirectW(&description) };
        assert!(
            !font.is_null(),
            "CreateFontIndirectW must create an owned font"
        );
        // Establish ownership before a selection assertion can unwind.
        let mut owned = Self {
            dc,
            font,
            previous: ptr::null_mut(),
        };
        // SAFETY: This test owns the font and retains the memory DC lease.
        let previous = unsafe { SelectObject(dc, font) };
        assert!(
            !previous.is_null() && previous as usize != usize::MAX,
            "SelectObject must select the owned font"
        );
        owned.previous = previous;
        owned
    }
}

impl Drop for OwnedSelectedFont {
    fn drop(&mut self) {
        // SAFETY: This guard is dropped before the surrounding lease and DC.
        // Restore the original font before deleting only the test-created font.
        unsafe {
            if !self.previous.is_null() {
                SelectObject(self.dc, self.previous);
            }
            crate::windows::win32_safe::delete_object(self.font);
        }
    }
}

struct MappingMode {
    dc: HDC,
    previous: i32,
}

impl Drop for MappingMode {
    fn drop(&mut self) {
        // SAFETY: Only this test's leased DC was changed by the guard.
        if self.previous != 0 {
            unsafe {
                SetMapMode(self.dc, self.previous);
            }
        }
    }
}

#[test]
#[ignore = "requires native Windows GDI and an installed TrueType font"]
fn get_outline_text_metrics_native_matches_fixed_and_scaled_modes() {
    let dcs = Win16Dcs::with_text_codec(GuestTextCodec::new(1252).unwrap());
    let token = dcs
        .create_compatible(None)
        .unwrap()
        .expect("private memory DC");
    let owned_dc = MemoryDc { dcs, token };
    let lease = owned_dc
        .dcs
        .lease_dc(token)
        .unwrap()
        .expect("memory DC lease");
    let dc = lease.native();
    let _font = OwnedSelectedFont::arial(dc);
    let mut selected = TEXTMETRICW::default();
    // SAFETY: Leased DC and correctly sized writable native metrics.
    assert_ne!(unsafe { GetTextMetricsW(dc, &mut selected) }, 0);
    // A missing/substituted raster font is a failure, never a silent skip.
    assert_ne!(
        selected.tmPitchAndFamily & TMPF_TRUETYPE,
        0,
        "Arial or its installed substitute must be TrueType"
    );
    // SAFETY: GetMapMode reads the mapping mode of a live DC.
    assert_eq!(unsafe { GetMapMode(dc) }, MM_TEXT);

    let actual = assert_mode_matches_oracle(&owned_dc.dcs, token, dc, MM_TEXT);
    for mode in [
        MM_LOMETRIC,
        MM_HIMETRIC,
        MM_LOENGLISH,
        MM_HIENGLISH,
        MM_TWIPS,
        MM_ISOTROPIC,
        MM_ANISOTROPIC,
    ] {
        let mapping = MappingMode {
            dc,
            // SAFETY: The leased DC is private to this test.
            previous: unsafe { SetMapMode(dc, mode) },
        };
        assert_eq!(mapping.previous, MM_TEXT);
        let before = if matches!(mode, MM_ISOTROPIC | MM_ANISOTROPIC) {
            set_scaled_extents(&owned_dc.dcs, token, mode);
            let (window, viewport) = extents(dc);
            assert_eq!(window, (120, 120));
            if mode == MM_ANISOTROPIC {
                assert_eq!(viewport, (240, 360));
            } else {
                // Isotropic mode can adjust the viewport to the device aspect.
                assert!(viewport.0 > window.0 && viewport.1 > window.1);
            }
            Some((window, viewport))
        } else {
            None
        };
        assert_mode_matches_oracle(&owned_dc.dcs, token, dc, mode);
        if let Some(before) = before {
            assert_eq!(extents(dc), before);
        }
        drop(mapping);
    }
    assert_eq!(
        assert_mode_matches_oracle(&owned_dc.dcs, token, dc, MM_TEXT),
        actual
    );
}

fn set_scaled_extents(dcs: &Win16Dcs, token: Win16HostDc, mode: i32) {
    let mut objects = Win16Objects::new();
    let images = Win16Images::new(GuestTextCodec::new(1252).unwrap());
    for op in [
        Op::SetWindowExtEx {
            dc: token,
            x: 120,
            y: 120,
        },
        Op::SetViewportExtEx {
            dc: token,
            x: 240,
            y: 360,
        },
    ] {
        assert!(
            matches!(
                win16_drawing::execute(dcs, &mut objects, &images, op).unwrap(),
                DrawResult::BoolSize { success: true, .. }
            ),
            "setting extents for mode {mode}"
        );
    }
}

fn extents(dc: HDC) -> ((i32, i32), (i32, i32)) {
    let mut window = SIZE { cx: 0, cy: 0 };
    let mut viewport = SIZE { cx: 0, cy: 0 };
    // SAFETY: A live DC and a writable SIZE for each synchronous query.
    unsafe {
        assert_ne!(GetWindowExtEx(dc, &mut window), 0);
        assert_ne!(GetViewportExtEx(dc, &mut viewport), 0);
    }
    ((window.cx, window.cy), (viewport.cx, viewport.cy))
}

fn assert_mode_matches_oracle(
    dcs: &Win16Dcs,
    token: Win16HostDc,
    dc: HDC,
    mode: i32,
) -> Win16HostOutlineTextMetrics {
    // SAFETY: GetMapMode reads the mapping mode of a live DC.
    assert_eq!(unsafe { GetMapMode(dc) }, mode);
    // Independent native oracle: no production parser or fixed-field encoder.
    // SAFETY: GetOutlineTextMetricsW writes into a caller-owned aligned buffer of the byte count passed with it, or null to query the size.
    let required = unsafe { GetOutlineTextMetricsW(dc, 0, ptr::null_mut()) } as usize;
    assert!(
        required >= size_of::<OUTLINETEXTMETRICW>(),
        "native outline query must succeed"
    );
    let mut storage = vec![0usize; required.div_ceil(size_of::<usize>())];
    let pointer = storage.as_mut_ptr().cast::<OUTLINETEXTMETRICW>();
    // SAFETY: usize storage supplies native alignment and enough writable bytes.
    let copied =
        unsafe { GetOutlineTextMetricsW(dc, required.try_into().unwrap(), pointer) } as usize;
    assert!((size_of::<OUTLINETEXTMETRICW>()..=required).contains(&copied));
    // SAFETY: GDI initialized the complete aligned structure in storage.
    let native = unsafe { &*pointer };
    assert_eq!(
        native.otmSize as usize, copied,
        "native otmSize must describe the returned allocation, including names"
    );
    let actual = dcs
        .get_outline_text_metrics(token)
        .unwrap()
        .unwrap_or_else(|| panic!("mapping mode {mode} must return metrics"));
    let fixed = &actual.fixed;
    assert_eq!(fixed.len(), 106);
    assert_eq!(
        &fixed[..2],
        &[0, 0],
        "guest size is populated by the runtime packer"
    );
    // Read fields individually at the original packed Win16 offsets. Do not
    // construct expected bytes with encode_outline_fixed or an equivalent codec.
    macro_rules! signed {
        ($offset:expr, $expected:expr) => {
            assert_eq!(
                i32::from(i16::from_le_bytes([fixed[$offset], fixed[$offset + 1]])),
                $expected,
                "signed field at {}",
                $offset
            );
        };
    }
    macro_rules! unsigned {
        ($offset:expr, $expected:expr) => {
            assert_eq!(
                u32::from(u16::from_le_bytes([fixed[$offset], fixed[$offset + 1]])),
                $expected,
                "unsigned field at {}",
                $offset
            );
        };
    }
    let text = &native.otmTextMetrics;
    signed!(2, text.tmHeight);
    signed!(4, text.tmAscent);
    signed!(6, text.tmDescent);
    signed!(8, text.tmInternalLeading);
    signed!(10, text.tmExternalLeading);
    signed!(12, text.tmAveCharWidth);
    signed!(14, text.tmMaxCharWidth);
    signed!(16, text.tmWeight);
    assert_eq!(
        &fixed[18..21],
        &[text.tmItalic, text.tmUnderlined, text.tmStruckOut]
    );
    assert_eq!(text.tmCharSet, ANSI_CHARSET);
    assert_eq!(fixed[21], text.tmDefaultChar.wrapping_sub(1) as u8);
    assert_eq!(fixed[22], text.tmLastChar.min(255) as u8);
    // Standard ANSI TrueType marker characters are ASCII in CP1252. Verify the
    // premise rather than reusing the adapter's character conversion helper.
    assert!(text.tmDefaultChar <= 127 && text.tmBreakChar <= 127);
    assert_eq!(fixed[23], text.tmDefaultChar as u8);
    assert_eq!(fixed[24], text.tmBreakChar as u8);
    assert_eq!(fixed[25], text.tmPitchAndFamily);
    assert_eq!(fixed[26], text.tmCharSet);
    signed!(27, text.tmOverhang);
    signed!(29, text.tmDigitizedAspectX);
    signed!(31, text.tmDigitizedAspectY);
    assert_eq!(fixed[33], native.otmFiller);
    let panose = &native.otmPanoseNumber;
    assert_eq!(
        &fixed[34..44],
        &[
            panose.bFamilyType,
            panose.bSerifStyle,
            panose.bWeight,
            panose.bProportion,
            panose.bContrast,
            panose.bStrokeVariation,
            panose.bArmStyle,
            panose.bLetterform,
            panose.bMidline,
            panose.bXHeight,
        ]
    );
    unsigned!(44, native.otmfsSelection);
    unsigned!(46, native.otmfsType);
    signed!(48, native.otmsCharSlopeRise);
    signed!(50, native.otmsCharSlopeRun);
    signed!(52, native.otmItalicAngle);
    unsigned!(54, native.otmEMSquare);
    signed!(56, native.otmAscent);
    signed!(58, native.otmDescent);
    unsigned!(60, native.otmLineGap);
    unsigned!(62, native.otmsCapEmHeight);
    unsigned!(64, native.otmsXHeight);
    signed!(66, native.otmrcFontBox.left);
    signed!(68, native.otmrcFontBox.top);
    signed!(70, native.otmrcFontBox.right);
    signed!(72, native.otmrcFontBox.bottom);
    signed!(74, native.otmMacAscent);
    signed!(76, native.otmMacDescent);
    unsigned!(78, native.otmMacLineGap);
    unsigned!(80, native.otmusMinimumPPEM);
    signed!(82, native.otmptSubscriptSize.x);
    signed!(84, native.otmptSubscriptSize.y);
    signed!(86, native.otmptSubscriptOffset.x);
    signed!(88, native.otmptSubscriptOffset.y);
    signed!(90, native.otmptSuperscriptSize.x);
    signed!(92, native.otmptSuperscriptSize.y);
    signed!(94, native.otmptSuperscriptOffset.x);
    signed!(96, native.otmptSuperscriptOffset.y);
    unsigned!(98, native.otmsStrikeoutSize);
    signed!(100, native.otmsStrikeoutPosition);
    // Win16 differs from the native struct: position at 102, then size at 104.
    signed!(102, native.otmsUnderscorePosition);
    assert_eq!(
        i32::from(i16::from_le_bytes([fixed[104], fixed[105]])),
        native.otmsUnderscoreSize
    );
    if mode == MM_TEXT {
        assert_ne!(
            native.otmsUnderscorePosition, native.otmsUnderscoreSize,
            "the selected font must distinguish the two underscore fields"
        );
    }
    // Native name members contain relative byte offsets, not live pointers.
    // Inspect UTF-16 units directly, independently of copy_outline_name.
    let units: &[u16] = FromBytes::ref_from_bytes(&storage.as_bytes()[..copied & !1])
        .expect("aligned outline name bytes");
    for (index, offset) in [
        native.otmpFamilyName,
        native.otmpFaceName,
        native.otmpStyleName,
        native.otmpFullName,
    ]
    .into_iter()
    .enumerate()
    {
        let offset = offset as usize;
        assert!(
            offset >= size_of::<OUTLINETEXTMETRICW>()
                && offset < copied
                && offset.is_multiple_of(2)
        );
        let tail = &units[offset / 2..];
        let end = tail
            .iter()
            .position(|unit| *unit == 0)
            .expect("native name terminator");
        assert_eq!(actual.names[index], tail[..end], "native name {index}");
        assert!(!actual.names[index].contains(&0));
    }
    assert!(!actual.names[0].is_empty() && !actual.names[1].is_empty());

    actual
}

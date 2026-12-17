//! Paint a decoded DOS text page in the same HWND used for VGA scanout.
use devices::video::ConsoleSnapshot;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    CLR_INVALID, CreateFontW, DEFAULT_CHARSET, DSTINVERT, DeleteObject, ETO_CLIPPED, ETO_OPAQUE,
    ExtTextOutW, FF_MODERN, FIXED_PITCH, FW_NORMAL, HDC, NONANTIALIASED_QUALITY, PatBlt, RestoreDC,
    SaveDC, SelectObject, SetBkColor, SetTextColor,
};
use windows_sys::Win32::System::Console::{
    CHAR_INFO, COMMON_LVB_LEADING_BYTE, COMMON_LVB_TRAILING_BYTE,
};

// Win32 COLORREF stores red in the least significant byte.
const PALETTE: [u32; 16] = [
    0x000000, 0xaa0000, 0x00aa00, 0xaaaa00, 0x0000aa, 0xaa00aa, 0x0055aa, 0xaaaaaa, 0x555555,
    0xff5555, 0x55ff55, 0xffff55, 0x5555ff, 0xff55ff, 0x55ffff, 0xffffff,
];

pub(crate) struct TextFrame {
    columns: u8,
    rows: u8,
    cells: Vec<CHAR_INFO>,
    cursor: (u8, u8, u16),
}

fn edge(cell: usize, extent: i32, count: u8) -> i32 {
    (cell as i64 * i64::from(extent) / i64::from(count)) as i32
}

impl TextFrame {
    pub(crate) fn new(screen: &ConsoleSnapshot, cells: Vec<CHAR_INFO>) -> Self {
        Self {
            columns: screen.columns,
            rows: screen.rows,
            cells,
            cursor: (screen.cursor_column, screen.cursor_row, screen.cursor_shape),
        }
    }

    pub(super) fn paint(&self, dc: HDC, width: i32, height: i32) -> bool {
        if width == 0 || height == 0 {
            return true;
        }
        if self.columns == 0
            || self.rows == 0
            || self.cells.len() != usize::from(self.columns) * usize::from(self.rows)
        {
            return false;
        }
        // SAFETY: The paint session owns a live DC. The static family name
        // remains valid and the previous GDI selection is restored before deletion.
        unsafe {
            let saved = SaveDC(dc);
            if saved == 0 {
                return false;
            }
            let font = CreateFontW(
                (height / i32::from(self.rows)).max(1),
                (width / i32::from(self.columns)).max(1),
                0,
                0,
                FW_NORMAL as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                0,
                0,
                NONANTIALIASED_QUALITY.into(),
                (FIXED_PITCH | FF_MODERN).into(),
                windows_sys::core::w!("Consolas"),
            );
            let painted = !font.is_null()
                && !SelectObject(dc, font).is_null()
                && self.paint_rows(dc, width, height);
            let restored = RestoreDC(dc, saved) != 0;
            let released = font.is_null() || DeleteObject(font) != 0;
            painted && restored && released
        }
    }

    fn paint_rows(&self, dc: HDC, width: i32, height: i32) -> bool {
        // Columns are a byte count. Draw adjacent equal-attribute cells in
        // one call, keeping both halves of a DBCS character in the same run.
        let mut text = [0u16; 256];
        let mut advances = [0i32; 256];
        let x = |i| edge(i, width, self.columns);
        let y = |i| edge(i, height, self.rows);
        for (line, cells) in self.cells.chunks_exact(self.columns.into()).enumerate() {
            let mut at = 0;
            while at < cells.len() {
                let start = at;
                let colors = cells[at].Attributes & 0xff;
                let mut n = 0;
                while at < cells.len() && cells[at].Attributes & 0xff == colors {
                    let cell = cells[at];
                    let double = cell.Attributes & COMMON_LVB_LEADING_BYTE != 0
                        && cells
                            .get(at + 1)
                            .is_some_and(|c| c.Attributes & COMMON_LVB_TRAILING_BYTE != 0);
                    let next = at + if double { 2 } else { 1 };
                    // SAFETY: The DOS adapter fills CHAR_INFO's UnicodeChar field.
                    let glyph = unsafe { cell.Char.UnicodeChar };
                    text[n] = if glyph == 0 { 32 } else { glyph };
                    advances[n] = x(next) - x(at);
                    at = next;
                    n += 1;
                }
                let rect = RECT {
                    left: x(start),
                    top: y(line),
                    right: x(at),
                    bottom: y(line + 1),
                };
                if rect.right <= rect.left || rect.bottom <= rect.top {
                    continue;
                }
                // SAFETY: The paint DC and bounds are live for this call.
                // n never exceeds the number of byte cells in a single row.
                let ok = unsafe {
                    SetTextColor(dc, PALETTE[(colors & 15) as usize]) != CLR_INVALID
                        && SetBkColor(dc, PALETTE[(colors >> 4) as usize]) != CLR_INVALID
                        && ExtTextOutW(
                            dc,
                            rect.left,
                            rect.top,
                            ETO_CLIPPED | ETO_OPAQUE,
                            &rect,
                            text.as_ptr(),
                            n as u32,
                            advances.as_ptr(),
                        ) != 0
                };
                if !ok {
                    return false;
                }
            }
        }
        let (col, row, shape) = self.cursor;
        if shape & 0x2000 != 0 || col >= self.columns || row >= self.rows {
            return true;
        }
        let (col, row) = (usize::from(col), usize::from(row));
        let h = y(row + 1) - y(row);
        let start = i32::from((shape >> 8) & 31);
        let end = i32::from(shape & 31);
        if start > end || h == 0 || x(col + 1) == x(col) {
            return true;
        }
        let lines = if end < 8 {
            8
        } else if end < 16 {
            16
        } else {
            32
        };
        let top = y(row) + h * start / lines;
        let bottom = y(row) + h * (end + 1) / lines;
        // SAFETY: Invert only the visible cursor rectangle on this paint DC.
        unsafe {
            PatBlt(
                dc,
                x(col),
                top,
                x(col + 1) - x(col),
                (bottom - top).max(1),
                DSTINVERT,
            ) != 0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::edge;

    #[test]
    fn adjoining_cells_fill_resized_client_without_rounding_gaps() {
        for width in [1, 79, 641, 1280, 1923] {
            for columns in [40, 80] {
                let positions: Vec<_> = (0..=usize::from(columns))
                    .map(|i| edge(i, width, columns))
                    .collect();
                assert_eq!(positions[0], 0);
                assert_eq!(positions.last(), Some(&width));
                assert!(positions.windows(2).all(|pair| pair[0] <= pair[1]));
                assert_eq!(
                    positions
                        .windows(3)
                        .map(|p| p[2] - p[0])
                        .step_by(2)
                        .sum::<i32>(),
                    width
                );
            }
        }
    }
}

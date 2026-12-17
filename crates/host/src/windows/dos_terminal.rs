//! A small ANSI.SYS-style console for windowed DOS standard streams.
//! Control sequences can cross arbitrary write boundaries. No sequence is
//! forwarded to the user's terminal, and guest bytes never become host input.
use devices::video::{ConsoleSnapshot, TextCell};
use text_codec::CodePage;

const ANSI_TO_PC: [u8; 8] = [0, 4, 2, 6, 1, 5, 3, 7];
const MAX_PARAMS: usize = 16;

#[derive(Clone, Copy, Default)]
enum State {
    #[default]
    Text,
    Escape,
    Csi,
    Discard,
}

pub(super) struct Terminal {
    pub screen: ConsoleSnapshot,
    page: CodePage,
    pending_lead: Option<u8>,
    state: State,
    params: [u16; MAX_PARAMS],
    current: usize,
    attr: u8,
    saved: (u8, u8),
    wrap_pending: bool,
    pub dirty: bool,
}

impl Terminal {
    pub fn new(page: CodePage) -> Self {
        Self {
            screen: ConsoleSnapshot {
                mode: 3,
                columns: 80,
                rows: 25,
                cells: vec![TextCell::default(); 80 * 25],
                cursor_column: 0,
                cursor_row: 0,
                cursor_shape: 0x0607,
                version: 0,
            },
            page,
            pending_lead: None,
            state: State::Text,
            params: [0; MAX_PARAMS],
            current: 0,
            attr: 7,
            saved: (0, 0),
            wrap_pending: false,
            dirty: false,
        }
    }

    pub fn sync(&mut self, screen: &ConsoleSnapshot) {
        self.screen.clone_from(screen);
        self.wrap_pending = false;
        self.dirty = false;
    }

    pub fn write(&mut self, data: &[u8]) {
        for &byte in data {
            match self.state {
                State::Escape => {
                    self.state = if byte == b'[' {
                        self.params.fill(0);
                        self.current = 0;
                        State::Csi
                    } else {
                        State::Text
                    };
                }
                State::Csi => match byte {
                    b'0'..=b'9' => {
                        let value = &mut self.params[self.current];
                        *value = value
                            .saturating_mul(10)
                            .saturating_add(u16::from(byte - b'0'));
                    }
                    b';' if self.current + 1 < MAX_PARAMS => self.current += 1,
                    0x40..=0x7e => {
                        self.state = State::Text;
                        self.command(byte);
                    }
                    _ => self.state = State::Discard,
                },
                State::Discard => {
                    if (0x40..=0x7e).contains(&byte) {
                        self.state = State::Text;
                    }
                }
                State::Text => self.character(byte),
            }
        }
    }

    fn character(&mut self, byte: u8) {
        if let Some(lead) = self.pending_lead.take() {
            if self.page.decode(&[lead, byte]).is_ok() && self.screen.columns >= 2 {
                if self.screen.cursor_column == self.screen.columns - 1 {
                    self.wrap_pending = true;
                }
                self.put(lead);
                self.put(byte);
                return;
            }
            self.put(b'?');
        }
        match byte {
            0x1b => self.state = State::Escape,
            b'\r' => self.position(0, i32::from(self.screen.cursor_row)),
            b'\n' => self.line_feed(),
            8 => self.move_by(-1, 0),
            9 => self.move_by(8 - i32::from(self.screen.cursor_column % 8), 0),
            0..=31 => {}
            0x81..=0xfe if self.page == CodePage::Cp936 => self.pending_lead = Some(byte),
            _ => self.put(byte),
        }
    }

    fn at(&self) -> usize {
        usize::from(self.screen.cursor_row) * usize::from(self.screen.columns)
            + usize::from(self.screen.cursor_column)
    }

    fn put(&mut self, byte: u8) {
        if self.wrap_pending {
            self.screen.cursor_column = 0;
            self.line_feed();
        }
        let at = self.at();
        let cell = TextCell {
            character: byte,
            attribute: self.attr,
        };
        self.dirty |= self.screen.cells[at] != cell;
        self.screen.cells[at] = cell;
        self.wrap_pending = self.screen.cursor_column + 1 == self.screen.columns;
        if !self.wrap_pending {
            self.move_by(1, 0);
        }
    }

    fn position(&mut self, x: i32, y: i32) {
        self.screen.cursor_column = x.clamp(0, i32::from(self.screen.columns) - 1) as u8;
        self.screen.cursor_row = y.clamp(0, i32::from(self.screen.rows) - 1) as u8;
        self.wrap_pending = false;
        self.dirty = true;
    }

    fn move_by(&mut self, x: i32, y: i32) {
        self.position(
            i32::from(self.screen.cursor_column) + x,
            i32::from(self.screen.cursor_row) + y,
        );
    }

    fn line_feed(&mut self) {
        if self.screen.cursor_row + 1 == self.screen.rows {
            let width = usize::from(self.screen.columns);
            let last = self.screen.cells.len() - width;
            self.screen.cells.copy_within(width.., 0);
            self.screen.cells[last..].fill(TextCell {
                character: b' ',
                attribute: self.attr,
            });
        }
        self.move_by(0, 1);
    }

    fn command(&mut self, byte: u8) {
        let n = i32::from(self.params[0].max(1));
        match byte {
            b'A' => self.move_by(0, -n),
            b'B' => self.move_by(0, n),
            b'C' => self.move_by(n, 0),
            b'D' => self.move_by(-n, 0),
            b'H' | b'f' => self.position(i32::from(self.params[1].max(1)) - 1, n - 1),
            b's' => self.saved = (self.screen.cursor_column, self.screen.cursor_row),
            b'u' => self.position(self.saved.0.into(), self.saved.1.into()),
            b'J' | b'K' => {
                let at = self.at();
                let width = usize::from(self.screen.columns);
                let start = at - at % width;
                let (from, to) = if byte == b'K' {
                    (start, start + width)
                } else {
                    (0, self.screen.cells.len())
                };
                let range = match self.params[0] {
                    0 => at..to,
                    1 => from..at + 1,
                    2 => from..to,
                    _ => return,
                };
                self.screen.cells[range].fill(TextCell {
                    character: b' ',
                    attribute: self.attr,
                });
                if byte == b'J' && self.params[0] == 2 {
                    self.position(0, 0);
                }
                self.dirty = true;
            }
            b'm' => {
                for &code in &self.params[..=self.current] {
                    self.attr = match code {
                        0 => 7,
                        1 => self.attr | 8,
                        5 => self.attr | 0x80,
                        7 => self.attr.rotate_left(4),
                        22 => self.attr & !8,
                        25 => self.attr & !0x80,
                        30..=37 => (self.attr & 0xf8) | ANSI_TO_PC[code as usize - 30],
                        39 => (self.attr & 0xf0) | 7,
                        40..=47 => (self.attr & 0x8f) | (ANSI_TO_PC[code as usize - 40] << 4),
                        49 => self.attr & 15,
                        _ => self.attr,
                    };
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_color_and_relative_cursor_writes_repaint_the_same_menu_row() {
        let mut term = Terminal::new(CodePage::Cp437);
        for &byte in b"\x1b[44m\x1b[1;37m ABC \x1b[m\x1b[1C\x1b[6D" {
            term.write(&[byte]);
        }
        assert_eq!(
            term.screen.cells[1],
            TextCell {
                character: b'A',
                attribute: 0x1f
            }
        );
        assert_eq!(term.at(), 0);
        term.write(b"OK\x1b[K");
        assert_eq!(
            term.screen.cells[1],
            TextCell {
                character: b'K',
                attribute: 7
            }
        );
        assert_eq!(term.screen.cells[3], TextCell::default());
    }

    #[test]
    fn bounds_wrap_scroll_and_discard_excess_parameters() {
        let mut term = Terminal::new(CodePage::Cp437);
        term.write(b"\x1b[99999999;99999999HXZ");
        assert_eq!(term.screen.cells[1919].character, b'X');
        assert_eq!(term.screen.cells[1920].character, b'Z');
        term.write(b"\x1b[2J\x1b[;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;;mB");
        assert_eq!(term.screen.cells[0].character, b'B');
        assert_eq!(term.at(), 1);
        assert_eq!(term.screen.cells.len(), 2000);
    }

    #[test]
    fn a_split_dbcs_pair_stays_on_one_row() {
        let mut term = Terminal::new(CodePage::Cp936);
        term.write(b"\x1b[1;80H\xd6");
        assert_eq!(term.screen.cells[79], TextCell::default());
        term.write(&[0xd0]);
        assert_eq!(term.screen.cells[80].character, 0xd6);
        assert_eq!(term.screen.cells[81].character, 0xd0);
    }
}

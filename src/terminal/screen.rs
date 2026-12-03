use eframe::egui::Color32;
use std::collections::VecDeque;

const HISTORY: usize = 1800;
pub const INK: Color32 = Color32::from_gray(225);

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub fg: Color32,
    pub bg: Color32,
}

impl Default for Style {
    fn default() -> Self { Self { fg: INK, bg: Color32::TRANSPARENT } }
}

#[derive(Clone, Copy)]
pub struct Cell {
    pub ch: char,
    pub style: Style,
}

impl Default for Cell {
    fn default() -> Self { Self { ch: ' ', style: Style::default() } }
}

#[derive(Default)]
enum Sequence {
    #[default]
    Text,
    Escape,
    Csi(Vec<u8>),
    String { escape: bool },
    Charset,
}

pub struct Screen {
    cols: usize,
    rows: Vec<Vec<Cell>>,
    history: VecDeque<Vec<Cell>>,
    position: (usize, usize),
    saved_position: (usize, usize),
    show_cursor: bool,
    pub application_cursor: bool,
    pub bracketed_paste: bool,
    scroll_region: (usize, usize),
    main_rows: Option<(Vec<Vec<Cell>>, (usize, usize))>,
    style: Style,
    sequence: Sequence,
    utf8: Vec<u8>,
    pub printed_text: bool,
}

impl Screen {
    pub fn new(cols: i16, rows: i16) -> Self {
        let mut screen = Self {
            cols: cols as usize, rows: Vec::new(), history: VecDeque::new(), position: (0, 0),
            saved_position: (0, 0), show_cursor: true, application_cursor: false, bracketed_paste: false,
            scroll_region: (0, 0), main_rows: None, style: Style::default(),
            sequence: Sequence::Text, utf8: Vec::new(), printed_text: false,
        };
        screen.resize(cols, rows);
        screen
    }

    pub fn size(&self) -> (i16, i16) { (self.cols as i16, self.rows.len() as i16) }

    pub fn resize(&mut self, cols: i16, rows: i16) {
        self.cols = cols as usize;
        let rows = rows as usize;
        while self.rows.len() > rows && self.position.1 >= rows {
            let line = self.rows.remove(0);
            self.remember(line);
            self.position.1 -= 1;
        }
        self.rows.resize_with(rows, Vec::new);
        if let Some((main, cursor)) = &mut self.main_rows {
            main.resize_with(rows, Vec::new);
            cursor.0 = cursor.0.min(self.cols - 1);
            cursor.1 = cursor.1.min(rows - 1);
        }
        self.position.0 = self.position.0.min(self.cols - 1);
        self.position.1 = self.position.1.min(rows - 1);
        self.scroll_region = (0, rows - 1);
    }

    pub fn len(&self) -> usize { self.history_len() + self.rows.len() }

    pub fn row(&self, index: usize) -> &[Cell] {
        let history = self.history_len();
        if index < history { &self.history[index] } else { &self.rows[index - history] }
    }

    pub fn cursor(&self) -> Option<(usize, usize)> {
        self.show_cursor.then_some((self.position.0.min(self.cols - 1), self.position.1 + self.history_len()))
    }

    fn history_len(&self) -> usize {
        if self.main_rows.is_some() { 0 } else { self.history.len() }
    }

    pub fn feed(&mut self, input: &[u8]) {
        for &byte in input {
            match std::mem::take(&mut self.sequence) {
                Sequence::Text => match byte {
                    0x1b => self.sequence = Sequence::Escape,
                    b'\r' => self.position.0 = 0,
                    b'\n' | 0x0b | 0x0c => self.line_feed(),
                    8 => self.position.0 = self.position.0.saturating_sub(1),
                    b'\t' => self.position.0 = ((self.position.0 / 8 + 1) * 8).min(self.cols - 1),
                    0x20..=0x7e => {
                        if !self.utf8.is_empty() { self.utf8.clear(); self.print('�'); }
                        self.print(char::from(byte));
                    }
                    0x80..=0xff => {
                        self.utf8.push(byte);
                        match std::str::from_utf8(&self.utf8) {
                            Ok(value) => {
                                let ch = value.chars().next().unwrap();
                                self.utf8.clear();
                                self.print(ch);
                            }
                            Err(error) if error.error_len().is_some() => {
                                self.utf8.clear();
                                self.print('�');
                            }
                            Err(_) => {}
                        }
                    }
                    _ => {}
                },
                Sequence::Escape => match byte {
                    b'[' => self.sequence = Sequence::Csi(Vec::new()),
                    b']' | b'P' | b'_' | b'^' => self.sequence = Sequence::String { escape: false },
                    b'(' | b')' => self.sequence = Sequence::Charset,
                    b'7' => self.saved_position = self.position,
                    b'8' => self.restore_cursor(),
                    b'D' => self.line_feed(),
                    b'E' => { self.position.0 = 0; self.line_feed(); }
                    b'M' if self.position.1 == self.scroll_region.0 => self.scroll_down(1),
                    b'M' => self.position.1 = self.position.1.saturating_sub(1),
                    b'c' => *self = Self::new(self.cols as i16, self.rows.len() as i16),
                    _ => {}
                },
                Sequence::Csi(mut sequence) => match byte {
                    0x40..=0x7e => self.csi(&sequence, byte),
                    0x1b => self.sequence = Sequence::Escape,
                    0x20..=0x3f if sequence.len() < 128 => { sequence.push(byte); self.sequence = Sequence::Csi(sequence); }
                    _ => {}
                },
                Sequence::String { escape } => {
                    if byte != 7 && !(escape && byte == b'\\') {
                        self.sequence = Sequence::String { escape: byte == 0x1b };
                    }
                }
                Sequence::Charset => {}
            }
        }
    }

    fn print(&mut self, ch: char) {
        self.printed_text |= !ch.is_whitespace();
        if self.position.0 >= self.cols {
            self.position.0 = 0;
            self.line_feed();
        }
        let (col, row) = self.position;
        let line = &mut self.rows[row];
        if line.len() <= col { line.resize(col + 1, Cell::default()); }
        line[col] = Cell { ch, style: self.style };
        self.position.0 += 1;
    }

    fn remember(&mut self, line: Vec<Cell>) {
        if self.main_rows.is_none() {
            if self.history.len() == HISTORY { self.history.pop_front(); }
            self.history.push_back(line);
        }
    }

    fn line_feed(&mut self) {
        if self.position.1 == self.scroll_region.1 { self.scroll_up(1); }
        else { self.position.1 = (self.position.1 + 1).min(self.rows.len() - 1); }
    }

    fn scroll_up(&mut self, count: usize) {
        let (first, last) = self.scroll_region;
        for _ in 0..count.min(last - first + 1) {
            let row = self.rows.remove(first);
            self.rows.insert(last, Vec::new());
            if first == 0 { self.remember(row); }
        }
    }

    fn scroll_down(&mut self, count: usize) {
        let (first, last) = self.scroll_region;
        for _ in 0..count.min(last - first + 1) {
            self.rows.remove(last);
            self.rows.insert(first, Vec::new());
        }
    }

    fn restore_cursor(&mut self) {
        self.position = (self.saved_position.0.min(self.cols - 1), self.saved_position.1.min(self.rows.len() - 1));
    }

    fn csi(&mut self, args: &[u8], code: u8) {
        let private = args.first() == Some(&b'?');
        let args = std::str::from_utf8(if private { &args[1..] } else { args }).unwrap_or_default();
        let values: Vec<usize> = args.split([';', ':']).map(|arg| arg.parse().unwrap_or(0)).collect();
        let n = values[0].max(1);
        let last_row = self.rows.len() - 1;
        if private {
            if code == b'h' || code == b'l' {
                let enabled = code == b'h';
                for mode in values {
                    match mode {
                        1 => self.application_cursor = enabled,
                        25 => self.show_cursor = enabled,
                        1047 | 1049 if enabled && self.main_rows.is_none() => {
                            let blank = vec![Vec::new(); self.rows.len()];
                            self.main_rows = Some((std::mem::replace(&mut self.rows, blank), self.position));
                            self.position = (0, 0);
                        }
                        1047 | 1049 if !enabled => {
                            if let Some((rows, position)) = self.main_rows.take() {
                                self.rows = rows;
                                self.position = position;
                            }
                            self.scroll_region = (0, self.rows.len() - 1);
                        }
                        2004 => self.bracketed_paste = enabled,
                        _ => {}
                    }
                }
            }
            return;
        }
        match code {
            b'A' | b'F' => self.position.1 = self.position.1.saturating_sub(n),
            b'B' | b'E' => self.position.1 = self.position.1.saturating_add(n).min(last_row),
            b'C' | b'a' => self.position.0 = self.position.0.saturating_add(n).min(self.cols - 1),
            b'D' => self.position.0 = self.position.0.saturating_sub(n),
            b'G' | b'`' => self.position.0 = (n - 1).min(self.cols - 1),
            b'd' => self.position.1 = (n - 1).min(last_row),
            b'H' | b'f' => self.position = (
                values.get(1).copied().unwrap_or(1).saturating_sub(1).min(self.cols - 1), (n - 1).min(last_row),
            ),
            b'J' => self.erase_display(values[0]),
            b'K' => self.erase_line(values[0]),
            b'X' | b'P' | b'@' => self.edit_cells(code, n),
            b'S' => self.scroll_up(n),
            b'T' => self.scroll_down(n),
            b'L' | b'M' => {
                let (first, last) = self.scroll_region;
                if (first..=last).contains(&self.position.1) {
                    self.scroll_region.0 = self.position.1;
                    if code == b'L' { self.scroll_down(n); } else { self.scroll_up(n); }
                    self.scroll_region.0 = first;
                }
            }
            b'r' => {
                let first = (n - 1).min(last_row);
                let last = values.get(1).copied().filter(|end| *end > 0).map_or(last_row, |end| (end - 1).min(last_row));
                if first < last { self.scroll_region = (first, last); self.position = (0, 0); }
            }
            b'm' => self.sgr(&values),
            b's' => self.saved_position = self.position,
            b'u' => self.restore_cursor(),
            _ => {}
        }
        if matches!(code, b'E' | b'F') { self.position.0 = 0; }
    }

    fn erase_line(&mut self, mode: usize) {
        let (col, row) = self.position;
        let line = &mut self.rows[row];
        match mode {
            0 => line.truncate(col),
            1 => {
                let end = (col + 1).min(line.len());
                line[..end].fill(Cell::default());
            }
            2 => line.clear(),
            _ => {}
        }
    }

    fn erase_display(&mut self, mode: usize) {
        let row = self.position.1;
        match mode {
            0 => { self.erase_line(0); self.rows[row + 1..].iter_mut().for_each(Vec::clear); }
            1 => { self.erase_line(1); self.rows[..row].iter_mut().for_each(Vec::clear); }
            2 => self.rows.iter_mut().for_each(Vec::clear),
            3 => self.history.clear(),
            _ => {}
        }
    }

    fn edit_cells(&mut self, code: u8, count: usize) {
        let (col, row) = self.position;
        let line = &mut self.rows[row];
        if col >= line.len() { return; }
        let end = col.saturating_add(count).min(line.len());
        match code {
            b'X' => line[col..end].fill(Cell::default()),
            b'P' => { line.drain(col..end); }
            b'@' => {
                line.splice(col..col, std::iter::repeat_n(Cell::default(), count.min(self.cols - col)));
                line.truncate(self.cols);
            }
            _ => {}
        }
    }

    fn sgr(&mut self, values: &[usize]) {
        let mut parts = values.iter().copied();
        while let Some(value) = parts.next() {
            match value {
                0 => self.style = Style::default(),
                7 => {
                    let old_fg = self.style.fg;
                    self.style.fg = if self.style.bg == Color32::TRANSPARENT { Color32::from_gray(28) } else { self.style.bg };
                    self.style.bg = old_fg;
                }
                27 => self.style = Style::default(),
                30..=37 => self.style.fg = ansi(value - 30),
                90..=97 => self.style.fg = ansi(value - 82),
                39 => self.style.fg = INK,
                40..=47 => self.style.bg = ansi(value - 40),
                100..=107 => self.style.bg = ansi(value - 92),
                49 => self.style.bg = Color32::TRANSPARENT,
                38 | 48 => {
                    let color = match parts.next() {
                        Some(5) => parts.next().map(ansi),
                        Some(2) => parts.next().zip(parts.next()).zip(parts.next())
                            .map(|((r, g), b)| Color32::from_rgb(r.min(255) as u8, g.min(255) as u8, b.min(255) as u8)),
                        _ => None,
                    };
                    if let Some(color) = color {
                        if value == 38 { self.style.fg = color; } else { self.style.bg = color; }
                    }
                }
                _ => {}
            }
        }
    }
}

fn ansi(index: usize) -> Color32 {
    const PALETTE: [[u8; 3]; 16] = [
        [15, 15, 15], [197, 72, 74], [102, 177, 93], [204, 160, 75], [83, 142, 219], [172, 98, 182], [77, 181, 189], [205, 205, 205],
        [105, 105, 105], [249, 104, 104], [137, 221, 123], [247, 205, 111], [117, 175, 249], [212, 140, 222], [118, 226, 229], [249, 249, 249],
    ];
    match index {
        0..=15 => { let [r, g, b] = PALETTE[index]; Color32::from_rgb(r, g, b) }
        16..=231 => {
            let index = index - 16;
            let levels = [0, 95, 135, 175, 215, 255];
            Color32::from_rgb(levels[index / 36], levels[index / 6 % 6], levels[index % 6])
        }
        232..=255 => Color32::from_gray(8 + (index - 232) as u8 * 10),
        _ => INK,
    }
}

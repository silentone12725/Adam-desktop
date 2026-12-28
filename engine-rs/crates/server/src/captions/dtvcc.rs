//! CEA-708 (digital television) captions: services of up to eight windows each.

use std::collections::BTreeMap;

use bad_apple_localmedia::rich::{self, Align, Block, Style};

#[derive(Default, Clone)]
struct Window {
    visible: bool,
    /// The anchor: which corner or edge of the window it is (0 to 8), and where on the picture, 0 to 1.
    point: u8,
    x: f32,
    y: f32,
    justify: Option<Align>,
    rows: Vec<Vec<(Option<char>, Style)>>,
    row: usize,
    column: usize,
}

impl Window {
    fn clear(&mut self) {
        self.rows.iter_mut().for_each(|r| r.fill((None, Style::default())));
        (self.row, self.column) = (0, 0);
    }
}

#[derive(Default)]
struct Service {
    windows: [Option<Window>; 8],
    current: usize,
    pen: Style,
    /// The pen size against the usual one.
    size: Option<f32>,
}

/// Two bits each of red, green and blue.
fn rgb(b: u8) -> u32 {
    let level = |shift: u8| u32::from((b >> shift) & 3) * 0x55;
    level(4) << 16 | level(2) << 8 | level(0)
}

/// Puts the packets together and reads their services.
#[derive(Default)]
pub(crate) struct Dtvcc {
    packet: Vec<u8>,
    services: BTreeMap<u8, Service>,
}

impl Dtvcc {
    /// Takes one caption triple's two bytes (`start`: a packet begins). `show` gets each service whose screen may have
    /// changed, with what it shows.
    pub fn feed(&mut self, start: bool, a: u8, b: u8, mut show: impl FnMut(u8, Vec<Block>)) {
        if start {
            self.packet.clear();
        } else if self.packet.is_empty() {
            return;
        }
        self.packet.extend([a, b]);
        let size = match self.packet[0] & 0x3f {
            0 => 128,
            n => usize::from(n) * 2,
        };
        if self.packet.len() < size {
            return;
        }
        let packet = std::mem::take(&mut self.packet);
        let mut data = &packet[1..size];
        while let Some((&header, rest)) = data.split_first() {
            data = rest;
            let (mut number, length) = (header >> 5, usize::from(header & 0x1f));
            if number == 7 && length != 0 {
                let Some((&extended, rest)) = data.split_first() else {
                    return;
                };
                (number, data) = (extended & 0x3f, rest);
            }
            if number == 0 {
                return;
            }
            let Some(block) = data.get(..length) else { return };
            data = &data[length..];
            let service = self.services.entry(number).or_default();
            service.read(block);
            show(number, service.blocks());
        }
    }
}

impl Service {
    fn window(&mut self) -> Option<&mut Window> {
        self.windows[self.current].as_mut()
    }

    fn put(&mut self, c: char) {
        let style = self.pen;
        let Some(w) = self.window() else { return };
        let (row, column) = (w.row, w.column);
        let Some(line) = w.rows.get_mut(row) else { return };
        if column < line.len() {
            line[column] = (Some(c), style);
            w.column += 1;
        }
    }

    /// The windows `map` names, one bit each.
    fn each(&mut self, map: u8, change: impl Fn(&mut Option<Window>)) {
        for (i, w) in self.windows.iter_mut().enumerate() {
            if map & (1 << i) != 0 {
                change(w);
            }
        }
    }

    fn read(&mut self, mut data: &[u8]) {
        while let Some((&code, rest)) = data.split_first() {
            data = rest;
            // How many bytes the code takes with it.
            let takes = match code {
                0x11..=0x17 => 1,
                0x18..=0x1f => 2,
                0x88..=0x8d => 1,
                0x90 | 0x92 => 2,
                0x91 => 3,
                0x97 => 4,
                0x98..=0x9f => 6,
                0x10 => match data.first() {
                    Some(0x00..=0x07) => 1,
                    Some(0x08..=0x0f) => 2,
                    Some(0x10..=0x17) => 3,
                    Some(0x18..=0x1f) => 4,
                    Some(0x80..=0x87) => 5,
                    Some(0x88..=0x8f) => 6,
                    Some(_) => 1,
                    None => return,
                },
                _ => 0,
            };
            let Some(args) = data.get(..takes) else { return };
            data = &data[takes..];
            match code {
                0x08 => {
                    if let Some(w) = self.window()
                        && w.column > 0
                    {
                        w.column -= 1;
                        let (row, column) = (w.row, w.column);
                        w.rows[row][column] = (None, Style::default());
                    }
                }
                0x0c => {
                    if let Some(w) = self.window() {
                        w.clear();
                    }
                }
                0x0d => {
                    if let Some(w) = self.window() {
                        w.column = 0;
                        if w.row + 1 < w.rows.len() {
                            w.row += 1;
                        } else {
                            w.rows.rotate_left(1);
                            w.rows[w.row].fill((None, Style::default()));
                        }
                    }
                }
                0x0e => {
                    if let Some(w) = self.window() {
                        let row = w.row;
                        w.rows[row].fill((None, Style::default()));
                        w.column = 0;
                    }
                }
                0x10 => self.extended(args[0]),
                0x18 => {
                    if let Some(c) = char::from_u32(u32::from(args[0]) << 8 | u32::from(args[1])) {
                        self.put(c);
                    }
                }
                0x20..=0x7e => self.put(char::from(code)),
                0x7f => self.put('♪'),
                0xa0..=0xff => self.put(char::from(code)),
                0x80..=0x87 => self.current = usize::from(code - 0x80),
                0x88 => self.each(args[0], |w| {
                    if let Some(w) = w {
                        w.clear();
                    }
                }),
                0x89 => self.each(args[0], |w| {
                    if let Some(w) = w {
                        w.visible = true;
                    }
                }),
                0x8a => self.each(args[0], |w| {
                    if let Some(w) = w {
                        w.visible = false;
                    }
                }),
                0x8b => self.each(args[0], |w| {
                    if let Some(w) = w {
                        w.visible = !w.visible;
                    }
                }),
                0x8c => self.each(args[0], |w| *w = None),
                0x8f => *self = Service::default(),
                // Pen size; italics and underline.
                0x90 => {
                    self.size = Some([0.8, 1.0, 1.25, 1.0][usize::from(args[0] & 3)]);
                    (self.pen.italic, self.pen.underline) = (args[1] & 0x80 != 0, args[1] & 0x40 != 0);
                }
                // Pen colours: the letters', then what is behind them, each with its opacity.
                0x91 => {
                    let colour = rgb(args[0]);
                    self.pen.colour = (colour != 0xffffff).then_some(colour);
                    self.pen.flash = args[0] >> 6 == 1;
                    let alpha = [0xff, 0xff, 0x80, 0x00][usize::from(args[1] >> 6)];
                    let back = rgb(args[1]);
                    self.pen.background = (back != 0 && alpha != 0).then_some(back << 8 | alpha);
                }
                // Window attributes: how its lines are justified.
                0x97 => {
                    if let Some(w) = self.window() {
                        w.justify =
                            Some([Align::Left, Align::Right, Align::Center, Align::Center][usize::from(args[2] & 3)]);
                    }
                }
                0x92 => {
                    if let Some(w) = self.window() {
                        w.row = usize::from(args[0] & 0x0f).min(w.rows.len().saturating_sub(1));
                        // Never past the window's width: a backspace from there would index outside it.
                        w.column = usize::from(args[1] & 0x3f).min(w.rows.first().map_or(0, Vec::len));
                    }
                }
                0x98..=0x9f => self.define(usize::from(code - 0x98), args),
                _ => {}
            }
        }
    }

    /// Makes a window, or changes one while keeping what it says.
    fn define(&mut self, at: usize, args: &[u8]) {
        let (relative, anchor) = (args[1] & 0x80 != 0, args[1] & 0x7f);
        let (rows, columns) = (usize::from(args[3] & 0x0f) + 1, usize::from(args[4] & 0x3f) + 1);
        let w = self.windows[at].get_or_insert_default();
        w.visible = args[0] & 0x20 != 0;
        // Relative anchors run to 99 both ways, absolute ones to 74 down and 209 across.
        let (down, across) = if relative { (99.0, 99.0) } else { (74.0, 209.0) };
        w.y = (f32::from(anchor) / down).min(1.0);
        w.x = (f32::from(args[2]) / across).min(1.0);
        w.point = (args[3] >> 4).min(8);
        w.rows.resize(rows, Vec::new());
        w.rows
            .iter_mut()
            .for_each(|r| r.resize(columns, (None, Style::default())));
        (w.row, w.column) = (w.row.min(rows - 1), w.column.min(columns));
        self.current = at;
    }

    /// A character after the "extended" code.
    fn extended(&mut self, code: u8) {
        let c = match code {
            0x20 | 0x21 => ' ',
            0x25 => '…',
            0x2a => 'Š',
            0x2c => 'Œ',
            0x30 => '█',
            0x31 => '‘',
            0x32 => '’',
            0x33 => '“',
            0x34 => '”',
            0x35 => '•',
            0x39 => '™',
            0x3a => 'š',
            0x3c => 'œ',
            0x3d => '℠',
            0x3f => 'Ÿ',
            0x76 => '⅛',
            0x77 => '⅜',
            0x78 => '⅝',
            0x79 => '⅞',
            0x7a => '│',
            0x7b => '┐',
            0x7c => '└',
            0x7d => '─',
            0x7e => '┘',
            0x7f => '┌',
            _ => return,
        };
        self.put(c);
    }

    fn blocks(&self) -> Vec<Block> {
        let mut out = Vec::new();
        for w in self.windows.iter().flatten().filter(|w| w.visible) {
            let mut lines = Vec::new();
            for row in &w.rows {
                let letter = |c: &(Option<char>, Style)| c.0.is_some_and(|c| c != ' ');
                let Some(end) = row.iter().rposition(letter) else {
                    continue;
                };
                let start = row.iter().position(letter).unwrap_or(0);
                let mut line = Vec::new();
                for &(c, style) in &row[start..=end] {
                    rich::push(&mut line, c.unwrap_or(' '), style);
                }
                lines.push(line);
            }
            if lines.is_empty() {
                continue;
            }
            // The anchor's row (top, middle, bottom) and column (left, middle, right) of the window.
            let (row, column) = (w.point / 3, w.point % 3);
            let half = w.rows.len() as f32 / 30.0;
            let top_edge = match row {
                0 => w.y,
                1 => (w.y - half).max(0.0),
                _ => (w.y - 2.0 * half).max(0.0),
            };
            let vertical = if top_edge + half <= 0.5 {
                (true, top_edge)
            } else {
                (false, (1.0 - top_edge - 2.0 * half).max(0.0))
            };
            let (align, inset) = match column {
                0 => (Align::Left, Some(w.x)),
                2 => (Align::Right, Some(1.0 - w.x)),
                _ => (Align::Center, None),
            };
            out.push(Block {
                lines,
                vertical: Some(vertical),
                align: match (align, w.justify) {
                    (Align::Center, Some(j)) => j,
                    (a, _) => a,
                },
                inset,
                scale: self.size.unwrap_or(1.0),
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pen_placed_past_the_window_cannot_reach_outside_it() {
        let mut s = Service::default();
        // A visible window of 1 row and 4 columns, the pen at column 63, then a backspace.
        s.read(&[0x98, 0x20, 0, 0, 0x00, 3, 0, 0x92, 0, 63, 0x08, b'a']);
        assert_eq!(s.blocks().len(), 1);
    }
}

//! Formatted text on screen: what subtitle files and closed captions both come down to.

/// How a run of letters looks. `None` leaves the colour to the viewer's settings.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Style {
    pub italic: bool,
    pub bold: bool,
    pub underline: bool,
    pub flash: bool,
    /// `0xRRGGBB`.
    pub colour: Option<u32>,
    /// `0xRRGGBBAA`, behind these letters.
    pub background: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub text: String,
    pub style: Style,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Align {
    Left,
    #[default]
    Center,
    Right,
}

/// Lines that stand together at one place on the picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub lines: Vec<Vec<Run>>,
    /// Where the video puts it: from the top (`true`) or the bottom, and how far as a part of the picture's height.
    /// `None`: wherever subtitles usually go.
    pub vertical: Option<(bool, f32)>,
    pub align: Align,
    /// How far in from the side `align` names, as a part of the picture's width.
    pub inset: Option<f32>,
    /// Letter size against the usual one.
    pub scale: f32,
}

impl Default for Block {
    fn default() -> Block {
        Block {
            lines: Vec::new(),
            vertical: None,
            align: Align::Center,
            inset: None,
            scale: 1.0,
        }
    }
}

impl Block {
    /// The letters without their looks.
    pub fn text(&self) -> String {
        let line = |l: &Vec<Run>| l.iter().map(|r| r.text.as_str()).collect::<String>();
        self.lines.iter().map(line).collect::<Vec<_>>().join("\n")
    }
}

/// Adds a letter to a line, joining it to the run before when they look alike.
pub fn push(line: &mut Vec<Run>, c: char, style: Style) {
    match line.last_mut() {
        Some(run) if run.style == style => run.text.push(c),
        _ => line.push(Run {
            text: c.to_string(),
            style,
        }),
    }
}

/// The colour a name or `#rrggbb` stands for, as subtitle files write them.
pub fn colour(name: &str) -> Option<u32> {
    if let Some(hex) = name.strip_prefix('#') {
        return (hex.len() == 6).then(|| u32::from_str_radix(hex, 16).ok()).flatten();
    }
    Some(match name.to_ascii_lowercase().as_str() {
        "white" => 0xffffff,
        "black" => 0x000000,
        "red" => 0xff0000,
        "green" => 0x008000,
        "lime" => 0x00ff00,
        "blue" => 0x0000ff,
        "cyan" | "aqua" => 0x00ffff,
        "yellow" => 0xffff00,
        "magenta" | "fuchsia" => 0xff00ff,
        _ => return None,
    })
}

/// The lines of a cue with their tags turned into looks: `<i> <b> <u> <font color> <c.yellow>`, `{\an8}`; other tags go.
pub fn markup<'a>(lines: impl IntoIterator<Item = &'a str>) -> Block {
    let mut block = Block::default();
    // Each open tag with the style from before it.
    let mut open: Vec<(String, Style)> = Vec::new();
    let mut style = Style::default();
    for source in lines {
        let mut line = Vec::new();
        let mut rest = source.trim();
        while let Some(c) = rest.chars().next() {
            if c == '<'
                && let Some(end) = rest.find('>')
                && rest[1..end].starts_with(|c: char| c == '/' || c.is_ascii_alphanumeric())
            {
                tag(&rest[1..end], &mut style, &mut open);
                rest = &rest[end + 1..];
                continue;
            }
            if rest.starts_with("{\\")
                && let Some(end) = rest.find('}')
            {
                if let Some(n) = rest[..end].strip_prefix("{\\an").and_then(|n| n.parse::<u8>().ok()) {
                    number_pad(&mut block, n);
                }
                rest = &rest[end + 1..];
                continue;
            }
            let entity = [("&amp;", '&'), ("&lt;", '<'), ("&gt;", '>'), ("&nbsp;", '\u{a0}')]
                .into_iter()
                .find(|(e, _)| rest.starts_with(e));
            let (c, len) = entity.map_or((c, c.len_utf8()), |(e, c)| (c, e.len()));
            push(&mut line, c, style);
            rest = &rest[len..];
        }
        if line.iter().any(|r| !r.text.trim().is_empty()) {
            block.lines.push(line);
        }
    }
    block
}

fn tag(body: &str, style: &mut Style, open: &mut Vec<(String, Style)>) {
    if let Some(name) = body.strip_prefix('/') {
        if let Some(at) = open.iter().rposition(|(n, _)| n.eq_ignore_ascii_case(name.trim())) {
            *style = open[at].1;
            open.truncate(at);
        }
        return;
    }
    let name = body
        .split([' ', '.', '\t'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    open.push((name.clone(), *style));
    match name.as_str() {
        "i" => style.italic = true,
        "b" => style.bold = true,
        "u" => style.underline = true,
        "font" => {
            if let Some(at) = body.find("color=") {
                let value = body[at + 6..].trim_start_matches(['"', '\'']);
                let end = value.find(['"', '\'', ' ']).unwrap_or(value.len());
                style.colour = colour(&value[..end]).or(style.colour);
            }
        }
        "c" => {
            for class in body.split('.').skip(1) {
                match class.strip_prefix("bg_") {
                    Some(back) => style.background = colour(back).map(|c| c << 8 | 0xff),
                    None => style.colour = colour(class).or(style.colour),
                }
            }
        }
        _ => {}
    }
}

/// `{\an7}`: the number pad says where, 7 being the top left.
fn number_pad(block: &mut Block, n: u8) {
    if !(1..=9).contains(&n) {
        return;
    }
    block.align = [Align::Left, Align::Center, Align::Right][usize::from((n - 1) % 3)];
    block.vertical = match (n - 1) / 3 {
        2 => Some((true, 0.05)),
        1 => Some((true, 0.45)),
        _ => None,
    };
}

/// A WebVTT cue's settings (`line:10% position:20% align:start`).
pub fn vtt_settings(block: &mut Block, settings: &str) {
    let percent = |v: &str| {
        v.split(',')
            .next()?
            .strip_suffix('%')?
            .parse::<f32>()
            .ok()
            .map(|p| p.clamp(0., 100.) / 100.)
    };
    for (key, value) in settings.split_whitespace().filter_map(|s| s.split_once(':')) {
        match key {
            "line" => {
                let at = percent(value).or_else(|| {
                    // A line number counts from the top, or from the bottom when negative; 16 lines fill the picture.
                    let n: i32 = value.split(',').next()?.parse().ok()?;
                    Some(if n < 0 { 1.0 + n as f32 / 16.0 } else { n as f32 / 16.0 }.clamp(0., 1.))
                });
                block.vertical = at.map(|y| if y <= 0.5 { (true, y) } else { (false, 1.0 - y) });
            }
            "align" => {
                block.align = match value {
                    "start" | "left" => Align::Left,
                    "end" | "right" => Align::Right,
                    _ => Align::Center,
                };
            }
            "position" => {
                if let Some(x) = percent(value) {
                    block.inset = Some(x);
                }
            }
            _ => {}
        }
    }
    // `position` is measured from the left; a block that ends there is inset from the right.
    match (block.align, block.inset) {
        (Align::Right, Some(x)) => block.inset = Some(1.0 - x),
        (Align::Center, Some(x)) if x < 0.4 => (block.align, block.inset) = (Align::Left, Some((x - 0.2).max(0.))),
        (Align::Center, Some(x)) if x > 0.6 => (block.align, block.inset) = (Align::Right, Some((0.8 - x).max(0.))),
        (Align::Center, _) => block.inset = None,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_become_looks() {
        let b = markup([
            "{\\an8}<i>one</i> <font color=\"#ff0000\">two</font>",
            "<c.yellow.bg_blue>x &amp; <b><u>y</u></b></c>",
        ]);
        assert_eq!(b.text(), "one two\nx & y");
        assert!(b.lines[0][0].style.italic && !b.lines[0][1].style.italic);
        assert_eq!(b.lines[0][2].style.colour, Some(0xff0000));
        assert_eq!(
            (b.lines[1][0].style.colour, b.lines[1][0].style.background),
            (Some(0xffff00), Some(0x0000ffff))
        );
        assert!(b.lines[1][1].style.bold && b.lines[1][1].style.underline);
        assert_eq!(b.vertical, Some((true, 0.05)));
        assert_eq!(markup(["a < b"]).text(), "a < b");
    }

    #[test]
    fn webvtt_settings_place_the_cue() {
        let mut b = Block::default();
        vtt_settings(&mut b, "line:10% position:15% align:start");
        assert_eq!(
            (b.vertical, b.align, b.inset),
            (Some((true, 0.1)), Align::Left, Some(0.15))
        );
        let mut b = Block::default();
        vtt_settings(&mut b, "line:-2");
        assert_eq!(
            (b.vertical, b.align, b.inset),
            (Some((false, 0.125)), Align::Center, None)
        );
    }
}

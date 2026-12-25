//! `logcolor.go`: ANSI colour on log tags, only when output goes to a terminal.

use std::io::IsTerminal;
use std::sync::atomic::{AtomicBool, Ordering};

static TTY_COLORS: AtomicBool = AtomicBool::new(false);
static INIT: std::sync::Once = std::sync::Once::new();

pub const RESET: &str = "\x1b[0m";
pub const BOLD: &str = "\x1b[1m";
pub const RED: &str = "\x1b[31m";
pub const CYAN: &str = "\x1b[36m";

/// `ttyColors`: whether standard output is a real terminal. When false every colour function returns its input unchanged.
fn colors() -> bool {
    INIT.call_once(|| TTY_COLORS.store(std::io::stdout().is_terminal(), Ordering::SeqCst));
    TTY_COLORS.load(Ordering::SeqCst)
}

/// Test seam: forces colours on or off.
pub fn set_colors(on: bool) {
    colors();
    TTY_COLORS.store(on, Ordering::SeqCst);
}

pub fn color_tag(color: &str, tag: &str) -> String {
    if !colors() {
        return tag.to_owned();
    }
    format!("{color}{BOLD}{tag}{RESET}")
}

pub fn tag_info(tag: &str) -> String {
    color_tag(CYAN, tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_tags_only_on_a_terminal() {
        set_colors(false);
        assert_eq!(color_tag(RED, "[x]"), "[x]");
        assert_eq!(tag_info("[x]"), "[x]");
        set_colors(true);
        let got = tag_info("[x]");
        assert!(
            got.starts_with(&format!("{CYAN}{BOLD}")) && got.ends_with(&format!("[x]{RESET}")),
            "{got:?}"
        );
        set_colors(false);
    }
}

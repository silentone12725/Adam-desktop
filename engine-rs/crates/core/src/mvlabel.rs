//! The most recently selected MV video quality label, e.g. "1920x1080" (port of `utils/mvlabel`).
//! A process-wide shared cell with no other dependencies.

use std::sync::RwLock;

static LABEL: RwLock<String> = RwLock::new(String::new());

/// Records the resolution string of the most recently selected MV variant.
pub fn set(resolution: &str) {
    *LABEL.write().unwrap_or_else(|e| e.into_inner()) = resolution.to_owned();
}

/// The cached MV quality label, empty if unset.
pub fn get() -> String {
    LABEL.read().unwrap_or_else(|e| e.into_inner()).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    // One test: the cell is process-wide, so separate tests would race each other.
    #[test]
    fn set_get_concurrent() {
        assert_eq!(get(), "");
        let hs: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(|| {
                    for _ in 0..500 {
                        set("1920x1080");
                        let g = get();
                        assert!(g.is_empty() || g == "1920x1080");
                    }
                })
            })
            .collect();
        hs.into_iter().for_each(|h| h.join().unwrap());
        assert_eq!(get(), "1920x1080");
    }
}

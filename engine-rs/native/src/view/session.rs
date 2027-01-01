//! The session queue, with the Electron app's rules: every album, playlist or single played is kept as its own list.
//! Next and Previous move within the current list and then into the ones around it, and repeat-all loops the current
//! list only. The current list lives in `App::queue`, so everything that works on the queue works on it.

use bad_apple_ampapi::pages::Item;
use serde::{Deserialize, Serialize};

use super::App;

/// The most lists remembered; the oldest go first.
const MAX_LISTS: usize = 30;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct List {
    pub songs: Vec<Item>,
    /// The station the list came from, which is refilled as it runs out.
    pub station: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Session {
    /// In the order first played. The one at `at` is empty here: it is the app's queue.
    pub lists: Vec<List>,
    pub at: usize,
}

fn same(a: &[Item], b: &[Item]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.id == y.id)
}

/// Whether `new` is `old` with more songs known (a list that loaded further).
fn grown(old: &[Item], new: &[Item]) -> bool {
    old.len() >= 2 && new.len() > old.len() && old.iter().all(|o| new.iter().any(|n| n.id == o.id))
}

impl App {
    /// Makes `songs` the current list, at `pos`. A list played before is returned to rather than added twice.
    pub(super) fn open_list(&mut self, songs: Vec<Item>, pos: usize, station: Option<String>) {
        let current_is_it = same(&self.queue, &songs) || grown(&self.queue, &songs);
        if !current_is_it && !self.queue.is_empty() {
            self.stash();
            let s = &mut self.session;
            match s.lists.iter().position(|l| same(&l.songs, &songs)) {
                Some(i) => s.at = i,
                None => {
                    s.lists.push(List::default());
                    if s.lists.len() > MAX_LISTS {
                        s.lists.remove(0);
                    }
                    s.at = s.lists.len() - 1;
                }
            }
            s.lists[s.at] = List::default();
        }
        self.queue = songs;
        self.queue_pos = pos;
        self.station = station;
        self.reset_autoplay();
        self.shuffle_trail.clear();
        self.up_next.clear();
    }

    /// Puts the current list back in its place among the others.
    fn stash(&mut self) {
        let list = List {
            songs: std::mem::take(&mut self.queue),
            station: self.station.take(),
        };
        let s = &mut self.session;
        match s.lists.get_mut(s.at) {
            Some(slot) => *slot = list,
            None => {
                s.lists.push(list);
                s.at = s.lists.len() - 1;
            }
        }
    }

    pub(super) fn has_next_list(&self) -> bool {
        self.session.at + 1 < self.session.lists.len()
    }

    /// Goes into the list after (`delta` > 0, at its first song) or before (at its last). False when there is none.
    pub(super) fn step_list(&mut self, delta: i32) -> bool {
        let to = if delta > 0 {
            self.has_next_list().then(|| self.session.at + 1)
        } else {
            self.session.at.checked_sub(1).filter(|i| *i < self.session.lists.len())
        };
        let Some(to) = to else { return false };
        self.stash();
        self.session.at = to;
        let list = std::mem::take(&mut self.session.lists[to]);
        self.queue_pos = if delta > 0 { 0 } else { list.songs.len().saturating_sub(1) };
        self.queue = list.songs;
        self.station = list.station;
        self.reset_autoplay();
        self.shuffle_trail.clear();
        self.up_next.clear();
        true
    }
}

#[cfg(test)]
mod tests {
    use bad_apple_ampapi::pages::Item;
    use gpui::TestAppContext;

    fn songs(ids: &[&str]) -> Vec<Item> {
        ids.iter().map(|id| Item { id: (*id).into(), kind: "songs".into(), ..Item::default() }).collect()
    }

    #[gpui::test]
    fn next_and_previous_cross_the_lists_played(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        let (app, cx) = super::super::render_tests::open(cx);
        app.update(cx, |a, _| {
            let now = |a: &super::App| (a.queue[a.queue_pos].id.clone(), a.session.lists.len().max(1));
            a.open_list(songs(&["a1", "a2"]), 0, None);
            a.open_list(songs(&["b1", "b2"]), 1, None);
            assert_eq!(now(a), ("b2".into(), 2));
            // Back into the first list, at its end; forward again, at the start of the second.
            assert!(a.step_list(-1));
            assert_eq!(now(a), ("a2".into(), 2));
            assert!(!a.step_list(-1), "nothing before the first");
            assert!(a.step_list(1));
            assert_eq!(now(a), ("b1".into(), 2));
            assert!(!a.has_next_list());
            // Playing the first album again returns to it instead of adding it twice.
            a.open_list(songs(&["a1", "a2"]), 0, None);
            assert_eq!(now(a), ("a1".into(), 2));
            assert!(a.has_next_list());
            // The same list loaded further stays one list.
            a.open_list(songs(&["a1", "a2", "a3"]), 2, None);
            assert_eq!(now(a), ("a3".into(), 2));
        });
    }
}

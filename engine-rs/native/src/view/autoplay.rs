//! Autoplay (the ∞ button of the Up next panel): as the queue runs out, a station Apple makes from its last songs
//! supplies more, as in the web player.

use bad_apple_ampapi::pages::Item;
use gpui::Context;

use super::App;

const PREF: &str = "autoplay";
/// More songs are asked for when no more than this many are left to play.
const LOW: usize = 2;
/// How many of the queue's last songs the station is made from.
const SEEDS: usize = 10;
/// Marks a feed not made yet: what follows are the songs it is to be made from.
pub(super) const SEED: &str = "seed:";

/// The catalog id of a song; None for what Apple cannot make a station from (videos, files on this computer).
fn catalog_song(item: &Item) -> Option<&str> {
    let id = item.catalog_id.as_deref().filter(|c| !c.is_empty()).unwrap_or(&item.id);
    (item.kind.contains("song") && !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some(id)
}

pub(super) fn autoplay_on() -> bool {
    crate::prefs::get_bool(PREF, false)
}

impl App {
    /// The station more songs come from: the one playing, or with autoplay on, the one made (or to be made, [`SEED`])
    /// from the queue's last songs.
    /// None under repeat, and while there is another list to go on to.
    pub(super) fn station_feed(&self) -> Option<String> {
        if let Some(s) = &self.station {
            return Some(s.clone());
        }
        if !autoplay_on() || self.repeat != 0 || self.now.is_none() || self.has_next_list() {
            return None;
        }
        if let Some(id) = &self.autoplay_id {
            return Some(id.clone());
        }
        let mut seeds: Vec<&str> = self.queue.iter().rev().filter_map(catalog_song).take(SEEDS).collect();
        seeds.reverse();
        (!seeds.is_empty()).then(|| format!("{SEED}{}", seeds.join(",")))
    }

    /// The songs of the queue still to be played after this one.
    pub(super) fn songs_left(&self) -> usize {
        let n = self.queue.len();
        if self.shuffle {
            (0..n).filter(|i| *i != self.queue_pos && !self.shuffle_trail.contains(i)).count()
        } else {
            n.saturating_sub(self.queue_pos + 1)
        }
    }

    /// Called while a song plays: with autoplay on, the songs to follow are fetched before the queue runs out.
    pub(super) fn autoplay_tick(&mut self, cx: &mut Context<Self>) {
        // A station has no end, however its last songs were reached: a press on one in Up next passes no Next.
        let low = match &self.station {
            Some(_) => self.now.is_some() && self.queue_pos + 3 >= self.queue.len(),
            None => self.songs_left() <= LOW,
        };
        if low && self.station_feed().is_some() {
            self.station_refill(false, cx);
        }
    }

    /// Adds what the feed gave to the end of the queue, without repeats. True when anything was new.
    pub(super) fn add_from_feed(&mut self, id: &str, songs: Vec<Item>) -> bool {
        let before = self.queue.len();
        if self.station.is_none() {
            self.autoplay_id = Some(id.to_owned());
        }
        for i in songs {
            if self.queue.iter().any(|q| q.id == i.id) {
                continue;
            }
            if self.station.is_none() {
                self.autoplay_added.insert(i.id.clone());
            }
            self.queue.push(i);
        }
        self.queue.len() > before
    }

    /// Forgets what autoplay was following: the queue has been replaced.
    pub(super) fn reset_autoplay(&mut self) {
        self.autoplay_id = None;
        self.autoplay_added.clear();
    }

    /// The ∞ button. Turning it off takes out the songs it added that have not been played.
    pub(super) fn toggle_autoplay(&mut self, cx: &mut Context<Self>) {
        let on = !autoplay_on();
        crate::prefs::set(PREF, serde_json::Value::Bool(on));
        if on {
            self.autoplay_tick(cx);
        } else {
            for i in (self.queue_pos + 1..self.queue.len()).rev() {
                if !self.autoplay_added.contains(&self.queue[i].id) || self.shuffle_trail.contains(&i) {
                    continue;
                }
                self.queue.remove(i);
                self.up_next.retain(|&k| k != i);
                for k in self.shuffle_trail.iter_mut().chain(self.up_next.iter_mut()).filter(|k| **k > i) {
                    *k -= 1;
                }
            }
            self.reset_autoplay();
        }
        cx.notify();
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
    fn autoplay_follows_the_last_song_and_takes_its_songs_back(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        crate::prefs::set(super::PREF, serde_json::Value::Bool(false));
        let (app, cx) = super::super::render_tests::open(cx);
        app.update_in(cx, |a, _, cx| {
            a.open_list(songs(&["1", "2"]), 0, None);
            a.now = Some(super::super::render_tests::playing_now(0));
            a.repeat = 0;
            a.shuffle = false;
            assert_eq!(a.station_feed(), None, "off");
            crate::prefs::set(super::PREF, serde_json::Value::Bool(true));
            assert_eq!(a.station_feed().as_deref(), Some("seed:1,2"), "a station to be made from the queue");
            assert!(a.add_from_feed("ra.cp-2", songs(&["2", "3", "4"])), "only what is new");
            assert_eq!(a.queue.len(), 4);
            assert_eq!(a.station_feed().as_deref(), Some("ra.cp-2"), "the same station goes on");
            a.repeat = 1;
            assert_eq!(a.station_feed(), None, "repeat takes the place of autoplay");
            a.repeat = 0;
            a.queue_pos = 2;
            a.toggle_autoplay(cx);
            let ids: Vec<&str> = a.queue.iter().map(|i| i.id.as_str()).collect();
            assert_eq!(ids, ["1", "2", "3"], "what has not played goes");
        });
        crate::prefs::remove(super::PREF);
    }
}

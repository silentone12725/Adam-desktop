//! The context menu's account actions: Favourite, Suggest Less and Delete from Library.

use bad_apple_ampapi::pages::Item;
use gpui::Context;

use super::{App, State};
use crate::load::{self, Source};

/// The type and id Apple rates and favourites `item` under: its own, as the web player does ("library-albums" and a
/// library id in the library).
pub(super) fn rating_target(item: &Item) -> Option<(String, String)> {
    let base = item.kind.trim_start_matches("library-");
    ["songs", "albums", "playlists", "music-videos", "artists"]
        .contains(&base)
        .then(|| (item.kind.clone(), item.id.clone()))
}

/// What the menu can do to the account.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mark {
    Favourite,
    Unfavourite,
    Less,
    UndoLess,
}

/// The library type and id `item` can be deleted by. An artist has none: Apple removes their albums and songs instead.
pub(super) fn delete_target(item: &Item) -> Option<(&'static str, String)> {
    let base = item.kind.trim_start_matches("library-");
    let base = ["songs", "albums", "playlists", "music-videos"].into_iter().find(|k| *k == base)?;
    ["i.", "l.", "p."].iter().any(|p| item.id.starts_with(p)).then(|| (base, item.id.clone()))
}

impl App {
    /// Asks Apple whether what the menu is open for is a favourite: every time it opens, so a change made on another
    /// device (or before this launch) shows.
    pub(super) fn menu_rating(&mut self, cx: &mut Context<Self>) {
        let Some((at, item)) = self.menu.as_ref() else {
            self.rating_asked = None;
            self.delete_armed = None;
            return;
        };
        if self.rating_asked == Some(*at) {
            return;
        }
        let at = *at;
        let Some((kind, id)) = rating_target(item) else { return };
        self.rating_asked = Some(at);
        cx.spawn(async move |this, cx| {
            let key = id.clone();
            let rating = cx.background_executor().spawn(async move { load::rating(&kind, &id) }).await;
            let _ = this.update(cx, |app, cx| {
                if let Some(r) = rating {
                    app.loved.insert(key.clone(), r == 1);
                    if r == -1 {
                        app.disliked.insert(key);
                    } else {
                        app.disliked.remove(&key);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn is_loved(&self, item: &Item) -> bool {
        self.is_loved_id(&item.id)
    }

    /// What was chosen here, else what the page on screen says.
    pub(super) fn is_loved_id(&self, id: &str) -> bool {
        self.loved
            .get(id)
            .copied()
            .unwrap_or_else(|| matches!(&self.state, State::Ready(l) if l.loved.contains(id)))
    }

    pub(super) fn mark(&mut self, item: &Item, mark: Mark, cx: &mut Context<Self>) {
        let Some((kind, id)) = rating_target(item) else { return };
        let was = (self.is_loved(item), self.disliked.contains(&id));
        let key = id.clone();
        self.loved.insert(key.clone(), mark == Mark::Favourite);
        if mark == Mark::Less {
            self.disliked.insert(key.clone());
        } else {
            self.disliked.remove(&key);
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let ok = cx
                .background_executor()
                .spawn(async move {
                    match mark {
                        Mark::Favourite => load::set_favourite(&kind, &id, true),
                        Mark::Unfavourite => load::set_favourite(&kind, &id, false),
                        Mark::Less => load::set_suggest_less(&kind, &id, true),
                        Mark::UndoLess => load::set_suggest_less(&kind, &id, false),
                    }
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                let text = if !ok {
                    app.loved.insert(key.clone(), was.0);
                    if was.1 {
                        app.disliked.insert(key);
                    } else {
                        app.disliked.remove(&key);
                    }
                    "Apple did not accept that"
                } else {
                    match mark {
                        Mark::Favourite => "Added to favourites",
                        Mark::Unfavourite => "Removed from favourites",
                        Mark::Less => "Suggesting less like this",
                        Mark::UndoLess => "Suggest Less undone",
                    }
                };
                app.show_toast(crate::i18n::tr(text), cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn delete_from_library(&mut self, item: &Item, cx: &mut Context<Self>) {
        let Some((kind, id)) = delete_target(item) else { return };
        cx.spawn(async move |this, cx| {
            let gone = id.clone();
            let ok = cx.background_executor().spawn(async move { load::delete_from_library(kind, &id) }).await;
            let _ = this.update(cx, |app, cx| {
                if !ok {
                    app.show_toast(crate::i18n::tr("Apple did not accept that"), cx);
                    return;
                }
                app.show_toast(crate::i18n::tr("Deleted from your library"), cx);
                // What was read before still lists it.
                load::forget_pages();
                app.pages.clear();
                let source = match &app.source {
                    Source::Playlist(open, _) if *open == gone => Source::Library("playlists"),
                    other => other.clone(),
                };
                app.fetch(source, cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Mark, delete_target, rating_target};
    use crate::load::nettest::{self, json};
    use bad_apple_ampapi::pages::Item;
    use gpui::TestAppContext;

    fn item(kind: &str, id: &str, catalog: Option<&str>) -> Item {
        Item { kind: kind.into(), id: id.into(), catalog_id: catalog.map(str::to_owned), ..Item::default() }
    }

    #[test]
    fn each_kind_is_rated_and_deleted_by_the_right_id() {
        let t = |i: Item| rating_target(&i).map(|(k, id)| format!("{k}/{id}"));
        assert_eq!(t(item("songs", "5", None)).as_deref(), Some("songs/5"));
        assert_eq!(t(item("library-albums", "l.1", Some("7"))).as_deref(), Some("library-albums/l.1"));
        assert_eq!(t(item("library-artists", "r.4", None)).as_deref(), Some("library-artists/r.4"));
        assert_eq!(t(item("stations", "ra.1", None)), None);
        assert_eq!(delete_target(&item("library-albums", "l.1", Some("7"))), Some(("albums", "l.1".into())));
        assert_eq!(delete_target(&item("songs", "5", None)), None, "not a library copy");
        assert_eq!(delete_target(&item("library-artists", "r.4", None)), None);
    }

    #[gpui::test]
    fn every_opening_of_the_menu_asks_again(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        let favourite = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(1));
        let answer = favourite.clone();
        let _net = nettest::start(true, move |_, _| {
            let v = answer.load(std::sync::atomic::Ordering::SeqCst);
            json(&format!(r#"{{"data":[{{"id":"9","attributes":{{"personalRating":{v}}}}}]}}"#))
        });
        let (app, cx) = super::super::render_tests::open(cx);
        let artist = item("artists", "9", None);
        for (x, want) in [(10., true), (20., false)] {
            favourite.store(i64::from(want), std::sync::atomic::Ordering::SeqCst);
            app.update_in(cx, |a, _, cx| {
                a.menu = Some((gpui::point(gpui::px(x), gpui::px(10.)), artist.clone()));
                a.menu_rating(cx);
            });
            cx.run_until_parked();
            app.read_with(cx, |a, _| assert_eq!(a.is_loved(&artist), want));
        }
    }

    #[gpui::test]
    fn favourite_suggest_less_and_delete_ask_apple(cx: &mut TestAppContext) {
        let _g = crate::prefs::test_lock();
        let net = nettest::start(true, |_, _| json(r#"{"data":[]}"#));
        let (app, cx) = super::super::render_tests::open(cx);
        app.update_in(cx, |a, _, cx| {
            a.mark(&item("albums", "7", None), Mark::Favourite, cx);
            a.mark(&item("library-artists", "r.9", None), Mark::Favourite, cx);
            a.mark(&item("music-videos", "8", None), Mark::Less, cx);
            a.delete_from_library(&item("library-playlists", "p.2", None), cx);
        });
        cx.run_until_parked();
        let seen = format!("{:?}", net.seen.lock().unwrap());
        for want in ["favorites?ids[albums]=7", "favorites?ids[library-artists]=r.9", "ratings/music-videos/8", "library/playlists/p.2"] {
            assert!(seen.contains(want), "{want} in {seen}");
        }
        app.read_with(cx, |a, _| assert!(a.is_loved(&item("albums", "7", None))));
    }
}

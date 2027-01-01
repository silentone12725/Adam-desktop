//! Pictures are fetched for what is drawn, and a little ahead of it. Rows and shelves far from the window are not
//! built, so what a frame asks for is what is in sight, whatever the page's layout, sorting or filter. When all of it
//! is there and the page is at rest, the pictures that follow are fetched too, as many again as are on screen.

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::Arc;

use gpui::Context;

use super::{App, State};
use bad_apple_ampapi::pages::Page;

use crate::load::{self, Loaded};

/// Pictures asked for at once: small, so that what is scrolled to next does not wait long for its turn.
const ON_SCREEN: usize = 48;
const AHEAD_AT_ONCE: usize = 16;
/// Downloads side by side: many for what is being looked at, few for what is not yet.
const FAST: usize = 16;
const QUIET: usize = 3;
/// The least and most looked ahead, whatever the size of the window.
const AHEAD: (usize, usize) = (40, 200);

thread_local! {
    static DRAWN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Called for each picture as it is drawn (or would be, were it there).
pub(super) fn drawn(url: &str) {
    DRAWN.with_borrow_mut(|d| d.push(url.to_owned()));
}

/// Forgets the last frame's pictures.
pub(super) fn new_frame() {
    DRAWN.with_borrow_mut(Vec::clear);
}

/// What is being fetched for the page on show.
#[derive(Default)]
pub(super) struct Lazy {
    busy: bool,
    /// The page `tried` is of.
    page: Option<Arc<Page>>,
    /// Asked for already: one that failed is not asked again until the page is read anew.
    tried: HashSet<String>,
}

/// The picture addresses of a page, in the order it shows them.
fn addresses(page: &Page) -> impl Iterator<Item = &str> {
    page.sections.iter().flat_map(|s| &s.items).flat_map(|i| {
        [&i.artwork, &i.hero_artwork, &i.tall_artwork]
            .into_iter()
            .flatten()
            .map(|a| a.url.as_str())
    })
}

/// What to fetch next, and whether it is on screen: what is drawn and missing, else (`ahead`) what follows the last
/// picture drawn.
fn next(
    page: &Page,
    drawn: &[String],
    ahead: bool,
    missing: impl Fn(&str) -> bool,
) -> (Vec<String>, bool) {
    let mut seen = HashSet::new();
    let shown: Vec<String> = drawn
        .iter()
        .filter(|u| missing(u) && seen.insert(u.as_str()))
        .take(ON_SCREEN)
        .cloned()
        .collect();
    if !shown.is_empty() || !ahead {
        return (shown, true);
    }
    let on_screen: HashSet<&str> = drawn.iter().map(String::as_str).collect();
    let after = addresses(page)
        .enumerate()
        .filter(|(_, u)| on_screen.contains(u))
        .last()
        .map_or(0, |(n, _)| n + 1);
    let depth = (on_screen.len() * 2).clamp(AHEAD.0, AHEAD.1);
    let coming = addresses(page)
        .skip(after)
        .take(depth)
        .filter(|u| missing(u) && seen.insert(u))
        .take(AHEAD_AT_ONCE)
        .map(str::to_owned)
        .collect();
    (coming, false)
}

impl App {
    /// Called after each frame is built: fetches the next few pictures, if any are wanted and none are on the way.
    pub(super) fn pump_art(&mut self, cx: &mut Context<Self>) {
        let State::Ready(l) = &self.state else { return };
        if self.lazy.busy {
            return;
        }
        if !self.lazy.page.as_ref().is_some_and(|p| Arc::ptr_eq(p, &l.page)) {
            self.lazy.page = Some(l.page.clone());
            self.lazy.tried.clear();
        }
        // Nothing is fetched ahead while the page is moving (it is about to be somewhere else) or in the background.
        let ahead = self.glide.is_none() && !self.away;
        let (batch, on_screen) = DRAWN.with_borrow(|drawn| {
            next(&l.page, drawn, ahead, |u| {
                !l.art.contains_key(u) && !self.lazy.tried.contains(u)
            })
        });
        if batch.is_empty() {
            return;
        }
        let workers = if on_screen { FAST } else { QUIET };
        let page = l.page.clone();
        let wanted: HashSet<String> = batch.into_iter().collect();
        self.lazy.tried.extend(wanted.iter().cloned());
        self.lazy.busy = true;
        cx.spawn(async move |this, cx| {
            let from = page.clone();
            let got = cx
                .background_executor()
                .spawn(async move { load::art_for(&from, &wanted, workers) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.lazy.busy = false;
                if let State::Ready(l) = &app.state
                    && Arc::ptr_eq(&l.page, &page)
                {
                    let mut art = l.art.clone();
                    art.extend(got);
                    let next = Arc::new(Loaded {
                        page: page.clone(),
                        art,
                        loved: l.loved.clone(),
                    });
                    let source = app.source.clone();
                    app.take_art(&source, next, cx);
                }
                // Draws again, which asks for what is wanted now.
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{AHEAD_AT_ONCE, Page, next};

    #[test]
    fn what_is_on_screen_comes_first_then_what_follows_it() {
        let songs: Vec<_> = (0..500)
            .map(|n| serde_json::json!({ "id": n.to_string(), "type": "songs",
                "attributes": { "name": "s", "artwork": { "url": format!("a{n}") } } }))
            .collect();
        let page: Page = bad_apple_ampapi::pages::playlist_page(
            &serde_json::json!({ "data": [] }),
            &serde_json::json!({ "data": songs }),
        );
        let drawn = vec!["a300".to_owned(), "a301".to_owned()];
        let (batch, on_screen) = next(&page, &drawn, true, |_| true);
        assert_eq!((batch, on_screen), (drawn.clone(), true));
        let (batch, on_screen) = next(&page, &drawn, true, |u| u != "a300" && u != "a301");
        assert_eq!((batch[0].as_str(), batch.len(), on_screen), ("a302", AHEAD_AT_ONCE, false));
        assert!(next(&page, &drawn, false, |u| u != "a300" && u != "a301").0.is_empty(), "not while moving");
    }
}

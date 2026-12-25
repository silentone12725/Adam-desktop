//! The window's picture cache. GPUI keeps every picture it has decoded for as long as the app runs, in memory and on
//! the graphics card, so browsing only ever grows it. This one holds the pictures on screen and the most recently shown
//! ones up to [`BUDGET`]; an older one is decoded again from its file when it comes back.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{App, AppContext, Entity, ImageCache, ImageCacheError, ImageCacheItem, RenderImage, Resource, Window};

/// Decoded pictures kept, in bytes: about 480 covers of 320 x 320.
const BUDGET: usize = 192 << 20;

struct Picture {
    item: ImageCacheItem,
    /// The last frame that drew it.
    used: u64,
    /// Its decoded size, once it has loaded.
    bytes: usize,
}

pub struct Pictures {
    all: HashMap<Resource, Picture>,
    frame: u64,
    budget: usize,
}

/// Which pictures to let go so that `kept` (each `(key, last used, bytes)`) fits `budget`: the longest unused first,
/// and never one used at or after `on_screen`.
fn evict<K>(mut kept: Vec<(K, u64, usize)>, budget: usize, on_screen: u64) -> Vec<K> {
    let mut total: usize = kept.iter().map(|k| k.2).sum();
    kept.sort_by_key(|k| k.1);
    let mut gone = Vec::new();
    for (key, used, bytes) in kept {
        if total <= budget || used >= on_screen {
            break;
        }
        total -= bytes;
        gone.push(key);
    }
    gone
}

impl Pictures {
    pub fn new(cx: &mut App) -> Entity<Self> {
        let cache = cx.new(|_| Self {
            all: HashMap::new(),
            frame: 0,
            budget: BUDGET,
        });
        cx.observe_release(&cache, |cache, cx| {
            for (_, p) in cache.all.drain() {
                if let Some(Ok(image)) = p.item.get() {
                    cx.drop_image(image, None);
                }
            }
        })
        .detach();
        cache
    }

    /// Called as each frame is built, before anything in it is drawn: trims to the budget, sparing what the frame
    /// before this one showed.
    pub fn next_frame(&mut self, window: &mut Window, cx: &mut App) {
        let shown = self.frame;
        self.frame += 1;
        let mut total = 0;
        for p in self.all.values_mut() {
            if p.bytes == 0
                && let Some(Ok(image)) = p.item.get()
            {
                p.bytes = (0..image.frame_count())
                    .map(|i| image.size(i))
                    .map(|s| s.width.0.max(0) as usize * s.height.0.max(0) as usize * 4)
                    .sum();
            }
            total += p.bytes;
        }
        // Within the budget there is nothing to choose between.
        if total <= self.budget {
            return;
        }
        let loaded: Vec<_> = self.all.iter().filter(|(_, p)| p.bytes > 0).map(|(key, p)| (key, p.used, p.bytes)).collect();
        let gone: Vec<Resource> = evict(loaded, self.budget, shown).into_iter().cloned().collect();
        for key in gone {
            if let Some(p) = self.all.remove(&key)
                && let Some(Ok(image)) = p.item.get()
            {
                cx.drop_image(image, Some(window));
            }
        }
    }
}

impl ImageCache for Pictures {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let p = self.all.entry(resource.clone()).or_insert_with(|| Picture {
            item: ImageCacheItem::new(resource, cx),
            used: 0,
            bytes: 0,
        });
        p.used = self.frame;
        p.item.use_image(window)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use gpui::{Context, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, div, img, px};

    use super::{Pictures, evict};

    struct Gallery {
        cache: Entity<Pictures>,
        shown: Vec<PathBuf>,
    }

    impl Render for Gallery {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.cache.update(cx, |c, cx| c.next_frame(window, cx));
            gpui::image_cache(self.cache.clone())
                .size_full()
                .child(div().children(self.shown.iter().map(|p| img(p.clone()).size(px(10.)))))
        }
    }

    #[gpui::test]
    fn pictures_no_longer_shown_are_let_go_past_the_budget(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("adam-pictures-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let files: Vec<PathBuf> = (0..4)
            .map(|i| {
                let path = dir.join(format!("{i}.png"));
                image::RgbaImage::new(16, 16).save(&path).unwrap();
                path
            })
            .collect();
        let first = files[..2].to_vec();
        let (view, cx) = cx.add_window_view(|_, cx| {
            let cache = Pictures::new(cx);
            // Room for two 16 x 16 pictures.
            cache.update(cx, |c, _| c.budget = 2 * 16 * 16 * 4);
            Gallery { cache, shown: first }
        });
        let mut draw = |shown: &[PathBuf]| {
            for _ in 0..3 {
                view.update(cx, |v, cx| {
                    v.shown = shown.to_vec();
                    cx.notify();
                });
                cx.run_until_parked();
            }
            view.read_with(cx, |v, cx| v.cache.read(cx).all.len())
        };
        assert_eq!(draw(&files[..2]), 2);
        assert_eq!(draw(&files[2..]), 2, "the two shown before went");
        assert_eq!(draw(&files), 4, "everything on screen stays, over the budget or not");
        assert_eq!(draw(&files[..1]), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_longest_unused_go_first_and_only_as_many_as_needed() {
        let kept = vec![("c", 3, 10), ("a", 1, 10), ("d", 4, 10), ("b", 2, 10)];
        assert_eq!(evict(kept.clone(), 40, 5), Vec::<&str>::new());
        assert_eq!(evict(kept.clone(), 25, 5), ["a", "b"]);
        // What is on screen stays, even over the budget.
        assert_eq!(evict(kept.clone(), 0, 3), ["a", "b"]);
    }
}

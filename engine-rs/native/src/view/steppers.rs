//! The Settings rows that step through a short list of values with − and +: the sidebar's glass blur and opacity, and
//! the music-video cache's capacity. The values are plain data here so they can be tested without a window.

use gpui::Context;

use super::App;

/// Glass blur: name and blur radius in points. Medium is how the sidebar looked before the setting existed.
pub const BLUR_STEPS: [(&str, f32); 5] = [("Off", 0.), ("Low", 14.), ("Medium", 28.), ("High", 48.), ("Maximum", 80.)];
const DEFAULT_BLUR: f32 = 28.;

/// The sidebar's background opacity steps; the default (no saved choice) is 50%, shown as "Auto".
pub const OPACITY_STEPS: [f32; 6] = [0.2, 0.35, 0.5, 0.65, 0.8, 1.0];
const DEFAULT_OPACITY: f32 = 0.5;

/// The music-video cache capacity steps (bytes).
pub const MV_STEPS: [i64; 6] = [256 << 20, 512 << 20, 1 << 30, 2 << 30, 5 << 30, 10 << 30];

/// A marketing (upsell or announcement) shelf: a banner section with no items. Page headers are banners too, but carry
/// the item they introduce.
pub fn is_upsell(s: &bad_apple_ampapi::pages::Section) -> bool {
    s.kind == bad_apple_ampapi::pages::SectionKind::Banner && s.items.is_empty()
}

/// Whether Settings → Hide upsell banners is on.
pub fn hide_upsell() -> bool {
    crate::prefs::get_bool("upsell", false)
}

pub fn is_stepper(label: &str) -> bool {
    matches!(label, "Glass blur" | "Sidebar opacity" | "Capacity limit")
}

/// The blur radius of the sidebar's glass.
pub fn glass_blur() -> f32 {
    crate::prefs::get_f64("glass_blur").map_or(DEFAULT_BLUR, |v| v.clamp(0., 80.) as f32)
}

/// The alpha of the sidebar's background colour.
pub fn sidebar_alpha() -> f32 {
    crate::prefs::get_f64("sidebar_alpha").map_or(DEFAULT_OPACITY, |v| v.clamp(0., 1.) as f32)
}

/// The step after (`up`) or before `cur` in an ascending list; the ends stay put and a value between steps moves to the
/// next one in that direction.
pub fn next_step<T: PartialOrd + Copy>(list: &[T], cur: T, up: bool) -> T {
    if up {
        list.iter().copied().find(|v| *v > cur).unwrap_or(list[list.len() - 1])
    } else {
        list.iter().rev().copied().find(|v| *v < cur).unwrap_or(list[0])
    }
}

pub fn blur_name(v: f32) -> String {
    BLUR_STEPS
        .iter()
        .find(|(_, b)| (*b - v).abs() < 0.5)
        .map_or_else(|| format!("{} px", v.round()), |(n, _)| crate::i18n::tr(n))
}

pub fn opacity_name(saved: Option<f64>) -> String {
    match saved {
        None => crate::i18n::tr("Auto"),
        Some(v) => format!("{}%", (v * 100.).round()),
    }
}

pub fn bytes_name(b: i64) -> String {
    if b >= 1 << 30 {
        format!("{} GB", (b as f64 / (1u64 << 30) as f64 * 10.).round() / 10.)
    } else {
        format!("{} MB", b >> 20)
    }
}

impl App {
    /// What the row shows between its − and + buttons.
    pub(super) fn stepper_value(&self, label: &str) -> String {
        match label {
            "Glass blur" => blur_name(glass_blur()),
            "Sidebar opacity" => opacity_name(crate::prefs::get_f64("sidebar_alpha")),
            _ => self.mv_cache.map_or_else(|| crate::i18n::tr("Engine not running"), |m| bytes_name(m.max_bytes)),
        }
    }

    /// Moves a stepper row one step.
    pub(super) fn step_value(&mut self, label: &str, up: bool, cx: &mut Context<Self>) {
        match label {
            "Glass blur" => {
                let list: Vec<f32> = BLUR_STEPS.iter().map(|(_, b)| *b).collect();
                crate::prefs::set("glass_blur", serde_json::json!(next_step(&list, glass_blur(), up)));
            }
            "Sidebar opacity" => {
                crate::prefs::set("sidebar_alpha", serde_json::json!(next_step(&OPACITY_STEPS, sidebar_alpha(), up)));
            }
            _ => {
                let Some(m) = self.mv_cache else { return };
                let next = next_step(&MV_STEPS, m.max_bytes, up);
                cx.spawn(async move |this, cx| {
                    let ok = cx
                        .background_executor()
                        .spawn(async move { crate::engine::set_mv_cache(None, Some(next)) })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        if !ok {
                            app.show_toast(crate::i18n::tr("The engine did not accept that"), cx);
                        }
                        app.refresh_settings(cx);
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_move_one_at_a_time_and_stop_at_the_ends() {
        let l = [10, 20, 30];
        assert_eq!(next_step(&l, 20, true), 30);
        assert_eq!(next_step(&l, 30, true), 30);
        assert_eq!(next_step(&l, 20, false), 10);
        assert_eq!(next_step(&l, 10, false), 10);
        // Between two steps, the next one in the direction asked.
        assert_eq!(next_step(&l, 25, true), 30);
        assert_eq!(next_step(&l, 25, false), 20);
    }

    #[test]
    fn the_defaults_are_the_look_the_sidebar_had() {
        assert_eq!(glass_blur(), 28.);
        assert_eq!(sidebar_alpha(), 0.5);
        assert_eq!(blur_name(28.), crate::i18n::tr("Medium"));
        assert_eq!(opacity_name(None), crate::i18n::tr("Auto"));
        assert_eq!(opacity_name(Some(0.65)), "65%");
    }

    #[test]
    fn only_item_less_banners_are_upsell() {
        use bad_apple_ampapi::pages::{Item, Section, SectionKind};
        let sec = |kind, items| Section {
            id: "x".into(),
            kind,
            title: Some("Try it".into()),
            subtitle: None,
            display: None,
            role: None,
            items,
            has_more: false,
            next_offset: None,
        };
        assert!(is_upsell(&sec(SectionKind::Banner, vec![])));
        assert!(!is_upsell(&sec(SectionKind::Banner, vec![Item::default()])));
        assert!(!is_upsell(&sec(SectionKind::Shelf, vec![])));
    }

    #[test]
    fn capacities_read_in_mb_and_gb() {
        assert_eq!(bytes_name(512 << 20), "512 MB");
        assert_eq!(bytes_name(2 << 30), "2 GB");
        assert_eq!(bytes_name(1_610_612_736), "1.5 GB");
    }

    #[gpui::test]
    fn each_stepper_row_moves_its_own_saved_value(cx: &mut gpui::TestAppContext) {
        use crate::engine::fake;
        let _l = crate::prefs::test_lock();
        let _e = fake::install(|_, _, _| Some((200, r#"{"enabled":true,"maxBytes":104857600,"sizeBytes":1}"#.into())));
        let (app, cx) = cx.add_window_view(|_, cx| super::super::App::bare(crate::load::Source::New, true, "T".into(), cx));
        for label in ["Glass blur", "Sidebar opacity", "MV cache size", "unknown"] {
            for up in [true, true, false, false, false] {
                app.update_in(cx, |a, _, cx| {
                    a.mv_cache = Some(crate::engine::MvCache { enabled: true, max_bytes: 100 << 20, used: 1 });
                    a.step_value(label, up, cx);
                });
                cx.run_until_parked();
            }
        }
        app.update_in(cx, |a, _, cx| {
            a.mv_cache = None;
            a.step_value("MV cache size", true, cx);
        });
        for k in ["glass_blur", "sidebar_alpha"] {
            crate::prefs::remove(k);
        }
    }
}

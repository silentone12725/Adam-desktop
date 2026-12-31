//! The drawing of the Apple Account sheet, after the earlier app's (and macOS's own): frosted, the app icon, a grouped
//! email and password field, six code boxes, and a button bar.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use gpui::prelude::*;
use gpui::*;

use super::App;
use super::figma::white;
use super::signin::{CODE_LENGTH, SignIn, Step};
use crate::i18n::tr;
use crate::theme::px;
use crate::theme::*;

/// The earlier sheet's icon, unchanged: a red rounded square with a beamed note.
static APP_ICON: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Svg,
        br##"<svg xmlns="http://www.w3.org/2000/svg" width="56" height="56" viewBox="0 0 56 56"><defs><linearGradient id="adamIconBg" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fb5c74"/><stop offset="1" stop-color="#fa233b"/></linearGradient></defs><rect width="56" height="56" rx="12.5" fill="url(#adamIconBg)"/><path fill="#fff" d="M37.6 13.2v20.6c0 2.9-2.1 5-5 5.4-2.4.3-4.3-1-4.3-3.1 0-1.9 1.4-3.3 3.6-3.8l2.4-.5c.8-.2 1.2-.7 1.2-1.5V20.4l-12 2.5v14.6c0 2.9-2.1 5-5 5.4-2.4.3-4.3-1-4.3-3.1 0-1.9 1.4-3.3 3.6-3.8l2.4-.5c.8-.2 1.2-.7 1.2-1.5V18.2c0-1 .6-1.6 1.6-1.8l13.1-2.8c.9-.2 1.5.4 1.5 1.3z"/></svg>"##.to_vec(),
    ))
});

fn link(id: &'static str, label: String, colour: Rgba) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .text_color(colour)
        .cursor_pointer()
        .hover(|s| s.opacity(0.8))
        .child(label)
}

/// The turning ring shown in the primary button while Apple is being waited for.
fn spinner() -> impl IntoElement {
    svg()
        .path("icons/spinner-arc.svg")
        .size(px(12.))
        .flex_none()
        .text_color(rgb(0xffffff))
        .with_animation(
            "si-spin",
            Animation::new(Duration::from_millis(800)).repeat(),
            |el, d| el.with_transformation(Transformation::rotate(percentage(d))),
        )
}

fn button(id: &'static str, label: String, primary: bool, enabled: bool) -> Stateful<Div> {
    push_button(div().id(id).debug_selector(move || id.into()), label, primary, enabled)
}

/// The sheet's push button, shared with the other sheets: the coloured one is what Return presses.
pub(super) fn push_button(el: Stateful<Div>, label: String, primary: bool, enabled: bool) -> Stateful<Div> {
    el
        .min_w(px(76.))
        .h(px(24.))
        .px(px(12.))
        .gap(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .text_size(px(13.))
        .text_color(if primary { rgb(0xffffff) } else { ink(1.) })
        .bg(if primary { crate::theme::accent() } else { white(0.14) })
        .opacity(if enabled { 1. } else { 0.45 })
        .shadow_sm()
        .child(label)
}

impl App {
    pub(super) fn signin_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = self.signin.as_ref()?;
        let still = crate::prefs::get_bool("reduce_motion", false);
        let (title, sub) = match s.step {
            Step::Form if !s.known_email.is_empty() => (
                tr("Sign-In Required"),
                tr("Enter the password for {email}.").replace("{email}", &s.known_email),
            ),
            Step::Form => (
                tr("Sign in with your Apple Account"),
                tr("To play Lossless and Hi-Res Lossless, sign in once more for Apple’s FairPlay protection."),
            ),
            Step::Code => (
                tr("Enter Verification Code"),
                tr("Enter the verification code sent to your other devices."),
            ),
            Step::Choice => (
                tr(&s.choice_title),
                if s.wrong_password_dialog {
                    tr("Your Apple Account or password is incorrect.")
                } else {
                    tr("How would you like to get your verification code?")
                },
            ),
        };
        let body = div()
            .pt(px(22.))
            .px(px(22.))
            .pb(px(18.))
            .flex()
            .flex_col()
            .items_center()
            .child(img(APP_ICON.clone()).size(px(56.)).mb(px(12.)))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .w_full()
                    .text_color(ink(1.))
                    .text_center()
                    .child(title),
            )
            .child(
                div()
                    .max_w(px(300.))
                    .mt(px(4.))
                    .mb(px(16.))
                    .text_size(px(12.))
                    .text_center()
                    .text_color(white(0.6))
                    .child(sub),
            );
        let mut body = match s.step {
            Step::Form => self.signin_form(s, body, cx),
            Step::Code => self.signin_code(s, body, still, cx),
            Step::Choice => {
                let mut list = div().w_full().mt(px(4.)).flex().flex_col().gap(px(6.));
                for (i, label) in s.buttons.iter().enumerate() {
                    list = list.child(
                        div()
                            .id(("si-choice", i))
                            .debug_selector(move || format!("si-choice-{i}"))
                            .min_h(px(36.))
                            .py(px(8.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .rounded(px(8.))
                            .bg(white(0.14))
                            .shadow_sm()
                            .text_size(px(13.))
                            .opacity(if s.busy { 0.45 } else { 1. })
                            .child(div().flex_1().min_w_0().child(label.clone()))
                            .on_click(cx.listener(move |app, _, _, cx| app.signin_choice(i, cx))),
                    );
                }
                body.child(list)
            }
        };
        if !s.message.is_empty() {
            let mut msg = div()
                .w_full()
                .pt(px(8.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .text_size(px(12.))
                .text_color(if s.error { tok(DESTRUCTIVE) } else { white(0.6) })
                .child(div().debug_selector(|| "si-msg".into()).w_full().child(s.message.clone()));
            if let Some(url) = s.fix_url.clone() {
                let host = url.split('/').nth(2).unwrap_or_default().to_owned();
                msg = msg.child(
                    link("si-fix", tr("Open {host}").replace("{host}", &host), rgb(0xff9a94))
                        .underline()
                        .on_click(cx.listener(move |_, _, _, _| {
                            let _ = crate::links::open_web(&url);
                        })),
                );
            }
            body = body.child(msg);
        }
        let can_go = !s.busy
            && match s.step {
                Step::Form => !s.email.trim().is_empty() && !s.password.is_empty(),
                Step::Code => s.code_ready(),
                Step::Choice => false,
            };
        let primary = if s.busy {
            tr(s.busy_label)
        } else if s.step == Step::Code {
            tr("Continue")
        } else {
            tr("Sign In")
        };
        let bar = div()
            .flex()
            .justify_end()
            .gap(px(8.))
            .pt(px(12.))
            .px(px(16.))
            .pb(px(14.))
            .border_t_1()
            .border_color(white(0.08))
            .bg(white(0.02))
            .child(
                button(
                    "si-cancel",
                    tr(if s.step == Step::Choice {
                        "Cancel Sign-In"
                    } else {
                        "Cancel"
                    }),
                    false,
                    true,
                )
                .on_click(cx.listener(|app, _, _, cx| app.close_signin(cx))),
            )
            .children((s.step != Step::Choice).then(|| {
                let b = button("si-go", String::new(), true, can_go);
                // Busy: the ring turns before what is being waited for.
                let b = if s.busy { b.opacity(0.75).child(spinner()) } else { b }.child(primary);
                b.on_click(cx.listener(|app, _, _, cx| app.submit_signin(cx)))
            }));
        let card = div()
            .id("si-card")
            .w(px(380.))
            .max_w(relative(0.92))
            .flex()
            .flex_col()
            .rounded(px(R_SHEET))
            .overflow_hidden()
            .bg(surface(0x2b2b2d99))
            .backdrop_blur(px(40.))
            .backdrop_saturate(1.8)
            .border_1()
            .border_color(white(0.1))
            .shadow_2xl()
            .text_color(white(0.88))
            .child(body)
            .child(bar)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let card = if still {
            card.into_any_element()
        } else {
            card.with_animation(
                "si-in",
                Animation::new(Duration::from_millis(200)).with_easing(ease_out_quint()),
                |el, d| el.opacity(d).relative().top(px(-8. * (1. - d))),
            )
            .into_any_element()
        };
        Some(
            div()
                .id("signin-away")
                .absolute()
                .size_full()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000052))
                .track_focus(&self.focus)
                .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                .on_key_down(cx.listener(|app, ev: &KeyDownEvent, _, cx| app.signin_key(ev, cx)))
                .child(card)
                .into_any_element(),
        )
    }

    fn signin_form(&self, s: &SignIn, body: Div, cx: &mut Context<Self>) -> Div {
        let field = |id: &'static str, hint: String, value: String, n: usize, cx: &mut Context<Self>| {
            let active = !s.busy && s.field == n;
            let empty = value.is_empty();
            let caret = || div().w(px(1.)).h(px(15.)).flex_none().bg(crate::theme::accent());
            div()
                .id(id)
                .debug_selector(move || id.into())
                .h(px(30.))
                .px(px(10.))
                .flex()
                .items_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .cursor_text()
                .text_size(px(13.))
                .text_color(if empty {
                    white(0.3)
                } else if s.busy {
                    white(0.45)
                } else {
                    ink(1.)
                })
                .children((active && empty).then(caret))
                .child(if empty { hint } else { value })
                .children((active && !empty).then(caret))
                .on_click(cx.listener(move |app, _, window, cx| {
                    if let Some(s) = app.signin.as_mut() {
                        s.field = n;
                    }
                    window.focus(&app.focus, cx);
                    cx.notify();
                }))
        };
        let masked = if s.show_password {
            s.password.clone()
        } else {
            "\u{2022}".repeat(s.password.chars().count())
        };
        let eye = div()
            .id("si-eye")
            .debug_selector(|| "si-eye".into())
            .size(px(24.))
            .flex_none()
            .rounded(px(5.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(
                svg()
                    .path(if s.show_password {
                        "icons/eye-slash.svg"
                    } else {
                        "icons/eye.svg"
                    })
                    .size(px(16.))
                    .text_color(if s.show_password {
                        crate::theme::accent()
                    } else {
                        white(0.45)
                    }),
            )
            .on_click(cx.listener(|app, _, _, cx| app.signin_reveal(cx)));
        let group = div()
            .w_full()
            .rounded(px(7.))
            .bg(tok(WELL))
            .border_1()
            .border_color(white(0.14))
            .overflow_hidden()
            .child(field("si-mail", tr("Email or Phone Number"), s.email.clone(), 0, cx))
            .child(div().h(px(1.)).bg(white(0.12)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .pr(px(4.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(field("si-pass", tr("Password"), masked, 1, cx)),
                    )
                    .child(eye),
            );
        let note = |text: String| {
            div()
                .w_full()
                .pt(px(8.))
                .px(px(2.))
                .text_size(px(11.))
                .text_color(white(0.38))
                .child(text)
        };
        let mut body = body.child(group);
        if super::signin::keyring_available() {
            body = body.child(
                div()
                    .id("si-remember")
                    .debug_selector(|| "si-remember".into())
                    .w_full()
                    .pt(px(10.))
                    .px(px(2.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(white(0.6))
                    .child(
                        div()
                            .size(px(14.))
                            .rounded(px(3.5))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(if s.remember {
                                crate::theme::accent()
                            } else {
                                white(0.14)
                            })
                            .children(
                                s.remember
                                    .then(|| svg().path("icons/check.svg").size(px(11.)).text_color(rgb(0xffffff))),
                            ),
                    )
                    .child(div().flex_1().min_w_0().child(tr("Remember my password on this computer")))
                    .on_click(cx.listener(|app, _, _, cx| {
                        if let Some(s) = app.signin.as_mut()
                            && !s.busy
                        {
                            s.remember = !s.remember;
                        }
                        cx.notify();
                    })),
            );
        }
        body = body.child(note(tr(if super::signin::keyring_available() {
            "Your password goes only to Apple. It’s saved on this computer only if you tick the box."
        } else {
            "Your password goes only to Apple and isn’t saved on this computer."
        })));
        if !s.device.is_empty() {
            body = body.child(
                note(format!("{}: {}", tr("Device"), s.device))
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(
                        link("si-device", tr("Change\u{2026}"), crate::theme::accent())
                            .on_click(cx.listener(|app, _, _, cx| app.signin_change_device(cx))),
                    ),
            );
        }
        body
    }

    fn signin_code(&self, s: &SignIn, body: Div, still: bool, cx: &mut Context<Self>) -> Div {
        let mut boxes = div().flex().items_center().justify_center().gap(px(7.)).mt(px(2.));
        for i in 0..CODE_LENGTH {
            if i == CODE_LENGTH / 2 {
                boxes = boxes.child(div().w(px(8.)).h(px(1.)).mx(px(2.)).bg(white(0.25)));
            }
            let current = !s.busy && i == s.cursor;
            let digit = s.code[i].map(|c| c.to_string());
            boxes = boxes.child(
                div()
                    .id(("si-digit", i))
                    .debug_selector(move || format!("si-digit-{i}"))
                    .w(px(38.))
                    .h(px(46.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(tok(WELL))
                    .border_1()
                    .border_color(if current { crate::theme::accent() } else { white(0.14) })
                    .text_size(px(22.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ink(1.))
                    .opacity(if s.busy { 0.55 } else { 1. })
                    .cursor_text()
                    .children(
                        (current && digit.is_none()).then(|| div().w(px(1.)).h(px(22.)).bg(crate::theme::accent())),
                    )
                    .children(digit)
                    .on_click(cx.listener(move |app, _, window, cx| {
                        if let Some(s) = app.signin.as_mut() {
                            s.cursor = i;
                        }
                        window.focus(&app.focus, cx);
                        cx.notify();
                    })),
            );
        }
        // A wrong code shakes the boxes, once per wrong code.
        let boxes = if s.shakes == 0 || still {
            boxes.into_any_element()
        } else {
            boxes
                .with_animation(
                    ("si-shake", s.shakes),
                    Animation::new(Duration::from_millis(400)),
                    |el, d| {
                        el.relative()
                            .left(px(7. * (d * std::f32::consts::TAU * 2.).sin() * -1.))
                    },
                )
                .into_any_element()
        };
        let mut body = body.child(boxes);
        // The message sits between the boxes and the links, so it is drawn by the caller after these.
        body = body.child(
            div()
                .w_full()
                .pt(px(10.))
                .flex()
                .flex_wrap()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(white(0.5))
                .child(
                    link("si-resend", tr("Resend code"), white(0.55))
                        .underline()
                        .on_click(cx.listener(|app, _, _, cx| app.signin_special("__resend__", "Resending…", cx))),
                )
                .child("\u{00b7}")
                .child(
                    link("si-cant", tr("Can\u{2019}t get to your devices?"), white(0.55))
                        .underline()
                        .on_click(cx.listener(|app, _, _, cx| {
                            if let Some(s) = app.signin.as_mut()
                                && !s.busy
                            {
                                s.phone_options = !s.phone_options;
                            }
                            cx.notify();
                        })),
                ),
        );
        if s.phone_options {
            body = body.child(
                div()
                    .w_full()
                    .mt(px(8.))
                    .py(px(8.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .bg(white(0.06))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .id("si-sms")
                            .debug_selector(|| "si-sms".into())
                            .h(px(34.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .rounded(px(7.))
                            .bg(white(0.14))
                            .text_size(px(13.))
                            .child(tr("Text me a verification code"))
                            .on_click(
                                cx.listener(|app, _, _, cx| app.signin_special("__cant_devices__", "Sending SMS…", cx)),
                            ),
                    )
                    .child(
                        div().flex().justify_center().child(
                            link("si-sms-cancel", tr("Cancel"), white(0.55))
                                .underline()
                                .text_size(px(12.))
                                .on_click(cx.listener(|app, _, _, cx| {
                                    if let Some(s) = app.signin.as_mut() {
                                        s.phone_options = false;
                                    }
                                    cx.notify();
                                })),
                        ),
                    ),
            );
        }
        body.child(div().w_full().pt(px(8.)).px(px(2.)).text_size(px(11.)).text_color(white(0.38)).child(tr(
            "Didn’t get a code? Check your other devices signed in to this account, or on an iPhone or iPad open Settings > your name > Sign-In & Security.",
        )))
    }
}

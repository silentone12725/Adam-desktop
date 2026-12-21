use std::fs::File;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use adam_alac::{PcmStream, SymphoniaDecoder};
use adam_player::{Player, PlayerConfig, PlayerState, Track};
use anyhow::{Result, anyhow};
use gpui::{
    Context, Div, InteractiveElement, ParentElement, PathPromptOptions, StatefulInteractiveElement, Styled, div, px,
    rgba,
};

use super::{App, muted, text};

#[derive(Default)]
pub(super) struct LocalAudio {
    player: Option<Arc<Player>>,
    title: String,
    error: Option<String>,
    busy: bool,
}

#[cfg(target_os = "linux")]
fn make_player() -> Result<Player> {
    use adam_sink_alsa::{AlsaConfig, AlsaSink};

    // Leave shared audio alone. Users can select a free hardware endpoint with ADAM_ALSA_DEVICE.
    let sink = AlsaSink::system(AlsaConfig::default(), false).map_err(|error| anyhow!(error))?;
    Ok(Player::new(sink, PlayerConfig::default()))
}

#[cfg(windows)]
fn make_player() -> Result<Player> {
    use adam_sink_wasapi::{WasapiConfig, WasapiSink};

    Ok(Player::new(
        WasapiSink::new(WasapiConfig::default()),
        PlayerConfig::default(),
    ))
}

#[cfg(not(any(target_os = "linux", windows)))]
fn make_player() -> Result<Player> {
    anyhow::bail!("Direct ALAC output is unavailable on this platform")
}

fn play_file(path: PathBuf) -> Result<(Arc<Player>, String)> {
    anyhow::ensure!(path.is_file(), "Choose a regular ALAC file");
    let title = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned();
    let stream = PcmStream::open(File::open(path)?, SymphoniaDecoder::new())?;
    let player = make_player()?;
    // The player defaults to unity gain. The sink negotiates the source rate and adequate sample resolution.
    player.play(Track::new(stream))?;
    Ok((Arc::new(player), title))
}

impl App {
    pub(super) fn open_local_audio(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.local_audio.busy || self.local_audio.player.is_some() {
            return;
        }
        self.local_audio.busy = true;
        self.local_audio.error = None;
        cx.notify();
        let selection = path.is_none().then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Open a local ALAC file".into()),
            })
        });
        cx.spawn(async move |this, cx| {
            let path = match selection {
                Some(selection) => match selection.await {
                    Ok(Ok(paths)) => Ok(paths.and_then(|paths| paths.into_iter().next())),
                    Ok(Err(error)) => Err(error),
                    Err(_) => Err(anyhow!("The file picker closed unexpectedly")),
                },
                None => Ok(path),
            };
            let result = match path {
                Ok(Some(path)) => cx
                    .background_executor()
                    .spawn(async move { play_file(path) })
                    .await
                    .map(Some),
                Ok(None) => Ok(None),
                Err(error) => Err(error),
            };
            let watching = this.update(cx, |app, cx| {
                let audio = &mut app.local_audio;
                audio.busy = false;
                match result {
                    Ok(Some((player, title))) => {
                        audio.player = Some(player);
                        audio.title = title;
                    }
                    Ok(None) => {}
                    Err(error) => audio.error = Some(error.to_string()),
                }
                cx.notify();
                audio.player.is_some()
            });
            if !matches!(watching, Ok(true)) {
                return;
            }

            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let active = this.update(cx, |app, cx| {
                    let audio = &mut app.local_audio;
                    let Some(player) = &audio.player else { return false };
                    let state = player.status().state;
                    if !audio.busy && matches!(state, PlayerState::Stopped | PlayerState::Failed(_)) {
                        if let PlayerState::Failed(error) = state {
                            audio.error = Some(error);
                        }
                        if let Some(player) = audio.player.take() {
                            cx.background_executor().spawn(async move { drop(player) }).detach();
                        }
                    }
                    cx.notify();
                    audio.player.is_some()
                });
                if !matches!(active, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn control_local_audio(&mut self, stop: bool, cx: &mut Context<Self>) {
        let Some(player) = self.local_audio.player.clone().filter(|_| !self.local_audio.busy) else {
            return;
        };
        self.local_audio.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let error = cx
                .background_executor()
                .spawn(async move {
                    if stop {
                        player.stop();
                        return None;
                    }
                    let result = if player.status().state == PlayerState::Paused {
                        player.resume()
                    } else {
                        player.pause()
                    };
                    result.err().map(|error| error.to_string())
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.local_audio.busy = false;
                app.local_audio.error = error;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn local_player_bar(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let audio = &self.local_audio;
        let status = audio.player.as_ref().map(|player| player.status());
        let title = if status.is_some() {
            audio.title.as_str()
        } else {
            "Local ALAC"
        };
        let details = if let Some(error) = &audio.error {
            error.clone()
        } else if let Some(format) = status.as_ref().and_then(|status| status.negotiated.as_ref()) {
            let position = audio
                .player
                .as_ref()
                .and_then(|p| p.position())
                .map_or(0, |p| p.millis());
            format!(
                "{} Hz · {}-bit output · {}:{:02}",
                format.rate,
                format.valid_bits,
                position / 60_000,
                position / 1000 % 60
            )
        } else if audio.busy {
            "Opening…".to_owned()
        } else {
            String::new()
        };

        let mut bar = div()
            .w(px((width - 24.).clamp(0., 592.)))
            .min_h(px(48.))
            .px(px(14.))
            .rounded(px(18.))
            .bg(rgba(0x262628f2))
            .text_color(text())
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(title.to_owned()))
                    .child(div().text_size(px(11.)).text_color(muted()).child(details)),
            );

        if !audio.busy {
            if let Some(status) = status {
                if matches!(status.state, PlayerState::Playing | PlayerState::Paused) {
                    let label = if status.state == PlayerState::Paused {
                        "Resume"
                    } else {
                        "Pause"
                    };
                    bar = bar.child(
                        div()
                            .id("local-pause")
                            .cursor_pointer()
                            .child(label)
                            .on_click(cx.listener(|app, _, _, cx| app.control_local_audio(false, cx))),
                    );
                }
                bar = bar.child(
                    div()
                        .id("local-stop")
                        .cursor_pointer()
                        .child("Stop")
                        .on_click(cx.listener(|app, _, _, cx| app.control_local_audio(true, cx))),
                );
            } else {
                bar = bar.child(
                    div()
                        .id("local-open")
                        .cursor_pointer()
                        .child("Open file")
                        .on_click(cx.listener(|app, _, _, cx| app.open_local_audio(None, cx))),
                );
            }
        }
        div()
            .absolute()
            .bottom(px(10.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(bar)
    }
}

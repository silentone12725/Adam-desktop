//! A question Apple raises while music is playing ("More than one device is trying to play music."): its own words and
//! buttons, held here until the app answers. The library's thread waits in [`ask`]; the app looks with [`pending`] and
//! replies with [`answer`]. Both live in one process.

use std::sync::Mutex;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Notice {
    pub id: u64,
    pub title: String,
    pub message: String,
    pub buttons: Vec<String>,
}

struct Board {
    asked: u64,
    open: Option<(Notice, SyncSender<usize>)>,
}

static BOARD: Mutex<Board> = Mutex::new(Board { asked: 0, open: None });

fn board() -> std::sync::MutexGuard<'static, Board> {
    BOARD.lock().unwrap_or_else(|e| e.into_inner())
}

/// `text` is `title\nmessage\nbutton\nbutton...`. Waits for the answer: the chosen button's index, or `None` when
/// nobody chose in time or a newer question took this one's place.
pub fn ask(text: &str, wait: Duration) -> Option<usize> {
    let mut lines = text.split('\n');
    let title = lines.next().unwrap_or_default().to_owned();
    let message = lines.next().unwrap_or_default().to_owned();
    let buttons: Vec<String> = lines.filter(|l| !l.is_empty()).map(str::to_owned).collect();
    let (tx, rx) = sync_channel(1);
    let id = {
        let mut b = board();
        b.asked += 1;
        let id = b.asked;
        b.open = Some((
            Notice {
                id,
                title,
                message,
                buttons,
            },
            tx,
        ));
        id
    };
    let got = rx.recv_timeout(wait).ok();
    let mut b = board();
    if b.open.as_ref().is_some_and(|(n, _)| n.id == id) {
        b.open = None;
    }
    got
}

/// The question waiting for an answer.
pub fn pending() -> Option<Notice> {
    board().open.as_ref().map(|(n, _)| n.clone())
}

/// Picks a button of question `id`; nothing happens if that one is no longer waiting.
pub fn answer(id: u64, button: usize) {
    let mut b = board();
    if b.open
        .as_ref()
        .is_some_and(|(n, _)| n.id == id && button < n.buttons.len())
        && let Some((_, tx)) = b.open.take()
    {
        let _ = tx.send(button);
    }
}

/// Gives up on a waiting question, so stopping is not held up by it.
pub(crate) fn dismiss() {
    board().open = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_waits_for_its_answer() {
        let asking =
            std::thread::spawn(|| ask("Two devices\nPlay here?\nCancel\nPlay Here\n", Duration::from_secs(20)));
        let n = loop {
            if let Some(n) = pending() {
                break n;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!((n.title.as_str(), n.message.as_str()), ("Two devices", "Play here?"));
        assert_eq!(n.buttons, ["Cancel", "Play Here"]);
        answer(n.id + 1, 0);
        answer(n.id, 2);
        assert!(
            pending().is_some(),
            "another question's answer and a button it has not are ignored"
        );
        answer(n.id, 1);
        assert_eq!(asking.join().unwrap(), Some(1));
        assert_eq!(pending(), None);
        // Nobody answering leaves it to the library's own choice.
        assert_eq!(ask("Again\n\nA\nB", Duration::from_millis(10)), None);
        assert_eq!(pending(), None);
    }
}

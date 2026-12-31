//! What lyrics need to know about the writing they are in: which way it runs, and where it may be taken apart.

use std::borrow::Cow;

use unicode_segmentation::UnicodeSegmentation;

use crate::load::{Syllable, Word};

/// Hebrew, Arabic and the other scripts written from the right.
fn rtl_char(c: char) -> bool {
    matches!(c, '\u{0590}'..='\u{08ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}' | '\u{10800}'..='\u{10fff}' | '\u{1e800}'..='\u{1efff}')
}

/// The direction of the first letter in the words: `None` when there is none (digits, punctuation).
fn direction<'a>(words: impl Iterator<Item = &'a Word>) -> Option<bool> {
    words
        .flatten()
        .flat_map(|s| s.text.chars())
        .find(|c| c.is_alphabetic())
        .map(rtl_char)
}

/// Whether a line is read from the right.
pub(super) fn right_to_left(words: &[Word]) -> bool {
    direction(words.iter()) == Some(true)
}

/// The words in the order to lay out in a row that runs from the right: words written from the left that follow one
/// another ("oh my god" inside an Arabic line) are turned round, so they still read from the left.
pub(super) fn right_to_left_order(words: &[Word]) -> Vec<Word> {
    let mut out: Vec<Word> = words.to_vec();
    let ltr: Vec<bool> = out.iter().map(|w| direction(std::iter::once(w)) == Some(false)).collect();
    let mut start = 0;
    while start < out.len() {
        let end = (start..out.len()).find(|i| ltr[*i] != ltr[start]).unwrap_or(out.len());
        if ltr[start] {
            out[start..end].reverse();
        }
        start = end;
    }
    out
}

/// Whether a syllable's letters may be drawn one by one: only where a letter looks the same on its own as in its word.
/// Indic, Arabic, Thai and the like (and any accent written as a mark of its own) are shaped together or not at all.
pub(super) fn letters_stand_alone(text: &str) -> bool {
    text.chars().all(|c| {
        matches!(c, '\u{0000}'..='\u{02ff}' | '\u{0370}'..='\u{0482}' | '\u{048a}'..='\u{052f}' | '\u{1e00}'..='\u{1fff}'
            | '\u{2000}'..='\u{206f}' | '\u{3000}'..='\u{3029}' | '\u{3041}'..='\u{3096}' | '\u{30a0}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}'
            | '\u{ac00}'..='\u{d7a3}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ff60}')
    })
}

/// Whether two syllables of a word have to be drawn as one piece: joined-up writing, or a cut inside what is one
/// letter on screen (a vowel sign or a virama left on the other side).
fn joined(before: &str, after: &str) -> bool {
    let cursive = |c: char| matches!(c, '\u{0600}'..='\u{08ff}' | '\u{1800}'..='\u{18af}' | '\u{fb50}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}');
    let (Some(last), Some(first)) = (before.chars().last(), after.chars().next()) else {
        return false;
    };
    if cursive(last) && cursive(first) {
        return true;
    }
    let virama = matches!(last, '\u{094d}' | '\u{09cd}' | '\u{0a4d}' | '\u{0acd}' | '\u{0b4d}' | '\u{0bcd}' | '\u{0c4d}' | '\u{0ccd}' | '\u{0d4d}' | '\u{0dca}' | '\u{1039}' | '\u{17d2}' | '\u{200d}');
    let whole = format!("{last}{first}");
    virama || whole.graphemes(true).count() == 1
}

/// Characters a line may break between, written without spaces.
fn unspaced(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ff60}' | '\u{3000}'..='\u{303f}'
        | '\u{0e00}'..='\u{0eff}' | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{17ff}')
}

/// The words as they can be drawn: syllables that are one shape are made one, and every long run of unspaced writing is
/// cut into pieces the line can break between, each keeping its share of the time (line-timed lyrics give a whole line
/// as one syllable).
pub(super) fn breakable(words: &[Word]) -> Cow<'_, [Word]> {
    const PIECE: usize = 4;
    let long = |s: &Syllable| s.text.chars().count() > PIECE * 2 && s.text.chars().any(unspaced);
    // Most lines need nothing done and are used as they are.
    if !words.iter().any(|w| w.iter().any(long) || w.windows(2).any(|p| joined(&p[0].text, &p[1].text))) {
        return words.into();
    }
    words
        .iter()
        .map(|word| {
            let mut whole: Word = Vec::new();
            for s in word {
                match whole.last_mut() {
                    Some(last) if joined(&last.text, &s.text) => {
                        last.text.push_str(&s.text);
                        last.end = s.end;
                    }
                    _ => whole.push(s.clone()),
                }
            }
            whole
                .into_iter()
                .flat_map(|s| {
                    if !long(&s) {
                        return vec![s];
                    }
                    // Cut between letters as they are seen, never between a letter and its marks.
                    let letters: Vec<&str> = s.text.graphemes(true).collect();
                    let n = letters.len() as i64;
                    let at = |i: usize| s.start + (s.end - s.start) * i as i64 / n;
                    letters
                        .chunks(PIECE)
                        .enumerate()
                        .map(|(k, c)| Syllable { start: at(k * PIECE), end: at(k * PIECE + c.len()), text: c.concat() })
                        .collect()
                })
                .collect()
        })
        .collect::<Vec<_>>()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(parts: &[&str]) -> Word {
        parts
            .iter()
            .enumerate()
            .map(|(i, t)| Syllable { start: i as i64 * 1_000, end: (i as i64 + 1) * 1_000, text: (*t).into() })
            .collect()
    }

    fn text(words: &[Word]) -> Vec<String> {
        words.iter().map(|w| w.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join("|")).collect()
    }

    #[test]
    fn only_free_standing_letters_are_taken_apart() {
        for yes in ["unbelievably", "caf\u{e9}", "Привет", "αγάπη", "愛してる", "사랑해"] {
            assert!(letters_stand_alone(yes), "{yes}");
        }
        for no in ["ਸੁਣ", "गल्ल", "مرحبا", "שלום", "รักเธอ", "வணக்கம்", "cafe\u{301}"] {
            assert!(!letters_stand_alone(no), "{no}");
        }
    }

    #[test]
    fn syllables_that_are_one_shape_are_drawn_as_one() {
        for parts in [["مر", "حبا"], ["ਸ", "ੁਣ"], ["क्", "या"], ["cafe", "\u{301}"]] {
            let words = vec![word(&parts)];
            let got = breakable(&words);
            assert_eq!(text(&got), [parts.concat()]);
            assert_eq!((got[0][0].start, got[0][0].end), (0, 2_000));
        }
        for parts in [["Hel", "lo"], ["ਕੰਗ", "ਣਾ"], ["사", "랑"]] {
            let words = vec![word(&parts)];
            assert_eq!(*breakable(&words), *words);
        }
    }

    #[test]
    fn a_long_unspaced_line_is_cut_and_keeps_its_time() {
        for line in ["誰かのこと愛したこともないんです", "ฉันรักเธอมากที่สุดในโลกนี้"] {
            let words = vec![word(&[line])];
            let cut = breakable(&words);
            let pieces = &cut[0];
            assert!(pieces.len() > 1 && pieces.iter().all(|s| s.text.graphemes(true).count() <= 4));
            assert_eq!(pieces.iter().map(|s| s.text.as_str()).collect::<String>(), line);
            assert_eq!((pieces[0].start, pieces.last().unwrap().end), (0, 1_000));
            assert!(pieces.windows(2).all(|w| w[0].end == w[1].start));
        }
        for short in ["愛だ", "unbelievably"] {
            let words = vec![word(&[short])];
            assert_eq!(*breakable(&words), *words);
        }
    }

    #[test]
    fn a_line_from_the_right_keeps_its_foreign_words_in_order() {
        let words: Vec<Word> = ["يا", "oh", "my", "god", "قلبي"].iter().map(|w| word(&[w])).collect();
        assert!(right_to_left(&words));
        assert_eq!(text(&right_to_left_order(&words)), ["يا", "god", "my", "oh", "قلبي"]);
        assert!(!right_to_left(&[word(&["ਤੇਰਾ"])]) && !right_to_left(&[word(&["123"])]));
    }
}

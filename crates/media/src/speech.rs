//! Where people speak, and where a cut is safe: after a word has died away, before the next begins.

use crate::analyze::{AudioAnalysis, Span, LOUDNESS_RATE};
use cutline_core::Word;

/// Quiet to keep after speech. Longer than before it: the end of a sentence fades out.
pub const AFTER: f64 = 0.25;
pub const BEFORE: f64 = 0.15;
/// Smallest distance to a neighbouring word that is left out.
const CLEAR: f64 = 0.06;

/// Speech recognition sometimes stretches a word into the pause that follows.
fn word_end(w: &Word) -> f64 {
    w.end.min(w.start + 0.35 + 0.08 * w.text.chars().count() as f64)
}

/// Stretches without speech. Compared to `silences` the soft start and end of sentences count as
/// speech, and a click or breath in the middle of a pause does not.
pub fn pauses(a: &AudioAnalysis, words: &[Word]) -> Vec<Span> {
    let n = a.loudness.len();
    let frame = |t: f64| ((t * LOUDNESS_RATE).round().max(0.0) as usize).min(n);
    let range = a.speech_level_db - a.noise_floor_db;
    let low = (a.noise_floor_db + (range * 0.15).max(4.0)).max(-66.0).min(a.silence_threshold_db);
    let audible = |i: usize| a.loudness[i] as f64 > low;
    let mut speech = vec![true; n];
    for q in &a.silences {
        let (x, y) = (frame(q.start), frame(q.end));
        speech[x..y].fill(false);
        let tail = (x..y).take(8).take_while(|i| audible(*i)).count();
        let onset = (x..y).rev().take(4).take_while(|i| audible(*i)).count();
        speech[x..x + tail].fill(true);
        speech[y - onset..y].fill(true);
    }
    for w in words {
        for (i, s) in speech.iter_mut().enumerate().take(frame(word_end(w))).skip(frame(w.start)) {
            *s |= audible(i);
        }
    }
    let shortest = if words.is_empty() { 0.2 } else { 0.35 };
    for (x, y) in runs(&speech, true) {
        let (from, to) = (x as f64 / LOUDNESS_RATE, y as f64 / LOUDNESS_RATE);
        let said = words.iter().any(|w| w.start < to && word_end(w) > from);
        if x > 0 && y < n && to - from < shortest && !said {
            speech[x..y].fill(false);
        }
    }
    let span =
        |(x, y): (usize, usize)| Span { start: x as f64 / LOUDNESS_RATE, end: y as f64 / LOUDNESS_RATE };
    runs(&speech, false).into_iter().map(span).filter(|s| s.end - s.start > 0.09).collect()
}

fn runs(v: &[bool], value: bool) -> Vec<(usize, usize)> {
    let mut out = vec![];
    let mut from = None;
    for i in 0..=v.len() {
        match (v.get(i) == Some(&value), from) {
            (true, None) => from = Some(i),
            (false, Some(a)) => {
                out.push((a, i));
                from = None;
            }
            _ => {}
        }
    }
    out
}

/// Moves the edges of a chosen part a little, so the first and last word are heard completely and
/// nothing is heard of the words around it.
pub fn fit(part: &Span, duration: f64, pauses: &[Span], words: &[Word]) -> Span {
    let (from, to) = (part.start, part.end);
    let inside: Vec<usize> = (0..words.len())
        .filter(|i| word_end(&words[*i]) > from + 0.08 && words[*i].start < to - 0.08)
        .collect();
    let (mut start, mut end) = (from, to);
    if let (Some(&(mut first)), Some(&(mut last))) = (inside.first(), inside.last()) {
        let middle = |i: usize| (words[i].start + word_end(&words[i])) / 2.0;
        // A word that is only half chosen belongs to the side where most of it is.
        if from > middle(first) && first < last {
            first += 1;
        }
        if to < middle(last) && first < last {
            last -= 1;
        }
        // The sound knows better than the transcript where a word starts and stops.
        let heard = words[first].start;
        let before = first.checked_sub(1).map(|i| word_end(&words[i]).min(heard));
        let pause = pauses
            .iter()
            .find(|p| (heard - 0.5..=heard + 0.15).contains(&p.end) && before.is_none_or(|b| p.end > b));
        let begins = pause.map_or(heard, |p| p.end.min(heard + 0.05));
        let room = match (pause, first.checked_sub(1)) {
            (Some(p), _) => p.start.min(begins),
            (None, Some(i)) => (words[i].end + CLEAR).min(begins),
            (None, None) => 0.0,
        };
        start = from.clamp(room, (begins - BEFORE).max(room));

        let w = &words[last];
        let after = words.get(last + 1).map(|n| n.start.max(word_end(w)));
        let pause = pauses.iter().find(|p| {
            (word_end(w) - 0.15..=w.end.max(word_end(w)) + 0.5).contains(&p.start)
                && after.is_none_or(|a| p.start < a)
        });
        let stops = pause.map_or(w.end, |p| p.start);
        let room = after.map_or(duration, |a| a - CLEAR).max(stops);
        end = to.clamp((stops + AFTER).min(room), room);
    } else if words.is_empty() {
        let around = |t: f64| pauses.iter().find(|p| p.start <= t && t < p.end);
        // In the middle of speech: on to the pause that comes, or back to the one that was.
        if let Some(p) = around(to).or_else(|| pauses.iter().find(|p| (0.0..=1.0).contains(&(p.start - to))))
        {
            end = to.max(p.start + AFTER).min(p.end.max(to));
        }
        if let Some(p) =
            around(from).or_else(|| pauses.iter().rfind(|p| (0.0..=1.0).contains(&(from - p.end))))
        {
            start = from.min(p.end - BEFORE).max(p.start.min(from));
        }
    }
    let (start, end) = (start.max(0.0), end.min(duration));
    if end - start < 0.1 {
        return part.clone();
    }
    Span { start, end }
}

/// Whether two parts that follow each other in the source are better left as one: so little is
/// left out between them that a cut would only be a hiccup.
pub fn continuous(end: f64, next: f64, words: &[Word]) -> bool {
    next - end < 0.4 && !words.iter().any(|w| (end..next).contains(&((w.start + word_end(w)) / 2.0)))
}

/// Whether a sentence ends with this word.
pub fn ends_sentence(words: &[Word], i: usize) -> bool {
    words[i].text.trim_end().ends_with(['.', '?', '!', '…'])
        || words.get(i + 1).is_none_or(|n| n.start - word_end(&words[i]) > 0.7)
}

/// The last word heard before `end`.
pub fn last_word(words: &[Word], from: f64, end: f64) -> Option<usize> {
    words.iter().rposition(|w| w.start < end - 0.08 && word_end(w) > from + 0.08)
}

/// The end of the sentence that is being said at `end`, when that is near. A video must not stop
/// halfway a sentence.
pub fn finish(from: f64, end: f64, words: &[Word]) -> f64 {
    let Some(last) = last_word(words, from, end) else { return end };
    (last..words.len())
        .take_while(|i| words[*i].end - end < 10.0)
        .find(|i| ends_sentence(words, *i))
        .map_or(end, |i| end.max(word_end(&words[i])))
}

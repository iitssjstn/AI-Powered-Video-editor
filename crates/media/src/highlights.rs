//! Scores moments from local analysis, without any language model.

use crate::analyze::{AudioAnalysis, Repeat, Span, VisualAnalysis, LOUDNESS_RATE, VISUAL_STEP};
use cutline_core::Word;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Highlight {
    pub start: f64,
    pub end: f64,
    /// 0-1, relative to the best moment of this source.
    pub score: f64,
    pub reasons: Vec<String>,
    pub transcript: String,
}

/// Exclamations that tend to mark a reaction, in English and Dutch.
const EXCITED: [&str; 32] = [
    "wow",
    "omg",
    "insane",
    "crazy",
    "amazing",
    "incredible",
    "unbelievable",
    "no way",
    "holy",
    "lets go",
    "let's go",
    "yes",
    "finally",
    "best",
    "worst",
    "secret",
    "important",
    "never",
    "clutch",
    "win",
    "gek",
    "ongelooflijk",
    "geweldig",
    "eindelijk",
    "belangrijk",
    "nooit",
    "beste",
    "gewonnen",
    "niet normaal",
    "bizar",
    "lachen",
    "haha",
];

fn normalize(v: &mut [f64]) {
    let n = v.len().max(1) as f64;
    let mean = v.iter().sum::<f64>() / n;
    let sd = (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n).sqrt();
    for x in v {
        *x = if sd > 1e-9 { ((*x - mean) / sd).clamp(-3.0, 4.0) } else { 0.0 };
    }
}

/// What stands out in each second, from sound, movement and speech.
struct Signals {
    loud: Vec<f64>,
    motion: Vec<f64>,
    speech: Vec<f64>,
    excited: Vec<f64>,
    score: Vec<f64>,
}

/// How interesting each second is, compared to the rest of the same source.
pub fn interest(
    duration: f64,
    audio: Option<&AudioAnalysis>,
    visual: Option<&VisualAnalysis>,
    words: &[Word],
) -> Vec<f64> {
    signals(duration, audio, visual, words).score
}

fn signals(
    duration: f64,
    audio: Option<&AudioAnalysis>,
    visual: Option<&VisualAnalysis>,
    words: &[Word],
) -> Signals {
    let n = duration.ceil().max(1.0) as usize;
    let mut loud = vec![0f64; n];
    let mut motion = vec![0f64; n];
    let mut speech = vec![0f64; n];
    let mut excited = vec![0f64; n];
    let mut quiet = vec![0f64; n];
    if let Some(a) = audio {
        for (i, c) in a.loudness.chunks(LOUDNESS_RATE as usize).enumerate().take(n) {
            loud[i] = c.iter().map(|v| (*v as f64).max(-60.0)).sum::<f64>() / c.len() as f64;
        }
        for p in &a.peaks {
            excited[(p.time as usize).min(n - 1)] += p.above_db / 12.0;
        }
        for s in &a.silences {
            for (i, q) in
                quiet.iter_mut().enumerate().take((s.end.ceil() as usize).min(n)).skip(s.start as usize)
            {
                *q += (s.end.min(i as f64 + 1.0) - s.start.max(i as f64)).max(0.0);
            }
        }
    }
    if let Some(v) = visual {
        let per = (1.0 / VISUAL_STEP) as usize;
        for (i, c) in v.motion.chunks(per).enumerate().take(n) {
            motion[i] = c.iter().map(|v| *v as f64).sum::<f64>() / c.len() as f64;
        }
    }
    for (i, w) in words.iter().enumerate() {
        let s = (w.start as usize).min(n - 1);
        speech[s] += 1.0;
        let clean =
            |s: &str| s.to_lowercase().replace(|c: char| !c.is_alphanumeric() && c != '\'' && c != ' ', "");
        let one = clean(&w.text);
        let two = words.get(i + 1).map(|x| format!("{one} {}", clean(&x.text))).unwrap_or_default();
        if EXCITED.contains(&one.trim()) || EXCITED.contains(&two.trim()) {
            excited[s] += 1.5;
        }
        if w.text.contains('!') || w.text.contains('?') {
            excited[s] += 0.5;
        }
    }
    normalize(&mut loud);
    normalize(&mut motion);
    normalize(&mut speech);
    let score: Vec<f64> = (0..n)
        .map(|i| loud[i] + 0.7 * motion[i] + 0.4 * speech[i] + 1.2 * excited[i].min(3.0) - 1.5 * quiet[i])
        .collect();
    Signals { loud, motion, speech, excited, score }
}

pub fn find(
    duration: f64,
    audio: Option<&AudioAnalysis>,
    visual: Option<&VisualAnalysis>,
    words: &[Word],
    count: usize,
    length: f64,
) -> Vec<Highlight> {
    let n = duration.ceil().max(1.0) as usize;
    let length = length.clamp(1.0, duration);
    let Signals { loud, motion, speech, excited, score } = signals(duration, audio, visual, words);
    let mut sum = vec![0f64; n + 1];
    for i in 0..n {
        sum[i + 1] = sum[i] + score[i];
    }
    let len = (length.round() as usize).clamp(1, n);
    let mut windows: Vec<(f64, usize)> =
        (0..=n - len).map(|i| ((sum[i + len] - sum[i]) / len as f64, i)).collect();
    windows.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut picked: Vec<(f64, usize)> = vec![];
    for w in windows {
        if picked.len() >= count {
            break;
        }
        if picked.iter().all(|p| p.1.abs_diff(w.1) >= len) {
            picked.push(w);
        }
    }
    let best = picked.first().map_or(1.0, |p| p.0);
    let worst = score.iter().copied().fold(f64::MAX, f64::min).min(best - 1e-6);
    let avg = |v: &[f64], a: usize| v[a..(a + len).min(n)].iter().sum::<f64>() / len as f64;
    picked
        .into_iter()
        .map(|(s, a)| {
            let raw = Span { start: a as f64, end: (a + len) as f64 };
            let r = snap(&raw, duration, audio, visual, words);
            let mut reasons = vec![];
            for (v, limit, text) in [
                (&loud, 0.4, "louder than average"),
                (&motion, 0.4, "a lot of movement"),
                (&speech, 0.4, "dense speech"),
                (&excited, 0.05, "sudden peaks or excited words"),
            ] {
                if avg(v, a) > limit {
                    reasons.push(text.to_string());
                }
            }
            Highlight {
                score: ((s - worst) / (best - worst)).clamp(0.0, 1.0),
                transcript: words
                    .iter()
                    .filter(|w| w.start >= r.start - 0.05 && w.end <= r.end + 0.05)
                    .map(|w| w.text.trim())
                    .collect::<Vec<_>>()
                    .join(" "),
                start: r.start,
                end: r.end,
                reasons,
            }
        })
        .collect()
}

/// Moves edges to a nearby pause or cut so no word is chopped in half.
fn snap(
    s: &Span,
    duration: f64,
    audio: Option<&AudioAnalysis>,
    visual: Option<&VisualAnalysis>,
    words: &[Word],
) -> Span {
    let mut points: Vec<f64> = vec![0.0, duration];
    if let Some(a) = audio {
        points.extend(a.silences.iter().map(|q| (q.start + q.end) / 2.0));
    }
    if words.is_empty() {
        points.extend(visual.into_iter().flat_map(|v| v.scenes.iter().map(|s| s.start)));
    }
    points.extend(
        words.windows(2).filter(|w| w[1].start - w[0].end > 0.15).map(|w| (w[0].end + w[1].start) / 2.0),
    );
    let near = |t: f64| {
        points
            .iter()
            .copied()
            .filter(|p| (p - t).abs() <= 2.0)
            .min_by(|a, b| (a - t).abs().total_cmp(&(b - t).abs()))
            .unwrap_or(t)
            .clamp(0.0, duration)
    };
    let (a, b) = (near(s.start), near(s.end));
    if b - a < (s.end - s.start) * 0.5 {
        Span { start: s.start.min(duration), end: s.end.min(duration) }
    } else {
        Span { start: a, end: b }
    }
}

/// What people say when a video, conversation or game is over, in English and Dutch.
const CLOSING: [&str; 40] = [
    "thanks for watching",
    "thank you for watching",
    "see you next",
    "see you in the next",
    "see you later",
    "see you guys",
    "until next time",
    "that's it for",
    "thats it for",
    "that was it",
    "that's all for",
    "goodbye",
    "good bye",
    "bye bye",
    "take care",
    "good game",
    "we won",
    "we lost",
    "game over",
    "victory",
    "bedankt voor het kijken",
    "bedankt voor het luisteren",
    "tot de volgende",
    "tot volgende",
    "tot ziens",
    "tot later",
    "tot snel",
    "dat was het",
    "dat was 'm",
    "dat was hem",
    "dit was het",
    "dit was de video",
    "doei",
    "later mannen",
    "fijne avond",
    "fijne dag",
    "we hebben gewonnen",
    "we hebben verloren",
    "laat een like",
    "vergeet niet te abonneren",
];

/// Places where a video can end naturally, best first: a goodbye, a conclusion or the last strong
/// moment. `moments` are the highlights of the same source.
pub fn endings(duration: f64, moments: &[Highlight], words: &[Word]) -> Vec<Highlight> {
    let mut sentences: Vec<Highlight> = vec![];
    let mut from = 0;
    for i in 0..words.len() {
        if !crate::speech::ends_sentence(words, i) {
            continue;
        }
        let transcript = words[from..=i].iter().map(|w| w.text.trim()).collect::<Vec<_>>().join(" ");
        sentences.push(Highlight {
            start: words[from].start,
            end: words[i].end,
            score: 0.0,
            reasons: vec![],
            transcript,
        });
        from = i + 1;
    }
    let late = |t: f64| (t / duration.max(1.0)).clamp(0.0, 1.0);
    let mut out: Vec<Highlight> = vec![];
    let closes = |s: &Highlight| {
        let text = s.transcript.to_lowercase().replace('’', "'");
        s.end > duration * 0.2 && CLOSING.iter().any(|c| text.contains(c))
    };
    for (i, s) in sentences.iter().enumerate().rev().filter(|(_, s)| closes(s)).take(4) {
        // A little of what comes before it, so the goodbye does not come out of nowhere.
        let lead = sentences[..i].iter().rfind(|p| s.start - p.start > 4.0 || s.start - p.end > 3.0);
        let start = lead.filter(|p| s.start - p.start < 15.0).map_or(s.start, |p| p.start);
        let score = 0.6 + 0.4 * late(s.end);
        out.push(Highlight { start, score, reasons: vec!["closing words".into()], ..s.clone() });
    }
    let mut strong: Vec<&Highlight> =
        moments.iter().filter(|m| m.start > duration * 0.6 && m.score >= 0.4).collect();
    strong.sort_by(|a, b| b.start.total_cmp(&a.start));
    for m in strong.into_iter().take(3) {
        let reasons = [vec!["late strong moment".to_string()], m.reasons.clone()].concat();
        out.push(Highlight { score: 0.35 * m.score + 0.35 * late(m.end), reasons, ..m.clone() });
    }
    if let Some(s) = sentences.last().filter(|s| !out.iter().any(|o| (o.end - s.end).abs() < 1.0)) {
        out.push(Highlight { score: 0.4, reasons: vec!["last words of the recording".into()], ..s.clone() });
    }
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    out
}

/// Sentences said more than once: usually retakes, where the last attempt is the keeper.
pub fn speech_repeats(words: &[Word]) -> Vec<Repeat> {
    let mut sentences: Vec<(Span, Vec<String>)> = vec![];
    let mut current: Vec<&Word> = vec![];
    let clean = |w: &Word| w.text.to_lowercase().replace(|c: char| !c.is_alphanumeric(), "");
    for (i, w) in words.iter().enumerate() {
        current.push(w);
        let pause = words.get(i + 1).is_none_or(|n| n.start - w.end > 0.7);
        if w.text.trim_end().ends_with(['.', '?', '!']) || pause {
            let span = Span { start: current[0].start, end: w.end };
            sentences.push((span, current.iter().map(|w| clean(w)).filter(|s| !s.is_empty()).collect()));
            current.clear();
        }
    }
    let mut out = vec![];
    for i in 0..sentences.len() {
        for j in i + 1..(i + 6).min(sentences.len()) {
            let (a, b) = (&sentences[i].1, &sentences[j].1);
            if a.len() < 4 || b.len() < 4 {
                continue;
            }
            let similarity = 2.0 * common(a, b) as f64 / (a.len() + b.len()) as f64;
            if similarity >= 0.75 {
                out.push(Repeat {
                    first: sentences[i].0.clone(),
                    again: sentences[j].0.clone(),
                    kind: "speech".into(),
                    similarity,
                });
                break;
            }
        }
    }
    out
}

/// Longest common subsequence.
fn common(a: &[String], b: &[String]) -> usize {
    let mut row = vec![0usize; b.len() + 1];
    for x in a {
        let mut diagonal = 0;
        for (j, y) in b.iter().enumerate() {
            let up = row[j + 1];
            row[j + 1] = if x == y { diagonal + 1 } else { up.max(row[j]) };
            diagonal = up;
        }
    }
    row[b.len()]
}

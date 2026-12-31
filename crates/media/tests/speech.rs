//! Cuts leave words whole and only happen where something goes.

use cutline_core::Word;
use cutline_media::analyze::{summarize_audio, AudioAnalysis, Span};
use cutline_media::speech::{fit as speech_fit, *};

const ROOM: (f64, f64) = (cutline_core::taste::BEFORE, cutline_core::taste::AFTER);

/// Loudness from (seconds, dB) pieces, 20 values per second.
fn sound(pieces: &[(f64, i8)]) -> AudioAnalysis {
    summarize_audio(pieces.iter().flat_map(|(s, db)| vec![*db; (s * 20.0).round() as usize]).collect())
}
fn word(text: &str, start: f64, end: f64) -> Word {
    Word { text: text.into(), start, end }
}
fn near(s: &Span, start: f64, end: f64) -> bool {
    (s.start - start).abs() < 0.03 && (s.end - end).abs() < 0.03
}

#[test]
fn the_soft_end_of_a_sentence_is_speech() {
    // Speech until 2.0, fading out until 2.3, quiet until 4.0, a soft start, speech.
    let a = sound(&[(2.0, -20), (0.15, -45), (0.15, -50), (1.6, -62), (0.1, -48), (2.0, -20)]);
    assert!((a.silences[0].start - 2.15).abs() < 0.01, "plain silence starts too early");
    let p = pauses(&a, &[]);
    assert_eq!(p.len(), 1, "{p:?}");
    assert!(near(&p[0], 2.3, 3.9), "{p:?}");
}

#[test]
fn a_click_in_a_pause_is_not_speech_but_a_word_is() {
    let a = sound(&[(2.0, -20), (1.0, -62), (0.15, -25), (1.0, -62), (2.0, -20)]);
    assert_eq!(pauses(&a, &[]).len(), 1);
    let words = [word("Goed.", 1.0, 2.0), word("ja", 3.0, 3.15), word("Dan", 4.2, 4.5)];
    assert_eq!(pauses(&a, &words).len(), 2);
    // A word that speech recognition stretched over the pause does not hide it.
    let words = [word("Goed.", 1.6, 4.1), word("Dan", 4.2, 4.5)];
    let p = pauses(&a, &words);
    assert!(p.len() == 1 && near(&p[0], 2.0, 4.15), "{p:?}");
}

#[test]
fn chosen_parts_keep_their_words_whole() {
    let a = sound(&[(0.5, -62), (2.0, -20), (0.2, -48), (1.3, -62), (1.0, -20), (1.0, -62)]);
    let words = [
        word("Dit", 0.5, 0.8),
        word("is", 0.9, 1.1),
        word("mooi.", 1.2, 2.3),
        word("En", 4.0, 4.2),
        word("door.", 4.3, 5.0),
    ];
    let p = pauses(&a, &words);
    let fit = |start, end| fit(&Span { start, end }, 6.0, &p, &words, ROOM);
    // Ending exactly where the transcript says, or halfway the last word: heard to the end.
    for end in [2.3, 1.9, 2.5] {
        assert!(near(&fit(0.5, end), 0.35, 2.95), "{end}: {:?}", fit(0.5, end));
    }
    // More quiet than needed stays when it was chosen, but the next word is left out completely.
    assert!(near(&fit(0.2, 3.5), 0.2, 3.5));
    assert!(near(&fit(0.2, 4.05), 0.2, 3.94), "{:?}", fit(0.2, 4.05));
    // Between words without a pause only a little can be added.
    assert!(near(&fit(0.9, 2.3), 0.86, 2.95), "{:?}", fit(0.9, 2.3));
    assert!(near(&fit(0.5, 0.8), 0.35, 0.84), "{:?}", fit(0.5, 0.8));
    // Someone who likes more room gets it, but never at the cost of the next word.
    let wide = |start, end| speech_fit(&Span { start, end }, 6.0, &p, &words, (0.3, 0.6));
    assert!(near(&wide(0.5, 2.3), 0.2, 3.3) && near(&wide(0.5, 0.8), 0.2, 0.84), "{:?}", wide(0.5, 2.3));
    // Never outside the file.
    assert!(fit(0.0, 6.0).end <= 6.0 && fit(4.0, 5.0).start >= 3.8);
}

#[test]
fn without_a_transcript_the_sound_decides() {
    let a = sound(&[(3.0, -20), (1.0, -62), (3.0, -20), (1.0, -62), (3.0, -20)]);
    let p = pauses(&a, &[]);
    let fit = |start, end| fit(&Span { start, end }, 11.0, &p, &[], ROOM);
    assert!(near(&fit(4.0, 6.5), 3.85, 7.25), "{:?}", fit(4.0, 6.5));
    assert!(near(&fit(4.3, 7.0), 3.85, 7.25), "{:?}", fit(4.3, 7.0));
    // Nothing nearby: the choice stands.
    assert!(near(&fit(5.5, 5.8), 5.5, 5.8));
}

#[test]
fn hardly_any_gap_means_no_cut() {
    let words = [word("een", 0.0, 0.4), word("eh", 0.5, 0.7), word("twee", 0.8, 1.2)];
    assert!(continuous(1.0, 1.0, &[]) && continuous(1.0, 1.3, &[]) && !continuous(1.0, 1.6, &[]));
    assert!(!continuous(0.45, 0.75, &words), "a word was left out on purpose");
}

#[test]
fn a_video_does_not_stop_halfway_a_sentence() {
    let words = [
        word("Dat", 0.0, 0.3),
        word("was", 0.4, 0.6),
        word("het.", 0.7, 1.0),
        word("Tot", 1.2, 1.4),
        word("de", 1.5, 1.6),
        word("volgende", 1.7, 2.2),
        word("keer", 2.3, 2.6),
        word("nog", 5.0, 5.2),
    ];
    assert_eq!(finish(0.0, 0.5, &words), 1.0);
    assert_eq!(finish(0.0, 1.0, &words), 1.0);
    assert_eq!(finish(0.0, 1.8, &words), 2.6, "a long pause also ends a sentence");
    assert_eq!(finish(0.0, 4.0, &words), 4.0);
    assert_eq!(finish(3.0, 4.0, &words), 4.0, "nothing is said here");
}

#[test]
fn possible_endings_come_from_words_and_moments() {
    use cutline_media::highlights::{endings, Highlight};
    let said = "Kijk daar gaat hij. Wat een schot! Bedankt voor het kijken en tot de volgende keer. Staat hij nog aan?";
    let words: Vec<Word> = said
        .split(' ')
        .enumerate()
        .map(|(i, w)| word(w, 500.0 + i as f64 * 0.5, 500.4 + i as f64 * 0.5))
        .collect();
    let moment = |start: f64, score: f64| Highlight {
        start,
        end: start + 10.0,
        score,
        reasons: vec!["loud".into()],
        transcript: String::new(),
    };
    let e = endings(600.0, &[moment(100.0, 1.0), moment(450.0, 0.8), moment(480.0, 0.2)], &words);
    let goodbye = e.iter().find(|e| e.transcript.contains("volgende keer")).unwrap();
    assert!((goodbye.end - 507.9).abs() < 0.01, "{goodbye:?}");
    assert!(e.iter().any(|e| e.start == 450.0) && !e.iter().any(|e| e.start == 100.0), "{e:?}");
    assert!(e[0].score >= e[1].score);
    assert!(endings(600.0, &[], &[]).is_empty());
}

//! Writes what `eval` says about a varied timeline to a file that the frontend's tests compare
//! their port with. Run with UPDATE_FIXTURES=1 after changing `eval`.

use cutline_core::{eval::*, *};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

#[test]
fn preview_fixtures_are_current() {
    let id = Uuid::from_u128(7);
    let media = HashMap::from([(
        id,
        MediaInfo { kind: MediaKind::Video, duration: 100.0, width: 1280, height: 720, has_audio: true },
    )]);
    let mut tl = Timeline::new(1080, 1920, 30, 1);
    tl.tracks[0].id = "v".into();
    tl.tracks[1].id = "a".into();
    tl.tracks[1].pan = -0.4;
    tl.tracks[1].volume_db = -3.0;
    let kinds = [
        None,
        Some(TransitionKind::Crossfade),
        Some(TransitionKind::Dip),
        Some(TransitionKind::WipeLeft),
        Some(TransitionKind::WipeRight),
        Some(TransitionKind::SlideLeft),
        Some(TransitionKind::SlideRight),
        Some(TransitionKind::Zoom),
        Some(TransitionKind::SlideUp),
        Some(TransitionKind::SlideDown),
        Some(TransitionKind::Flash),
        Some(TransitionKind::Blur),
        Some(TransitionKind::Spin),
        Some(TransitionKind::Glitch),
        Some(TransitionKind::Whip),
    ];
    let easings = [Easing::Linear, Easing::Hold, Easing::EaseIn, Easing::EaseOut, Easing::EaseInOut];
    for (i, kind) in kinds.into_iter().enumerate() {
        let f = i as f64;
        let mut c = Clip::new(
            Content::Media { media_id: id, source_in: 3.0 * f, speed: [1.0, 2.0, 0.5][i % 3] },
            2.0 * f,
            2.0,
        );
        c.id = format!("m{i}");
        c.transition_in = kind.map(|kind| Transition { kind, duration: 0.8 });
        c.transform.fit = if i % 2 == 0 { Fit::Cover } else { Fit::Contain };
        c.transform.crop_left = 0.03 * f;
        c.transform.crop_top = 0.02 * f;
        c.transform.rotation = 5.0 * f;
        c.color.tint = 0.1 * f;
        c.color.contrast = -0.1 * f;
        c.effects = Effects {
            blur: f,
            vignette: 0.1 * f,
            fade_in: if i == 0 { 0.5 } else { 0.0 },
            fade_out: if i == 7 { 0.6 } else { 0.0 },
            shake: if i % 4 == 3 { 0.7 } else { 0.0 },
            sepia: 0.05 * f,
            grain: 0.03 * f,
            blur_background: i % 3 == 1,
            ..Default::default()
        };
        c.audio.fade_in = 0.1 * f;
        c.audio.fade_out = 0.2;
        let key = |time, value| Keyframe { time, value, easing: easings[i % 5] };
        c.keyframes = BTreeMap::from([
            ("scale".into(), vec![key(0.2, 1.0), key(1.1, 1.5), key(1.8, 0.8)]),
            ("volume_db".into(), vec![key(0.0, -20.0), key(1.0, 0.0)]),
            ("x".into(), vec![key(0.5, -0.2)]),
            ("glitch".into(), vec![key(0.3, 0.0), key(0.9, 1.0), key(1.5, 0.2)]),
        ]);
        tl.tracks[0].clips.push(c.clone());
        c.id = format!("s{i}");
        tl.tracks[1].clips.push(c);
    }
    let mut text = Track::new(TrackKind::Subtitle, "t");
    text.id = "t".into();
    for (i, animation) in [
        TextAnimation::None,
        TextAnimation::Fade,
        TextAnimation::Pop,
        TextAnimation::SlideUp,
        TextAnimation::SlideLeft,
        TextAnimation::Bounce,
        TextAnimation::Zoom,
    ]
    .into_iter()
    .enumerate()
    {
        let words = (0..3)
            .map(|w| Word { text: format!("w{w}"), start: 0.2 + 0.4 * w as f64, end: 0.5 + 0.4 * w as f64 })
            .collect();
        let style = TextStyle {
            animation,
            highlight_color: if i % 2 == 0 { "#ff0000".into() } else { String::new() },
            ..Default::default()
        };
        let mut c =
            Clip::new(Content::Text { text: "a b c".into(), style, words }, 0.5 + 2.0 * i as f64, 1.5);
        c.id = format!("t{i}");
        text.clips.push(c);
    }
    tl.tracks.push(text);

    let samples: Vec<_> = (0..305)
        .map(|n| {
            let t = n as f64 / 10.0;
            let gains: Vec<f64> = (0..15).map(|i| clip_gain(&tl, &tl.tracks[1], i, t)).collect();
            json!({"t": t, "layers": layers(&tl, &media, t), "gains": gains})
        })
        .collect();
    let info = &media[&id];
    let text =
        serde_json::to_string(&json!({"timeline": tl, "media": {id.to_string(): info}, "samples": samples}))
            .unwrap()
            + "\n";
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../frontend/src/engine/eval.fixtures.json");
    if std::env::var("UPDATE_FIXTURES").is_ok() {
        std::fs::write(path, &text).unwrap();
    }
    assert!(
        std::fs::read_to_string(path).unwrap_or_default() == text,
        "run UPDATE_FIXTURES=1 cargo test -p cutline-core and update frontend/src/engine/eval.ts"
    );
}

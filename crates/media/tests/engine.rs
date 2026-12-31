//! End-to-end checks on real encoded files. Test footage carries its own frame number as a
//! binary bar code, so every output frame can be traced back to the exact source frame.

use cutline_core::*;
use cutline_media::{
    analyze, audio, caps::*, derive, highlights, probe, proc::*, render::*, text, video, Source,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command as Cmd;
use std::sync::{Arc, OnceLock};
use uuid::Uuid;

const CODE: Uuid = Uuid::from_u128(1);
const TONE: Uuid = Uuid::from_u128(2);

struct Fixture {
    _dir: PathBuf,
    sources: HashMap<Uuid, Source>,
    scenes: PathBuf,
    speech: PathBuf,
}

fn tools() -> Tools {
    Tools { threads: 2, background: false, ..Default::default() }
}

fn ff(args: &[&str]) {
    let ok = Cmd::new("ffmpeg")
        .args(["-y", "-nostdin", "-loglevel", "error"])
        .args(args)
        .status()
        .unwrap()
        .success();
    assert!(ok, "ffmpeg {args:?}");
}

fn fixture() -> &'static Fixture {
    static F: OnceLock<Fixture> = OnceLock::new();
    F.get_or_init(|| {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("engine-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = |n: &str| dir.join(n).to_string_lossy().into_owned();
        let bars = "geq=lum='if(bitand(N,pow(2,floor(X/32))),235,16)':cb=128:cr=128";
        ff(&[
            "-f",
            "lavfi",
            "-i",
            &format!("color=black:s=320x180:r=30:d=12,{bars},format=yuv420p"),
            "-f",
            "lavfi",
            "-i",
            "sine=f=440:r=48000:d=12,volume=4",
            "-c:v",
            "libx264",
            "-g",
            "48",
            "-crf",
            "12",
            "-c:a",
            "aac",
            &p("code.mp4"),
        ]);
        ff(&["-f", "lavfi", "-i", "sine=f=1000:r=44100:d=6,volume=4", "-c:a", "pcm_s16le", &p("tone.wav")]);
        ff(&[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=640x360:r=25:d=3",
            "-f",
            "lavfi",
            "-i",
            "mandelbrot=s=640x360:r=25",
            "-f",
            "lavfi",
            "-i",
            "color=black:s=640x360:r=25:d=2",
            "-filter_complex",
            "[1:v]trim=duration=4,setpts=PTS-STARTPTS[m];[0:v][m][2:v]concat=n=3:v=1,format=yuv420p",
            "-c:v",
            "libx264",
            &p("scenes.mp4"),
        ]);
        ff(&[
            "-f",
            "lavfi",
            "-i",
            "sine=f=300:r=48000:d=10",
            "-af",
            "volume='if(between(t,2,3.5)+between(t,6,7),0.0005,2)':eval=frame",
            &p("speech.wav"),
        ]);
        let src = |n: &str| {
            let path = dir.join(n);
            Source { probe: probe::probe(&tools(), &path).unwrap(), path }
        };
        Fixture {
            sources: HashMap::from([(CODE, src("code.mp4")), (TONE, src("tone.wav"))]),
            scenes: dir.join("scenes.mp4"),
            speech: dir.join("speech.wav"),
            _dir: dir,
        }
    })
}

fn caps() -> &'static Capabilities {
    static C: OnceLock<Capabilities> = OnceLock::new();
    C.get_or_init(|| Capabilities::detect(&tools()))
}

fn timeline(commands: &[Command]) -> Timeline {
    let mut tl = Timeline::new(320, 180, 30, 1);
    tl.tracks[0].id = "tv".into();
    tl.tracks[1].id = "ta".into();
    apply_all(&tl, commands, &video::catalog(&fixture().sources)).unwrap()
}

fn add(id: &str, from: f64, to: f64) -> Command {
    Command::AddMedia {
        track_id: "tv".into(),
        media_id: CODE,
        start: None,
        source_in: from,
        source_out: Some(to),
        mode: PlaceMode::Overwrite,
        id: Some(id.into()),
        separate_audio: Some(false),
    }
}

fn export(tl: &Timeline, name: &str, settings: ExportSettings) -> (PathBuf, RenderReport) {
    let f = fixture();
    let out = f._dir.join(format!("{name}.{}", settings.container.extension()));
    let work = f._dir.join(format!("{name}-work"));
    let r = render(
        &RenderRequest {
            tools: &tools(),
            caps: caps(),
            timeline: tl,
            sources: &f.sources,
            processed: &HashMap::new(),
            settings: &settings,
            work: &work,
            out: &out,
            parallel: 2,
        },
        &Ctl::default(),
    )
    .unwrap();
    (out, r)
}

fn frame_number(rgba: &[u8], w: usize, h: usize) -> i64 {
    (0..10)
        .map(|b| {
            let x = b * w / 10 + w / 20;
            ((rgba[(h / 2 * w + x) * 4] > 128) as i64) << b
        })
        .sum()
}

fn decode_numbers(path: &Path, w: usize, h: usize) -> Vec<i64> {
    let out = Cmd::new("ffmpeg")
        .args(["-loglevel", "error", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .output()
        .unwrap();
    out.stdout.chunks_exact(w * h * 4).map(|f| frame_number(f, w, h)).collect()
}

fn pts(path: &Path) -> Vec<f64> {
    let out = Cmd::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "frame=pts_time", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().lines().filter_map(|l| l.trim_matches(',').parse().ok()).collect()
}

fn level(path: &Path, from: f64, to: f64) -> f64 {
    let out = Cmd::new("ffmpeg")
        .args(["-loglevel", "error", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-af", &format!("atrim={from}:{to},pan=mono|c0=c0"), "-f", "f32le", "-"])
        .output()
        .unwrap();
    let s: Vec<f32> = out.stdout.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    20.0 * (s.iter().map(|v| (v * v) as f64).sum::<f64>() / s.len() as f64).sqrt().max(1e-9).log10()
}

#[test]
fn export_contains_exactly_the_expected_source_frames() {
    let before = Sha256::digest(std::fs::read(&fixture().sources[&CODE].path).unwrap());
    let tl = timeline(&[
        add("a", 1.0, 3.0),
        add("b", 5.0, 9.0),
        add("c", 0.5, 7.0),
        Command::SetSpeed { clip_id: "b".into(), speed: 2.0, ripple: true },
    ]);
    let (file, report) = export(&tl, "exact", ExportSettings::default());
    let got = decode_numbers(&file, 320, 180);
    let want: Vec<i64> =
        (0..60).map(|i| 30 + i).chain((0..60).map(|i| 150 + 2 * i)).chain((0..195).map(|i| 15 + i)).collect();
    assert_eq!(got.len(), want.len());
    let wrong: Vec<_> = got
        .iter()
        .zip(&want)
        .enumerate()
        .filter(|(i, (g, w))| {
            // At double speed two source frames are equally near an output frame.
            let tolerance = if (60..120).contains(i) { 1 } else { 0 };
            (*g - *w).abs() > tolerance
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:?}");
    let t = pts(&file);
    for (i, p) in t.iter().enumerate() {
        assert!((p - t[0] - i as f64 / 30.0).abs() < 0.002, "frame {i} at {p}");
    }
    assert_eq!(report.encoder.as_deref().map(|e| e.contains("264")), Some(true));
    assert_eq!(
        before,
        Sha256::digest(std::fs::read(&fixture().sources[&CODE].path).unwrap()),
        "source untouched"
    );
}

#[test]
fn single_frames_match_sequential_rendering() {
    let tl = timeline(&[add("a", 1.0, 3.0), add("b", 5.0, 9.0)]);
    let t = tools();
    let s = &fixture().sources;
    let mut seq = video::FrameRenderer::new(&t, &tl, s, 320, 180, (30, 1));
    for n in [0i64, 1, 59, 60, 61, 100] {
        let a = seq.frame(n).unwrap();
        let b = video::FrameRenderer::new(&t, &tl, s, 320, 180, (30, 1)).frame(n).unwrap();
        assert_eq!(a, b, "frame {n}");
        assert_eq!(frame_number(&a.data, 320, 180), if n < 60 { 30 + n } else { 90 + n });
    }
}

#[test]
fn transitions_blend_and_layers_stack() {
    let solid = |color: &str, start: f64, dur: f64| Command::AddClip {
        track_id: "tv".into(),
        mode: PlaceMode::Overwrite,
        clip: Box::new(Clip::new(Content::Solid { color: color.into() }, start, dur)),
    };
    let mut tl = timeline(&[solid("#ff0000", 0.0, 1.0), solid("#0000ff", 1.0, 1.0)]);
    tl.tracks[0].clips[1].transition_in = Some(Transition { kind: TransitionKind::Crossfade, duration: 0.5 });
    let t = tools();
    let s = HashMap::new();
    let mut r = video::FrameRenderer::new(&t, &tl, &s, 320, 180, (30, 1));
    let mut px = |n: i64| r.frame(n).unwrap().data[..3].to_vec();
    assert_eq!(px(10), [255, 0, 0]);
    let mid = px(36); // 0.2s into a 0.5s fade
    assert!((mid[0] as i32 - 153).abs() <= 1 && (mid[2] as i32 - 102).abs() <= 1, "{mid:?}");
    assert_eq!(px(50), [0, 0, 255]);

    tl.tracks[0].clips[1].transition_in = Some(Transition { kind: TransitionKind::WipeLeft, duration: 0.5 });
    let f = video::FrameRenderer::new(&t, &tl, &s, 320, 180, (30, 1)).frame(36).unwrap();
    assert_eq!(&f.data[..3], [255, 0, 0]);
    assert_eq!(&f.data[319 * 4..319 * 4 + 3], [0, 0, 255]);
}

#[test]
fn audio_gain_fades_and_placement() {
    let tl = timeline(&[
        Command::AddMedia {
            track_id: "ta".into(),
            media_id: TONE,
            start: Some(1.0),
            source_in: 0.0,
            source_out: Some(4.0),
            mode: PlaceMode::Overwrite,
            id: Some("t".into()),
            separate_audio: Some(false),
        },
        Command::UpdateClips {
            clip_ids: vec!["t".into()],
            patch: serde_json::from_str(r#"{"audio":{"volume_db":-6,"fade_out":1}}"#).unwrap(),
        },
    ]);
    let (file, _) = export(&tl, "levels", ExportSettings { container: Container::Wav, ..Default::default() });
    let source = level(&fixture().sources[&TONE].path, 1.0, 2.0);
    assert!(level(&file, 0.0, 0.95) < -80.0, "silence before the clip");
    let l = level(&file, 1.5, 2.5);
    assert!((l - (source - 6.0)).abs() < 0.3, "{l} vs {source}");
    assert!(level(&file, 4.8, 5.0) < l - 14.0, "faded out");
    let (loud, _) = export(
        &tl,
        "loudness",
        ExportSettings { container: Container::Flac, loudness_lufs: Some(-20.0), ..Default::default() },
    );
    let lufs = audio::measure_loudness(&tools(), &loud, "").unwrap();
    assert!((lufs + 20.0).abs() < 0.7, "{lufs}");
}

#[test]
fn every_offered_format_is_playable() {
    use Container::*;
    use VideoCodec::*;
    let tl = timeline(&[
        add("a", 0.0, 1.0),
        Command::AddCaptions {
            track_id: None,
            cues: vec![command::Cue { start: 0.1, end: 0.9, text: "Hallo".into(), words: vec![] }],
            style: None,
            y: None,
            replace: false,
        },
    ]);
    for (container, video_codec, name) in
        [(Mp4, H265, "hevc"), (Mkv, Av1, "av1"), (Webm, Vp9, "vp9"), (Mov, H264, "h264"), (Webm, Av1, "av1")]
    {
        let s = ExportSettings {
            container,
            video_codec,
            quality: Quality::Draft,
            resolution: Some(360),
            fps_num: Some(60),
            subtitles: SubtitleMode::Embed,
            ..Default::default()
        };
        let (file, _) = export(&tl, &format!("fmt-{container:?}-{name}"), s);
        let p = probe::probe(&tools(), &file).unwrap();
        assert_eq!(p.video_codec.as_deref(), Some(name));
        assert_eq!((p.info.width, p.info.height, p.fps, p.info.has_audio), (640, 360, 60.0, true));
        assert_eq!(p.color_matrix, "bt709");
        let streams = Cmd::new("ffprobe")
            .args(["-v", "error", "-show_entries", "stream=codec_type", "-of", "csv=p=0"])
            .arg(&file)
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&streams.stdout).contains("subtitle"), "{container:?}");
        assert_eq!(decode_numbers(&file, 640, 360).len(), 60, "{container:?} {name}");
    }
    for container in [Mp3, M4a, Ogg] {
        let (file, _) =
            export(&tl, &format!("audio-{container:?}"), ExportSettings { container, ..Default::default() });
        assert_eq!(probe::probe(&tools(), &file).unwrap().info.kind, MediaKind::Audio);
    }
    assert!(ExportSettings { container: Webm, video_codec: H264, ..Default::default() }.validate().is_err());
}

#[test]
fn cancelled_renders_resume_from_finished_chunks() {
    let f = fixture();
    let tl = timeline(&[add("a", 0.0, 12.0), add("b", 0.0, 12.0)]);
    let (out, work) = (f._dir.join("resume.mp4"), f._dir.join("resume-work"));
    let settings = ExportSettings::default();
    let t = tools();
    let req = RenderRequest {
        tools: &t,
        caps: caps(),
        timeline: &tl,
        sources: &f.sources,
        processed: &HashMap::new(),
        settings: &settings,
        work: &work,
        out: &out,
        parallel: 1,
    };
    let ctl = Ctl::default();
    let flag = ctl.cancel.clone();
    let stopping = Ctl {
        cancel: ctl.cancel.clone(),
        progress: Arc::new(move |p| {
            if p > 0.6 {
                flag.store(true, std::sync::atomic::Ordering::SeqCst)
            }
        }),
    };
    let err = render(&req, &stopping).unwrap_err();
    assert!(err.is::<Cancelled>(), "{err:#}");
    assert!(!out.exists());
    let report = render(&req, &Ctl::default()).unwrap();
    assert!(report.resumed_chunks >= 1);
    assert_eq!(decode_numbers(&out, 320, 180), (0..360).chain(0..360).collect::<Vec<i64>>());
}

#[test]
fn proxy_keeps_every_frame_in_place() {
    let f = fixture();
    let out = f._dir.join("proxy.mp4");
    derive::proxy(&tools(), &f.sources[&CODE], 90, &out, &Ctl::default()).unwrap();
    assert_eq!(decode_numbers(&out, 160, 90), (0..360).collect::<Vec<i64>>());
    let strip =
        derive::filmstrip(&tools(), &out, 160, 90, 12.0, &f._dir.join("strip.jpg"), &Ctl::default()).unwrap();
    assert_eq!((strip.count, strip.columns), (12, 12));
}

#[test]
fn analysis_finds_cuts_black_and_silence() {
    let f = fixture();
    let v = analyze::visual(&tools(), &f.scenes, 9.0, 25.0, &Ctl::default()).unwrap();
    let starts: Vec<f64> = v.scenes.iter().map(|s| (s.start * 10.0).round() / 10.0).collect();
    assert_eq!(starts, [0.0, 3.0, 7.0]);
    let black = v.issues.iter().find(|i| i.kind == "black").expect("black part");
    assert!((black.start - 7.0).abs() < 0.1);
    let (a, wave) = analyze::audio(&tools(), &f.speech, 10.0, &Ctl::default()).unwrap();
    assert_eq!(a.silences.len(), 2, "{:?}", a.silences);
    assert!((a.silences[0].start - 2.0).abs() < 0.1 && (a.silences[0].end - 3.5).abs() < 0.1);
    assert!((wave.len() as i64 - 500).abs() <= 2);
    let h = highlights::find(10.0, Some(&a), None, &[], 2, 2.0);
    assert!(h.iter().all(|h| h.end <= 2.8 || h.start >= 2.7), "{h:?}");
}

#[test]
fn repeated_sentences_are_detected() {
    let mut words = vec![];
    for (i, s) in [
        "Welkom bij deze nieuwe video over fietsen.",
        "Welkom bij deze nieuwe video over fietsen!",
        "Vandaag gaan we iets anders doen.",
    ]
    .iter()
    .enumerate()
    {
        for (j, w) in s.split(' ').enumerate() {
            let t = i as f64 * 5.0 + j as f64 * 0.4;
            words.push(Word { text: w.into(), start: t, end: t + 0.35 });
        }
    }
    let r = highlights::speech_repeats(&words);
    assert_eq!(r.len(), 1);
    assert_eq!((r[0].first.start, r[0].again.start), (0.0, 5.0));
}

#[test]
fn text_highlights_the_spoken_word() {
    let style = TextStyle { highlight_color: "#ffcc00".into(), outline_width: 0.0, ..Default::default() };
    let words: Vec<Word> = ["Een", "twee"]
        .iter()
        .enumerate()
        .map(|(i, w)| Word { text: w.to_string(), start: i as f64, end: i as f64 + 1.0 })
        .collect();
    let plain = text::render("Een twee", &style, &words, None, 1920, 1080, 1.0);
    let hot = text::render("Een twee", &style, &words, Some(1), 1920, 1080, 1.0);
    let yellow = |s: &cutline_media::compose::Sprite| {
        s.data.as_chunks::<4>().0.iter().filter(|p| p[3] > 200 && p[2] < 40).map(|_| 1).sum::<i32>()
    };
    assert_eq!((plain.w, plain.h), (hot.w, hot.h), "highlighting must not move the text");
    assert_eq!(yellow(&plain), 0);
    assert!(yellow(&hot) > 200);
}

#[test]
fn playlists_cannot_reach_other_files() {
    let p = fixture()._dir.join("evil.m3u8");
    std::fs::write(
        &p,
        format!("#EXTM3U\n#EXTINF:1,\n{}\n#EXT-X-ENDLIST\n", fixture().sources[&CODE].path.display()),
    )
    .unwrap();
    assert!(probe::probe(&tools(), &p).is_err());
}

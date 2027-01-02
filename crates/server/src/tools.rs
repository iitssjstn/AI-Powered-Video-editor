//! Editing tools. The AI agent, the quick actions in the interface and the public API all use
//! these. A tool can read analysis results and change the timeline through validated commands;
//! none can reach the file system, the network or a shell.

use crate::api::{Api, Empty, Scope};
use crate::auth::Auth;
use crate::error::{bad, Result};
use crate::media::{self, Media, Stage};
use crate::own;
use crate::projects::{self, Actor, EditRequest};
use crate::settings::{self, Profile, Purpose};
use crate::style::{self, Style};
use crate::tasks::{self, Done, Handle, Task};
use crate::{worker, App};
use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::Json;
use base64::{engine::general_purpose::STANDARD, Engine};
use cutline_ai::agent::{ToolOutput, Toolbox};
use cutline_ai::{Message, Part, ToolDef};
use cutline_core::captions;
use cutline_core::command::TimeRange;
use cutline_core::effects::Preset;
use cutline_core::taste::Shape;
use cutline_core::*;
use cutline_media::analyze::{AudioAnalysis, Repeat, Span, VisualAnalysis};
use cutline_media::render::ExportSettings;
use cutline_media::{audio, highlights, speech};
use schemars::{gen::SchemaSettings, JsonSchema};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Only suggest; the user picks what to apply.
    Assistant,
    /// Show a plan first and edit after approval.
    Assisted,
    /// Do everything and deliver a result to review.
    Autopilot,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Suggestion {
    pub label: String,
    pub commands: Vec<Command>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    /// What the result will be, in one or two sentences.
    pub summary: String,
    pub steps: Vec<PlanStep>,
    /// Expected length of the result in seconds.
    pub expected_seconds: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanStep {
    pub title: String,
    pub detail: String,
}

pub struct Ctx {
    pub h: Handle,
    pub project: String,
    pub mode: Option<Mode>,
    pub approved: bool,
    /// Working copy in assistant mode; the real project is not touched.
    pub draft: Option<Mutex<Timeline>>,
    pub suggestions: Mutex<Vec<Suggestion>>,
    pub plan: Mutex<Option<Plan>>,
    /// Projects made by this task, such as shorts.
    pub created: Mutex<Vec<Value>>,
    pub exports: Mutex<Vec<String>>,
    pub text_allowed: bool,
    /// How much transcript fits in the first message.
    pub transcript_chars: usize,
    pub frames_allowed: bool,
    /// What this user likes; decides everything that is not asked for.
    pub style: Style,
    /// What the user asked for, in small letters. Empty when a tool is used directly.
    pub instruction: String,
}

type Out = Result<ToolOutput>;

fn say(text: impl Into<String>) -> Out {
    Ok(ToolOutput { text: text.into(), ..Default::default() })
}

/// 75 -> 1:15
fn clock(v: f64) -> String {
    let s = v.round().max(0.0) as u64;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

fn t(v: f64) -> String {
    format!("{v:.2}")
}

// --- inputs ------------------------------------------------------------------------------------

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct NoInput {}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct AnalyzeIn {
    /// Omit for all media in the project.
    media_ids: Option<Vec<String>>,
    /// Omit for all local analyses.
    stages: Option<Vec<Stage>>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MediaRange {
    media_id: String,
    start: Option<f64>,
    end: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MediaIn {
    media_id: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SearchIn {
    query: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct HighlightsIn {
    media_id: String,
    count: usize,
    /// Length of each moment in seconds.
    seconds: f64,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SourceFramesIn {
    media_id: String,
    /// Source seconds, at most 8.
    times: Vec<f64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct TimelineFramesIn {
    /// Timeline seconds, at most 8.
    times: Vec<f64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct TimelineIn {
    start: Option<f64>,
    end: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct EditIn {
    /// Short description for the version history, in the user's language.
    label: String,
    /// Commands as described for this tool.
    commands: Vec<Value>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Segment {
    media_id: String,
    start: f64,
    end: f64,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MontageIn {
    /// Source parts in the order they should appear. Edges move a little so that words stay
    /// whole, and parts that practically follow each other become one.
    segments: Vec<Segment>,
    /// Use the times exactly as given.
    #[serde(default)]
    exact: bool,
    /// Transition between segments; omit for hard cuts.
    transition: Option<Transition>,
    /// Clear the timeline first (default) or append to the main track.
    #[serde(default = "yes")]
    replace: bool,
}
fn yes() -> bool {
    true
}

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct EffectIn {
    effect: Preset,
    /// 0-1, default 0.5.
    strength: Option<f64>,
    /// When given, start and end are times in this source, as in its transcript. Otherwise they
    /// are times on the timeline.
    media_id: Option<String>,
    /// Leave start and end out for the whole video. Short effects such as glitch, shake and
    /// flash work best for 0.3-1 second, punch_in for 1-2 seconds.
    start: Option<f64>,
    end: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct EffectsIn {
    effects: Vec<EffectIn>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct AutoEffectsIn {
    /// subtle, dynamic or wild.
    style: String,
}
impl Default for AutoEffectsIn {
    fn default() -> Self {
        Self { style: "dynamic".into() }
    }
}

/// A whole edit in one go.
#[derive(Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct VideoIn {
    /// Choose this first: the part the video closes with, such as a goodbye, conclusion, result or
    /// the last strong moment with its reaction. It is placed after the segments.
    ending: Option<Segment>,
    /// Source parts in the wanted order, leading up to the ending. Omit to continue with the
    /// current timeline. One good passage is one segment: only start a new one where something is
    /// left out.
    segments: Option<Vec<Segment>>,
    /// Transition between segments; omit for hard cuts.
    transition: Option<Transition>,
    /// Cut out pauses.
    remove_silences: bool,
    /// Shortest pause to remove. Leave out unless asked: it follows the user's style, normally 0.8.
    silence_seconds: Option<f64>,
    /// Remove sentences that are said again right after.
    remove_repeats: bool,
    /// Punch in on every other clip.
    zoom: bool,
    /// Less noise, clearer speech, even loudness.
    enhance_audio: bool,
    /// New canvas size, for example 1080 and 1920 for vertical. Faces stay in view.
    width: Option<u32>,
    height: Option<u32>,
    /// Looks, effects and movements at chosen moments, or for the whole video.
    effects: Vec<EffectIn>,
    /// subtle, dynamic or wild: place effects and transitions automatically on loud moments and
    /// cuts. Omit for none.
    auto_effects: Option<String>,
    /// clean, bold or karaoke. Omit for none.
    captions: Option<String>,
    /// Wanted length in seconds. A guideline: a good ending matters more.
    target_seconds: Option<f64>,
}

#[derive(Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct SilenceIn {
    /// Shortest pause to remove. Follows the user's style when left out, normally 0.8.
    min_seconds: Option<f64>,
    /// Quiet time to keep on each side of a cut. Follows the user's style when left out, normally
    /// 0.25 after speech and 0.15 before it.
    padding: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct CaptionsIn {
    /// clean, bold or karaoke (highlights the spoken word).
    style: String,
}
impl Default for CaptionsIn {
    fn default() -> Self {
        Self { style: "clean".into() }
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ReframeIn {
    width: u32,
    height: u32,
    /// Keep the most prominent face in view.
    #[serde(default = "yes")]
    follow_faces: bool,
}

#[derive(Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct EnhanceIn {
    /// Noise reduction 0-1.
    denoise: f64,
    voice_enhance: bool,
    normalize: bool,
    /// Omit for all clips with speech.
    clip_ids: Option<Vec<String>>,
}
impl Default for EnhanceIn {
    fn default() -> Self {
        Self { denoise: 0.5, voice_enhance: true, normalize: true, clip_ids: None }
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct DuckIn {
    /// Audio track that holds the music.
    track_id: String,
    /// How much quieter during speech, in dB.
    #[serde(default = "twelve")]
    reduction_db: f64,
}
fn twelve() -> f64 {
    12.0
}

#[derive(Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct ZoomIn {
    /// Extra zoom on every other clip, 0.05-0.5. Follows the user's style when left out.
    strength: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ShortIn {
    title: String,
    segments: Vec<Segment>,
    #[serde(default = "w1080")]
    width: u32,
    #[serde(default = "h1920")]
    height: u32,
    /// none, clean, bold or karaoke. Follows the user's style when left out, normally karaoke.
    captions: Option<String>,
    #[serde(default = "yes")]
    follow_faces: bool,
}
fn w1080() -> u32 {
    1080
}
fn h1920() -> u32 {
    1920
}

#[derive(Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct MakeShortsIn {
    count: usize,
    seconds: f64,
    /// none, clean, bold or karaoke. Follows the user's style when left out, normally karaoke.
    captions: Option<String>,
}
impl Default for MakeShortsIn {
    fn default() -> Self {
        Self { count: 3, seconds: 30.0, captions: None }
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct AutoHighlightsIn {
    /// Length of the whole video.
    target_seconds: f64,
    /// Length of each moment.
    moment_seconds: f64,
}
impl Default for AutoHighlightsIn {
    fn default() -> Self {
        Self { target_seconds: 180.0, moment_seconds: 15.0 }
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[derive(Default)]
struct CheckIn {
    /// Wanted length, to compare with.
    target_seconds: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RememberIn {
    /// One short, general sentence in the user's language, such as "Begin altijd met een grap".
    rule: String,
    /// Number of the rule in <style> that this one replaces.
    replaces: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ExportIn {
    #[serde(default)]
    settings: ExportSettings,
}

const COMMANDS: &str = r##"Change the timeline with a batch of commands; all succeed or none. Times are timeline seconds. Each command is an object with "type" and these fields (? = optional):
add_track{kind:video|audio|subtitle,name?,index?,id?} remove_track{track_id} update_track{track_id,name?,muted?,solo?,hidden?,locked?,volume_db?,pan?} move_track{track_id,index}
add_media{track_id,media_id,start?,source_in,source_out?,mode?:overwrite|insert,id?} (on a video track the sound becomes a linked clip on an audio track; linked clips are cut, moved and removed together)
add_clip{track_id,clip:{start,duration,content:{type:"text",text,style?}|{type:"solid",color},transform?,effects?},mode?}
remove_clips{clip_ids,ripple?} move_clip{clip_id,track_id?,start,mode?} trim_clip{clip_id,start?,end?,ripple?} split{time,clip_ids?} merge_clips{clip_ids} set_speed{clip_id,speed,ripple?}
delete_ranges{ranges:[{start,end}],ripple?,track_ids?} (cuts all tracks in sync)
update_clips{clip_ids,patch:{name?,transform?:{x,y,scale,rotation,opacity,fit:contain|cover,flip_h,crop_left,crop_top,crop_right,crop_bottom},color?:{exposure,brightness,contrast,saturation,temperature,tint,shadows,highlights} (all -1..1),effects?:{blur (0-60),fade_in,fade_out,vignette,flash,glitch,shake,rgb_split,pixelate,grain,sharpen,scanlines,sepia,invert,posterize,mirror (0-1),blur_background:bool,chroma_key:{color,tolerance,softness}},audio?:{muted,volume_db,pan,fade_in,fade_out,processing:{denoise,voice_enhance,normalize}},text?,style?:{font:Inter|Montserrat|Anton|"Bebas Neue",size,weight,italic,uppercase,align,color,highlight_color,outline_color,outline_width,box_color,shadow,max_width,animation:none|fade|pop|bounce|zoom|slide_up|slide_left}}}
set_keyframes{clip_id,property:x|y|scale|rotation|opacity|volume_db|pan|any effect above|exposure|brightness|contrast|saturation|temperature,keyframes:[{time (from clip start),value,easing?:linear|hold|ease_in|ease_out|ease_in_out}]}
apply_effect{effect,strength?,clip_ids?,start?,end?} (see add_effects for the names; without clip_ids all pictures, with start and end only that moment)
set_transition{clip_id,transition:{kind:crossfade|dip|flash|blur|zoom|spin|glitch|whip|wipe_left|wipe_right|slide_left|slide_right|slide_up|slide_down,duration}|null} (at the start of the clip)
set_link{clip_ids,linked:bool} detach_audio{clip_id,track_id?} set_settings{width?,height?,fps_num?,fps_den?,background?,master_volume_db?} add_marker{time,label,color?} remove_marker{marker_id} add_captions{cues:[{start,end,text}],track_id?,style?,y?,replace?}"##;

struct Spec {
    name: &'static str,
    description: &'static str,
    schema: fn() -> Value,
    edits: bool,
}

fn schema<T: JsonSchema>() -> Value {
    let mut s = SchemaSettings::draft07();
    s.inline_subschemas = true;
    s.meta_schema = None;
    let mut v = json!(s.into_generator().into_root_schema_for::<T>());
    if let Some(o) = v.as_object_mut() {
        o.remove("title");
        o.entry("properties").or_insert(json!({}));
    }
    v
}

/// Our own editor. Another AI does not get to use it: it is there instead of one.
const OWN: &str = "clean_recording";
/// One at a time: two would not fit on most graphics cards.
static OWN_BUSY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const SPECS: [Spec; 28] = [
    Spec { name: "list_media", description: "Media in this project with duration, size, available analyses and problems.", schema: schema::<NoInput>, edits: false },
    Spec { name: "analyze_media", description: "Run analysis that is still missing and wait for it. Results are cached. Stages descriptions and moments use a language model and cost tokens.", schema: schema::<AnalyzeIn>, edits: false },
    Spec { name: "get_analysis", description: "Scenes, silences, people, objects, speakers, repeats, descriptions and important moments of one source, summarised.", schema: schema::<MediaIn>, edits: false },
    Spec { name: "get_transcript", description: "What is said in a source, with source times in seconds.", schema: schema::<MediaRange>, edits: false },
    Spec { name: "search_transcript", description: "Find where words are said in any source.", schema: schema::<SearchIn>, edits: false },
    Spec { name: "find_highlights", description: "Best moments of a source by loudness, movement, speech and reactions. Edges fall in pauses.", schema: schema::<HighlightsIn>, edits: false },
    Spec { name: "view_source_frames", description: "Look at frames of a source.", schema: schema::<SourceFramesIn>, edits: false },
    Spec { name: "view_timeline_frames", description: "Look at the edited result exactly as it will be exported.", schema: schema::<TimelineFramesIn>, edits: false },
    Spec { name: "get_timeline", description: "Current tracks and clips with their ids.", schema: schema::<TimelineIn>, edits: false },
    Spec { name: "check_result", description: "Check the edit: length, gaps, very short clips, captions, dark frames and loudness. Use before finishing.", schema: schema::<CheckIn>, edits: false },
    Spec {
        name: "edit_video",
        description: "Carry out a whole edit in one call: choose the ending and the parts that lead to it, remove silences and repeats, zoom, sound, format and captions, in the right order, and check the result. Prefer this over separate calls. Steps that are impossible are skipped and reported.",
        schema: schema::<VideoIn>,
        edits: true,
    },
    Spec { name: "edit_timeline", description: COMMANDS, schema: schema::<EditIn>, edits: true },
    Spec { name: "build_montage", description: "Assemble source parts on the main video track in the given order.", schema: schema::<MontageIn>, edits: true },
    Spec { name: "remove_silences", description: "Cut pauses out of the whole timeline.", schema: schema::<SilenceIn>, edits: true },
    Spec { name: OWN, description: "Cutline's own model cleans up the recording: failed takes, false starts, repeats, talk that is not for the viewer and useless silence. Runs on this computer.", schema: schema::<NoInput>, edits: true },
    Spec { name: "remove_repeats", description: "Remove sentences that are said again right after (retakes); the last take stays.", schema: schema::<NoInput>, edits: true },
    Spec { name: "add_captions", description: "Replace the captions with new ones from the transcript that follow the current edit. Do this after cutting.", schema: schema::<CaptionsIn>, edits: true },
    Spec { name: "reframe", description: "Change the canvas size and fill it with the picture, optionally following faces.", schema: schema::<ReframeIn>, edits: true },
    Spec { name: "enhance_audio", description: "Reduce background noise, improve speech and even out loudness.", schema: schema::<EnhanceIn>, edits: true },
    Spec { name: "duck_music", description: "Lower the music on a track while someone speaks.", schema: schema::<DuckIn>, edits: true },
    Spec { name: "auto_zoom", description: "Punch in on every other clip for more pace, centred on a face when known.", schema: schema::<ZoomIn>, edits: true },
    Spec {
        name: "add_effects",
        description: "Add looks (film, warm, cool, vivid, faded, black_white, sepia, vhs, dream, horror, poster), effects (glitch, shake, flash, rgb_split, pixelate, grain, blur, sharpen, vignette, invert, mirror, blur_background, green_screen) and movements (zoom_in, zoom_out, punch_in, pan_left, pan_right, spin), for a moment or the whole video. none removes them.",
        schema: schema::<EffectsIn>,
        edits: true,
    },
    Spec {
        name: "auto_effects",
        description: "Place effects and transitions automatically on loud moments and cuts.",
        schema: schema::<AutoEffectsIn>,
        edits: true,
    },
    Spec { name: "create_short", description: "Make a separate project, such as a vertical video, from source parts. The current timeline stays as it is.", schema: schema::<ShortIn>, edits: true },
    Spec { name: "make_shorts", description: "Automatically make several vertical videos from the best moments, each as a separate project.", schema: schema::<MakeShortsIn>, edits: true },
    Spec { name: "auto_highlights", description: "Automatically replace the timeline with the best moments in chronological order.", schema: schema::<AutoHighlightsIn>, edits: true },
    Spec { name: "remember", description: "Save what this user always or never wants, for all next videos. Only for lasting wishes, never for this video alone. Call it together with your other tools.", schema: schema::<RememberIn>, edits: false },
    Spec { name: "start_export", description: "Export the project in the background. Only when the user asked for a file.", schema: schema::<ExportIn>, edits: true },
];

impl Toolbox for Ctx {
    fn definitions(&self) -> Vec<ToolDef> {
        let mut out: Vec<ToolDef> = SPECS
            .iter()
            .filter(|s| s.name != OWN && !(s.name == "start_export" && self.mode != Some(Mode::Autopilot)))
            .map(|s| ToolDef { name: s.name.into(), description: s.description.into(), schema: (s.schema)() })
            .collect();
        if self.mode == Some(Mode::Assisted) {
            out.push(ToolDef {
                name: "propose_plan".into(),
                description:
                    "Show the montage plan to the user and wait for approval. Required before the first edit."
                        .into(),
                schema: schema::<Plan>(),
            });
        }
        out
    }

    async fn call(&self, name: &str, input: Value) -> ToolOutput {
        let result = self.dispatch(name, input.clone()).await;
        let ok = matches!(&result, Ok(o) if !o.is_error);
        self.h
            .app
            .audit(&self.h.task.user_id, Some(&self.project), Some(&self.h.task.id), name, &input, ok)
            .await;
        result.unwrap_or_else(|e| {
            if let crate::error::Error::Internal(e) = &e {
                tracing::warn!("tool {name}: {e:#}");
            }
            ToolOutput { text: format!("Fout: {e}"), is_error: true, ..Default::default() }
        })
    }
}

/// Tells the model why a step was left out, and what to do when the user does want it this time.
fn against(step: &str, tool: &str) -> String {
    format!("Overgeslagen ({step}): volgens de stijl van de gebruiker niet. Vraagt de opdracht er wel om, gebruik dan {tool}.")
}

fn parse<T: DeserializeOwned>(v: Value) -> Result<T> {
    let v = if v.is_null() { json!({}) } else { v };
    serde_json::from_value(v).map_err(|e| bad(format!("ongeldige invoer: {e}")))
}

impl Ctx {
    pub fn new(h: Handle, project: String, mode: Option<Mode>) -> Self {
        Self {
            h,
            project,
            mode,
            approved: mode != Some(Mode::Assisted),
            draft: None,
            suggestions: Default::default(),
            plan: Default::default(),
            created: Default::default(),
            exports: Default::default(),
            text_allowed: true,
            transcript_chars: 90_000,
            frames_allowed: true,
            style: Style::default(),
            instruction: String::new(),
        }
    }

    fn app(&self) -> &App {
        &self.h.app
    }
    fn user(&self) -> &str {
        &self.h.task.user_id
    }

    pub async fn dispatch(&self, name: &str, input: Value) -> Out {
        if name == "propose_plan" && self.mode == Some(Mode::Assisted) {
            let p: Plan = parse(input)?;
            if self.approved {
                return Err(bad("het plan is al goedgekeurd; voer het uit"));
            }
            if p.steps.is_empty() {
                return Err(bad("het plan heeft minstens één stap nodig"));
            }
            *self.plan.lock().unwrap() = Some(p);
            return Ok(ToolOutput {
                text: "The plan is shown to the user.".into(),
                pause: true,
                ..Default::default()
            });
        }
        let spec =
            SPECS.iter().find(|s| s.name == name).ok_or_else(|| bad(format!("onbekende tool '{name}'")))?;
        if spec.edits && !self.approved {
            return Err(bad("de gebruiker heeft nog geen plan goedgekeurd; roep eerst propose_plan aan"));
        }
        match name {
            "list_media" => self.list_media().await,
            "analyze_media" => self.analyze(parse(input)?).await,
            "get_analysis" => self.get_analysis(parse(input)?).await,
            "get_transcript" => self.get_transcript(parse(input)?).await,
            "search_transcript" => self.search(parse(input)?).await,
            "find_highlights" => self.find_highlights(parse(input)?).await,
            "view_source_frames" => self.view_source(parse(input)?).await,
            "view_timeline_frames" => self.view_timeline(parse(input)?).await,
            "get_timeline" => {
                let i: TimelineIn = parse(input)?;
                let tl = self.timeline().await?;
                say(self.describe(&tl, i.start.unwrap_or(0.0), i.end.unwrap_or(f64::MAX)).await?)
            }
            "check_result" => self.check(parse(input)?).await,
            "edit_timeline" => {
                let i: EditIn = parse(input)?;
                let mut commands = vec![];
                for (n, c) in i.commands.into_iter().enumerate() {
                    commands.push(
                        serde_json::from_value(c).map_err(|e| bad(format!("opdracht {}: {e}", n + 1)))?,
                    );
                }
                let mut out = self.apply(&i.label, commands).await?;
                // Saves the model a separate look at the timeline.
                let tl = self.timeline().await?;
                if tl.clips().count() <= 60 {
                    out.text = format!("{}\n{}", out.text, self.describe(&tl, 0.0, f64::MAX).await?);
                }
                Ok(out)
            }
            "edit_video" => self.edit_video(parse(input)?).await,
            "build_montage" => self.montage(parse(input)?).await,
            "remove_silences" => self.remove_silences(parse(input)?).await,
            OWN => self.clean_recording().await,
            "remove_repeats" => self.remove_repeats().await,
            "add_captions" => self.captions(parse(input)?).await,
            "reframe" => self.reframe(parse(input)?).await,
            "enhance_audio" => self.enhance(parse(input)?).await,
            "duck_music" => self.duck(parse(input)?).await,
            "auto_zoom" => self.zoom(parse(input)?).await,
            "add_effects" => {
                let i: EffectsIn = parse(input)?;
                self.effects(i.effects).await
            }
            "auto_effects" => self.auto_effects(parse(input)?).await,
            "create_short" => self.short(parse(input)?).await,
            "make_shorts" => self.make_shorts(parse(input)?).await,
            "auto_highlights" => self.auto_highlights(parse(input)?).await,
            "remember" => {
                let i: RememberIn = parse(input)?;
                let text = style::remember(self.app(), self.user(), &self.style, &i.rule, i.replaces).await?;
                say(format!("Onthouden: {text}"))
            }
            "start_export" => {
                let i: ExportIn = parse(input)?;
                let t = tasks::start_render(self.app(), self.user(), &self.project, i.settings).await?;
                self.exports.lock().unwrap().push(t.id);
                say("De export is gestart en verschijnt in de lijst met exports zodra hij klaar is.")
            }
            _ => Err(bad("onbekende tool")),
        }
    }

    pub async fn timeline(&self) -> Result<Timeline> {
        if let Some(d) = &self.draft {
            return Ok(d.lock().unwrap().clone());
        }
        Ok(projects::load(self.app(), self.user(), &self.project).await?.timeline)
    }

    async fn apply(&self, label: &str, commands: Vec<Command>) -> Out {
        let before = self.timeline().await?.duration();
        if let Some(d) = &self.draft {
            let catalog = projects::catalog(self.app(), &self.project).await?;
            let mut tl = d.lock().unwrap();
            *tl = apply_all(&tl, &commands, &catalog)?;
            self.suggestions.lock().unwrap().push(Suggestion { label: label.into(), commands });
        } else {
            let e = EditRequest { commands, base_revision: None, label: Some(label.into()) };
            let p = projects::edit(self.app(), self.user(), &self.project, Actor::Ai, e).await?;
            self.sign(p.revision).await?;
        }
        let tl = self.timeline().await?;
        let clips = tl.clips().count();
        say(format!(
            "{label}. De tijdlijn is nu {} s lang met {clips} clips (was {} s).",
            t(tl.duration()),
            t(before)
        ))
    }

    /// Notes who made a version and with which habits, so what the user does with it teaches
    /// something.
    async fn sign(&self, revision: i64) -> Result<()> {
        projects::sign(self.app(), revision, &self.h.task.id, &self.style.taste).await
    }

    async fn media(&self) -> Result<Vec<Media>> {
        media::of_project(self.app(), &self.project).await
    }
    async fn medium(&self, id: &str) -> Result<Media> {
        self.media()
            .await?
            .into_iter()
            .find(|m| m.id == id)
            .ok_or_else(|| bad(format!("bestand '{id}' hoort niet bij dit project")))
    }
    async fn analysis<T: DeserializeOwned>(&self, id: &str, kind: &str) -> Result<Option<T>> {
        media::analysis(self.app(), id, kind).await
    }

    /// Runs missing stages. Used by tools that depend on them.
    async fn ensure(&self, ids: Vec<String>, stages: Vec<Stage>) -> Result<Value> {
        let r = media::AnalyzeRequest {
            media_ids: ids,
            stages: Some(stages),
            language: None,
            speakers: None,
            force: false,
        };
        Ok(tasks::analyze_all(&self.h, &r).await?)
    }

    // --- looking -------------------------------------------------------------------------------

    async fn list_media(&self) -> Out {
        let mut out = String::new();
        for m in self.media().await? {
            let i = &m.probe.info;
            let kinds: Vec<String> = sqlx::query_scalar("SELECT kind FROM analyses WHERE media_id = ?")
                .bind(&m.id)
                .fetch_all(&self.app().db)
                .await?;
            out += &format!(
                "{} \"{}\" {:?} {} s {}x{} {:.2} fps sound:{} status:{} analysed:[{}]\n",
                m.id,
                m.name,
                i.kind,
                t(i.duration),
                i.width,
                i.height,
                m.probe.fps,
                i.has_audio,
                m.status,
                kinds.join(",")
            );
        }
        say(if out.is_empty() { "The project has no media.".into() } else { out })
    }

    async fn analyze(&self, i: AnalyzeIn) -> Out {
        let all: Vec<String> = self.media().await?.into_iter().map(|m| m.id).collect();
        let ids = i.media_ids.unwrap_or_else(|| all.clone());
        if let Some(x) = ids.iter().find(|x| !all.contains(x)) {
            return Err(bad(format!("bestand '{x}' hoort niet bij dit project")));
        }
        let stages = i
            .stages
            .unwrap_or_else(|| vec![Stage::Visual, Stage::Transcript, Stage::Detect, Stage::Speakers]);
        say(self.ensure(ids, stages).await?.to_string())
    }

    async fn get_analysis(&self, i: MediaIn) -> Out {
        let m = self.medium(&i.media_id).await?;
        let mut out = String::new();
        if let Some(a) = self.analysis::<AudioAnalysis>(&m.id, "audio").await? {
            let total: f64 = a.silences.iter().map(|s| s.end - s.start).sum();
            out += &format!(
                "Sound: {} LUFS, noise floor {} dB, {} silences ({} s in total), {} loud peaks at {}\n",
                a.integrated_lufs.map_or("?".into(), |l| format!("{l:.1}")),
                a.noise_floor_db,
                a.silences.len(),
                t(total),
                a.peaks.len(),
                a.peaks.iter().take(40).map(|p| t(p.time)).collect::<Vec<_>>().join(" ")
            );
        }
        if let Some(v) = self.analysis::<VisualAnalysis>(&m.id, "visual").await? {
            out += &format!(
                "Scenes ({}): {}\n",
                v.scenes.len(),
                v.scenes
                    .iter()
                    .take(150)
                    .map(|s| format!("{}-{} motion {:.3}", t(s.start), t(s.end), s.motion))
                    .collect::<Vec<_>>()
                    .join("; ")
            );
            for p in v.issues.iter().take(60) {
                out += &format!("Problem: {} {}-{}\n", p.kind, t(p.start), t(p.end));
            }
            for r in v.repeats.iter().take(30) {
                out += &format!("Similar shot: {} and {}\n", t(r.first.start), t(r.again.start));
            }
        }
        if let Some(d) = self.analysis::<Value>(&m.id, "detect").await? {
            let faces = d["faces"].as_array().map_or(&[][..], |v| v);
            let mut labels: HashMap<String, (usize, f64)> = HashMap::new();
            for o in d["objects"].as_array().into_iter().flatten() {
                let time = o["time"].as_f64().unwrap_or(0.0);
                for x in o["objects"].as_array().into_iter().flatten() {
                    labels.entry(x["label"].as_str().unwrap_or("?").into()).or_insert((0, time)).0 += 1;
                }
            }
            let mut l: Vec<_> = labels.into_iter().collect();
            l.sort_by_key(|x| std::cmp::Reverse(x.1 .0));
            out += &format!(
                "Faces in {} sampled frames. Objects: {}\n",
                faces.len(),
                l.iter()
                    .take(20)
                    .map(|(k, (n, at))| format!("{k} ×{n} (first {})", t(*at)))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        if let Some(s) = self.analysis::<Value>(&m.id, "speakers").await? {
            out += &format!(
                "Speakers: {}. Turns: {}\n",
                s["speakers"],
                s["turns"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(80)
                    .map(|x| format!(
                        "S{} {:.1}-{:.1}",
                        x["speaker"],
                        x["start"].as_f64().unwrap_or(0.0),
                        x["end"].as_f64().unwrap_or(0.0)
                    ))
                    .collect::<Vec<_>>()
                    .join("; ")
            );
        }
        if self.text_allowed {
            for r in self
                .analysis::<Vec<Repeat>>(&m.id, "speech_repeats")
                .await?
                .unwrap_or_default()
                .iter()
                .take(30)
            {
                out += &format!(
                    "Sentence at {}-{} is said again at {}-{}\n",
                    t(r.first.start),
                    t(r.first.end),
                    t(r.again.start),
                    t(r.again.end)
                );
            }
            for (kind, title) in [("moments", "Important moment"), ("descriptions", "Picture")] {
                for x in self.analysis::<Vec<Value>>(&m.id, kind).await?.unwrap_or_default().iter().take(80) {
                    let text = x["title"].as_str().or(x["text"].as_str()).unwrap_or("");
                    out += &format!(
                        "{title} {:.1}-{:.1}: {text} {}\n",
                        x["start"].as_f64().unwrap_or(0.0),
                        x["end"].as_f64().unwrap_or(0.0),
                        x["reason"].as_str().unwrap_or("")
                    );
                }
            }
        }
        say(if out.is_empty() { "Nothing analysed yet; call analyze_media.".into() } else { out })
    }

    fn check_text(&self) -> Result<()> {
        if self.text_allowed {
            Ok(())
        } else {
            Err(bad("de gebruiker staat niet toe dat transcripts naar deze AI-provider gaan"))
        }
    }

    async fn get_transcript(&self, i: MediaRange) -> Out {
        self.check_text()?;
        let m = self.medium(&i.media_id).await?;
        let (a, b) = (i.start.unwrap_or(0.0), i.end.unwrap_or(f64::MAX));
        let words: Vec<Word> =
            media::words(self.app(), &m.id).await?.into_iter().filter(|w| w.end > a && w.start < b).collect();
        if words.is_empty() {
            return say("No speech here, or the source has not been transcribed yet (analyze_media with stage transcript).");
        }
        let speakers = self.analysis::<Value>(&m.id, "speakers").await?;
        let mut text = String::new();
        for l in transcript_lines(&words, speakers.as_ref()) {
            if text.len() > 40_000 {
                text += "... continues; request again with start = the last time above";
                break;
            }
            text += &l;
            text.push('\n');
        }
        say(text)
    }

    async fn search(&self, i: SearchIn) -> Out {
        self.check_text()?;
        let clean = |s: &str| s.to_lowercase().replace(|c: char| !c.is_alphanumeric() && c != ' ', "");
        let q = clean(&i.query);
        let q: Vec<&str> = q.split_whitespace().collect();
        if q.is_empty() {
            return Err(bad("geef woorden op om te zoeken"));
        }
        let mut out = vec![];
        for m in self.media().await? {
            let words = media::words(self.app(), &m.id).await?;
            let norm: Vec<String> = words.iter().map(|w| clean(&w.text)).collect();
            for (n, w) in norm.windows(q.len()).enumerate() {
                if w.iter().zip(&q).all(|(a, b)| a.contains(b)) && out.len() < 60 {
                    let (a, b) = (n.saturating_sub(8), (n + q.len() + 8).min(words.len()));
                    let context: Vec<&str> = words[a..b].iter().map(|w| w.text.as_str()).collect();
                    out.push(format!(
                        "{} {}-{}: {}",
                        m.id,
                        t(words[n].start),
                        t(words[n + q.len() - 1].end),
                        context.join(" ")
                    ));
                }
            }
        }
        say(if out.is_empty() { "Not found.".into() } else { out.join("\n") })
    }

    async fn best(&self, m: &Media, count: usize, seconds: f64) -> Result<Vec<highlights::Highlight>> {
        let audio = self.analysis::<AudioAnalysis>(&m.id, "audio").await?;
        let visual = self.analysis::<VisualAnalysis>(&m.id, "visual").await?;
        let words = media::words(self.app(), &m.id).await?;
        Ok(highlights::find(
            m.probe.info.duration,
            audio.as_ref(),
            visual.as_ref(),
            &words,
            count.clamp(1, 100),
            seconds,
        ))
    }

    async fn find_highlights(&self, i: HighlightsIn) -> Out {
        let m = self.medium(&i.media_id).await?;
        self.ensure(vec![m.id.clone()], vec![Stage::Visual]).await?;
        let mut list = self.best(&m, i.count, i.seconds).await?;
        if !self.text_allowed {
            list.iter_mut().for_each(|h| h.transcript.clear());
        }
        say(serde_json::to_string(&list)?)
    }

    /// Hands frames to the agent, or to a separate image model that answers in text.
    async fn show(&self, images: Vec<String>, times: &[f64]) -> Out {
        let list = times.iter().map(|v| t(*v)).collect::<Vec<_>>().join(", ");
        let chosen =
            settings::load(self.app(), self.user()).await?.models.contains_key(&Purpose::ImageRecognition);
        if chosen {
            if let Some(ai) =
                settings::model(self.app(), self.user(), Purpose::ImageRecognition, false).await?
            {
                if !(ai.local || ai.privacy.frames) {
                    return Err(bad(
                        "de gebruiker staat niet toe dat beelden naar de provider van het beeldmodel gaan",
                    ));
                }
                let mut parts = vec![Part::Text { text: format!("Describe each of these video frames (times: {list}) in one or two sentences: people, action, framing, text on screen and visible problems.") }];
                parts.extend(images.into_iter().map(|data| Part::Image { data }));
                let req = cutline_ai::Request {
                    messages: vec![Message::User { parts }],
                    max_tokens: 4000,
                    ..Default::default()
                };
                let r = ai.client.chat(&req).await.map_err(|e| bad(e.to_string()))?;
                settings::record_usage(self.app(), self.user(), Some(&self.h.task.id), &ai, &r.usage).await;
                return say(r.text);
            }
        }
        if !self.frames_allowed {
            return Err(bad("de gebruiker staat niet toe dat beelden naar deze AI-provider gaan"));
        }
        Ok(ToolOutput { text: format!("Frames at {list}"), images, ..Default::default() })
    }

    async fn view_source(&self, i: SourceFramesIn) -> Out {
        let m = self.medium(&i.media_id).await?;
        if i.times.is_empty() || i.times.len() > 8 {
            return Err(bad("geef 1 tot 8 tijdstippen op"));
        }
        let images = tasks::stills(&self.h, &m, i.times.clone(), 768).await?;
        self.show(images, &i.times).await
    }

    async fn frames(&self, times: &[f64], height: u32) -> Result<Vec<cutline_media::compose::Sprite>> {
        let tl = self.timeline().await?;
        let mut out = vec![];
        for x in times {
            out.push(projects::render_frame(self.app(), &self.project, tl.clone(), *x, Some(height)).await?);
        }
        Ok(out)
    }

    async fn view_timeline(&self, i: TimelineFramesIn) -> Out {
        if i.times.is_empty() || i.times.len() > 8 {
            return Err(bad("geef 1 tot 8 tijdstippen op"));
        }
        let images = self.frames(&i.times, 480).await?.iter().map(jpeg).collect::<Result<_>>()?;
        self.show(images, &i.times).await
    }

    pub async fn describe(&self, tl: &Timeline, from: f64, to: f64) -> Result<String> {
        let names: HashMap<Uuid, String> =
            self.media().await?.into_iter().map(|m| (m.uuid(), m.name)).collect();
        let s = &tl.settings;
        let mut out =
            format!("Canvas {}x{} at {:.3} fps, length {} s\n", s.width, s.height, s.fps(), t(tl.duration()));
        let mut shown = 0;
        let partner = |c: &Clip| {
            tl.clips()
                .find(|(_, x)| x.link.is_some() && x.link == c.link && x.id != c.id)
                .map(|(_, x)| x.id.clone())
        };
        for track in &tl.tracks {
            out += &format!(
                "Track {} \"{}\" {:?}{}{}{} volume {} dB, {} clips\n",
                track.id,
                track.name,
                track.kind,
                if track.muted { " muted" } else { "" },
                if track.hidden { " hidden" } else { "" },
                if track.locked { " locked" } else { "" },
                track.volume_db,
                track.clips.len()
            );
            for c in track.clips.iter().filter(|c| c.end() > from && c.start < to) {
                shown += 1;
                if shown > 400 {
                    return Ok(out + "... more clips; request a smaller range\n");
                }
                let what = match &c.content {
                    Content::Media { media_id, speed, .. } => {
                        let (a, b) = c.source_range().unwrap_or_default();
                        format!(
                            "{media_id} \"{}\" source {}-{} speed {speed}",
                            names.get(media_id).map_or("?", |n| n),
                            t(a),
                            t(b)
                        )
                    }
                    Content::Text { text, .. } if self.text_allowed => format!("text {text:?}"),
                    Content::Text { .. } => "text".into(),
                    Content::Solid { color } => format!("solid {color}"),
                };
                out += &format!(
                    "  {} {}-{} {what}{}{}{}\n",
                    c.id,
                    t(c.start),
                    t(c.end()),
                    c.transition_in.as_ref().map_or(String::new(), |x| format!(
                        " transition {:?} {}",
                        x.kind,
                        t(x.duration)
                    )),
                    match partner(c) {
                        Some(p) => format!(" linked with {p}"),
                        None if c.audio.muted => " sound off".into(),
                        None => String::new(),
                    },
                    if c.keyframes.is_empty() {
                        String::new()
                    } else {
                        format!(" animated {:?}", c.keyframes.keys().collect::<Vec<_>>())
                    }
                );
            }
        }
        for m in &tl.markers {
            out += &format!("Marker {} {} {:?}\n", m.id, t(m.time), m.label);
        }
        Ok(out)
    }

    // --- editing -------------------------------------------------------------------------------

    /// The track that carries the story: the lowest unlocked video track.
    fn main_track(tl: &Timeline) -> Result<&Track> {
        tl.tracks
            .iter()
            .find(|t| t.kind == TrackKind::Video && !t.locked)
            .ok_or_else(|| bad("er is geen ontgrendelde videotrack"))
    }

    async fn segments(
        &self,
        tl: &Timeline,
        track: &str,
        list: &[Segment],
        transition: &Option<Transition>,
        mut at: f64,
        exact: bool,
    ) -> Result<Vec<Command>> {
        if list.is_empty() || list.len() > 2000 {
            return Err(bad("geef 1 tot 2000 fragmenten op"));
        }
        /// A part, and where it was asked to end.
        struct PartOf {
            media: Uuid,
            span: Span,
            asked: f64,
        }
        let mut speech: HashMap<Uuid, (Vec<Span>, Vec<Word>)> = HashMap::new();
        let mut parts: Vec<PartOf> = vec![];
        for (n, s) in list.iter().enumerate() {
            let m = self.medium(&s.media_id).await?;
            let i = &m.probe.info;
            let still = i.kind == MediaKind::Image;
            let end = if still { s.end } else { s.end.min(i.duration) };
            if !(s.start >= 0.0 && end > s.start) {
                return Err(bad(format!(
                    "fragment {} valt buiten het bestand (0-{} s)",
                    n + 1,
                    t(i.duration)
                )));
            }
            let media = m.uuid();
            let mut span = Span { start: s.start, end };
            if !exact && !still {
                if let std::collections::hash_map::Entry::Vacant(e) = speech.entry(media) {
                    let words = media::words(self.app(), &m.id).await?;
                    let audio = self.analysis::<AudioAnalysis>(&m.id, "audio").await?;
                    e.insert((audio.map_or(vec![], |a| speech::pauses(&a, &words)), words));
                }
                let (pauses, words) = &speech[&media];
                if n + 1 == list.len() {
                    span.end = speech::finish(span.start, end, words).min(i.duration);
                }
                let taste = &self.style.taste;
                span = speech::fit(&span, i.duration, pauses, words, (taste.before, taste.after));
                if let Some(p) = parts.last_mut().filter(|p| p.media == media && s.start >= p.asked - 0.3) {
                    if transition.is_none() && speech::continuous(p.span.end, span.start, words) {
                        p.span.end = p.span.end.max(span.end);
                        p.asked = end;
                        continue;
                    }
                    if span.start < p.span.end {
                        // Both reach into the same pause: they share it.
                        let middle = (span.start + p.span.end) / 2.0;
                        (p.span.end, span.start) = (middle, middle);
                    }
                }
            }
            parts.push(PartOf { media, span, asked: end });
        }
        let mut out = vec![];
        for (n, p) in parts.iter().enumerate() {
            let (s, end) = (&p.span, p.span.end);
            let id = derived_id("c", &format!("{track}{n}{}{}{at}", p.media, s.start));
            // The same length calculation as the command itself, so clips stay adjacent.
            let frames = ((end - s.start) * tl.settings.fps() + 1e-3).floor().max(1.0) as i64;
            out.push(Command::AddMedia {
                track_id: track.into(),
                media_id: p.media,
                start: Some(at),
                source_in: s.start,
                source_out: Some(end),
                mode: PlaceMode::Overwrite,
                id: Some(id.clone()),
                separate_audio: None,
            });
            let length = tl.settings.seconds(frames);
            if let (Some(tr), true) = (transition, n > 0) {
                out.push(Command::SetTransition {
                    clip_id: id,
                    transition: Some(Transition { kind: tr.kind, duration: tr.duration.min(length) }),
                });
            }
            at += length;
        }
        Ok(out)
    }

    async fn montage(&self, i: MontageIn) -> Out {
        let tl = self.timeline().await?;
        let track = Self::main_track(&tl)?;
        let mut c = vec![];
        if i.replace && tl.duration() > 0.0 {
            c.push(Command::DeleteRanges {
                ranges: vec![TimeRange { start: 0.0, end: tl.duration() + 1.0 }],
                ripple: true,
                track_ids: None,
            });
        }
        let at = if i.replace { 0.0 } else { track.end() };
        c.extend(self.segments(&tl, &track.id, &i.segments, &i.transition, at, i.exact).await?);
        self.apply(projects::BUILT[0], c).await
    }

    /// Whether the user's own style forbids something the model wants, while the instruction says
    /// nothing about it. Not every model keeps to the rules it is given.
    fn against_style(&self, habit: &str, value: &str, about: &[&str]) -> bool {
        self.mode.is_some()
            && self.style.taste.rules.get(habit).is_some_and(|v| v == value)
            && !about.iter().any(|word| self.instruction.contains(word))
    }

    /// Takes out of a request what the user never wants, and says so.
    fn keep_to_style(&self, i: &mut VideoIn) -> Vec<String> {
        let mut out = vec![];
        let mut skip = |step: &str, tool: &str| out.push(against(step, tool));
        let effects = ["effect", "glitch", "look", "filter"];
        if i.zoom && self.against_style("zoom", "none", &["zoom"]) {
            i.zoom = false;
            skip("inzoomen", "auto_zoom");
        }
        if i.auto_effects.is_some() && self.against_style("effects", "none", &effects) {
            i.auto_effects = None;
            skip("automatische effecten", "auto_effects");
        }
        let taste = &self.style.taste;
        let named = |p: &Preset| {
            let name = json!(p);
            let name = name.as_str().unwrap_or("");
            self.instruction.contains(name) || effects.iter().any(|w| self.instruction.contains(w))
        };
        let before = i.effects.len();
        if self.mode.is_some() {
            i.effects.retain(|e| !taste.avoid.contains(&e.effect) || named(&e.effect));
        }
        if i.effects.len() < before {
            skip("effecten die de gebruiker steeds weghaalt", "add_effects");
        }
        let about_cuts = ["overgang", "transition", "overvloei"].iter().any(|w| self.instruction.contains(w));
        let avoided = |t: &Transition| taste.avoid_transitions.contains(&t.kind);
        if self.mode.is_some() && !about_cuts && i.transition.as_ref().is_some_and(avoided) {
            i.transition = None;
            skip("overgangen", "edit_timeline");
        }
        let about_pauses =
            ["stilte", "pauze", "silence", "pause"].iter().any(|w| self.instruction.contains(w));
        if self.mode.is_some() && !about_pauses && taste.rules.contains_key("pause") {
            i.silence_seconds = None;
        }
        out
    }

    async fn edit_video(&self, mut i: VideoIn) -> Out {
        let mut skipped = self.keep_to_style(&mut i);
        let built = i.segments.is_some();
        let mut report = vec![];
        // Without the chosen parts the rest makes no sense, so that step has to succeed.
        if let Some(mut segments) = i.segments {
            if let Some(e) = i.ending {
                let shared = |s: &Segment| s.end.min(e.end) - s.start.max(e.start);
                segments.retain(|s| s.media_id != e.media_id || shared(s) < (s.end - s.start) * 0.5);
                if let Some(l) = segments.last_mut().filter(|l| l.media_id == e.media_id && l.start < e.start)
                {
                    l.end = l.end.min(e.start);
                }
                segments.push(e);
            }
            let m = MontageIn { segments, transition: i.transition, replace: true, exact: false };
            report.push(self.montage(m).await?.text);
        }
        let mut note = |step: &str, r: Out| {
            report.push(match r {
                Ok(o) => o.text,
                Err(e) => format!("Overgeslagen ({step}): {e}"),
            })
        };
        if i.remove_repeats {
            note("herhalingen", self.remove_repeats().await);
        }
        if i.remove_silences {
            let s = SilenceIn { min_seconds: i.silence_seconds, padding: None };
            note("stiltes", self.remove_silences(s).await);
        }
        if let (Some(width), Some(height)) = (i.width, i.height) {
            note("formaat", self.reframe(ReframeIn { width, height, follow_faces: true }).await);
        }
        if i.zoom {
            note("inzoomen", self.zoom(ZoomIn::default()).await);
        }
        if i.enhance_audio {
            note("geluid", self.enhance(EnhanceIn::default()).await);
        }
        if !i.effects.is_empty() {
            note("effecten", self.effects(i.effects).await);
        }
        if let Some(style) = i.auto_effects.filter(|c| c != "none") {
            note("automatische effecten", self.auto_effects(AutoEffectsIn { style }).await);
        }
        // Depends on the shape the video has by now.
        let shape = json!(Shape::of(&self.timeline().await?.settings));
        let habit = self.style.taste.rules.get(&format!("captions@{}", shape.as_str().unwrap_or("")));
        let habit = habit.and_then(Value::as_str).filter(|_| {
            let about = ["ondertitel", "caption", "subtitle"];
            self.mode.is_some() && !about.iter().any(|w| self.instruction.contains(w))
        });
        let captions = i.captions.filter(|c| c != "none");
        match (&captions, habit) {
            (Some(_), Some("none")) => {
                skipped.push(against("ondertiteling", "add_captions"));
            }
            (Some(style), habit) => {
                let style = habit.unwrap_or(style).to_string();
                note("ondertiteling", self.captions(CaptionsIn { style }).await);
            }
            _ => {}
        }
        // The model decides, because the instruction may say otherwise, but it should not forget.
        let rules = &self.style.taste.rules;
        let wants = |habit: &str| self.mode.is_some() && built && rules.get(habit).is_some_and(|v| v == "on");
        let mut missing: Vec<String> = vec![];
        if let (true, None, Some(style @ ("clean" | "bold" | "karaoke"))) = (built, &captions, habit) {
            missing.push(format!("ondertiteling (add_captions, {style})"));
        }
        for (habit, done, what) in [
            ("silences", i.remove_silences, "stiltes eruit (remove_silences)"),
            ("zoom", i.zoom, "inzoomen (auto_zoom)"),
            ("voice", i.enhance_audio, "het geluid verbeteren (enhance_audio)"),
        ] {
            if wants(habit) && !done {
                missing.push(what.into());
            }
        }
        if !missing.is_empty() {
            skipped.push(format!(
                "Nog niet gedaan, terwijl deze gebruiker het altijd wil: {}. Doe dit alsnog, tenzij de opdracht iets anders zegt.",
                missing.join(", ")
            ));
        }
        report.extend(skipped);
        if report.is_empty() {
            return Err(bad("kies minstens één stap"));
        }
        let check = self.check(CheckIn { target_seconds: i.target_seconds }).await;
        report.push(check.map_or_else(|e| e.to_string(), |o| o.text));
        say(report.join("\n"))
    }

    /// What the agent needs to know before its first decision, so it does not have to ask for
    /// it piece by piece: every question costs a request.
    pub async fn briefing(&self) -> Result<String> {
        /// Longer footage is analysed when the model asks for it, because it can take a while.
        const PREPARE_SECONDS: f64 = 3.0 * 3600.0;
        /// Finding faces and voices only happens in advance when it is quick.
        const DETAILS_SECONDS: f64 = 1800.0;
        let media: Vec<Media> =
            self.media().await?.into_iter().filter(|m| m.probe.info.kind != MediaKind::Image).collect();
        let total: f64 = media.iter().map(|m| m.probe.info.duration).sum();
        if !media.is_empty() && total <= PREPARE_SECONDS {
            let ids = media.iter().map(|m| m.id.clone()).collect();
            let mut stages = vec![Stage::Visual, Stage::Transcript];
            if total <= DETAILS_SECONDS {
                stages.extend([Stage::Detect, Stage::Speakers]);
            }
            self.ensure(ids, stages).await?;
        }
        let mut out = format!("<media>\n{}</media>\n\n", self.list_media().await?.text);
        let mut left = self.transcript_chars;
        for m in &media {
            let analysis = self.get_analysis(MediaIn { media_id: m.id.clone() }).await?.text;
            out += &format!("<analysis media_id=\"{}\">\n{analysis}", m.id);
            let duration = m.probe.info.duration;
            if duration > 60.0 {
                let seconds = (duration / 20.0).clamp(6.0, 30.0);
                let count = (duration / 60.0).clamp(12.0, 60.0) as usize;
                let mut best = self.best(m, count, seconds).await?;
                let words = media::words(self.app(), &m.id).await?;
                let ends = highlights::endings(duration, &best, &words);
                best.sort_by(|a, b| a.start.total_cmp(&b.start));
                for h in best {
                    let (a, b) = (t(h.start), t(h.end));
                    out += &format!("Highlight {a}-{b} score {:.2}: {}\n", h.score, h.reasons.join(", "));
                }
                for e in ends {
                    out += &format!("Possible ending {}-{}: {}", t(e.start), t(e.end), e.reasons.join(", "));
                    if self.text_allowed && !e.transcript.is_empty() {
                        out += &format!(" \"{}\"", e.transcript.chars().take(160).collect::<String>());
                    }
                    out.push('\n');
                }
            }
            out += "</analysis>\n";
            if !self.text_allowed {
                continue;
            }
            let words = media::words(self.app(), &m.id).await?;
            if words.is_empty() {
                continue;
            }
            let speakers = self.analysis::<Value>(&m.id, "speakers").await?;
            let lines = transcript_lines(&words, speakers.as_ref());
            let size: usize = lines.iter().map(|l| l.len() + 1).sum();
            if size <= left {
                left -= size;
                out += &format!("<transcript media_id=\"{}\">\n{}\n</transcript>\n", m.id, lines.join("\n"));
                continue;
            }
            // Too long: the beginning and the end say most about how the video can open and close.
            let take = |lines: &mut dyn Iterator<Item = &String>, room: usize| {
                let mut used = 0;
                lines
                    .take_while(|l| {
                        used += l.len() + 1;
                        used <= room
                    })
                    .count()
            };
            let head = take(&mut lines.iter(), left / 2);
            let tail = take(&mut lines[head..].iter().rev(), left / 2);
            left = 0;
            out += &format!(
                "<transcript media_id=\"{}\">\n{}\n[{} lines left out here; read them with get_transcript]\n{}\n</transcript>\n",
                m.id,
                lines[..head].join("\n"),
                lines.len() - head - tail,
                lines[lines.len() - tail..].join("\n")
            );
        }
        Ok(out)
    }

    async fn remove_silences(&self, i: SilenceIn) -> Out {
        /// A cut that takes away less than this is only a hiccup.
        const WORTHWHILE: f64 = 0.25;
        let taste = &self.style.taste;
        let (after, before) = i.padding.map_or((taste.after, taste.before), |p| (p, p));
        let min_seconds = i.min_seconds.unwrap_or(taste.pause);
        if !(0.1..=60.0).contains(&min_seconds) || !(0.0..=5.0).contains(&after) {
            return Err(bad("min_seconds moet 0,1 tot 60 zijn en padding 0 tot 5"));
        }
        let tl = self.timeline().await?;
        let catalog = projects::catalog(self.app(), &self.project).await?;
        let s = &tl.settings;
        let n = s.frame(tl.duration()) as usize;
        let (mut covered, mut loud) = (vec![false; n], vec![false; n]);
        // Only what carries the story counts; music must not hide pauses.
        let mut cache: HashMap<Uuid, Vec<Span>> = HashMap::new();
        for c in captions::voice_clips(&tl, &catalog) {
            let id = c.media_id().unwrap_or_default();
            if let std::collections::hash_map::Entry::Vacant(e) = cache.entry(id) {
                let words = media::words(self.app(), &id.to_string()).await?;
                let audio = self.analysis::<AudioAnalysis>(&id.to_string(), "audio").await?;
                e.insert(audio.map_or(vec![], |a| speech::pauses(&a, &words)));
            }
            let (a, b) = (s.frame(c.start) as usize, (s.frame(c.end()) as usize).min(n));
            covered[a..b].fill(true);
            let mut noisy = vec![true; b - a];
            for q in &cache[&id] {
                if let Some(r) = captions::source_to_timeline(c, q.start, q.end) {
                    let (x, y) = (s.frame(r.start) as usize, (s.frame(r.end) as usize).min(b));
                    noisy[x.max(a) - a..y.max(a) - a].fill(false);
                }
            }
            for (k, v) in noisy.into_iter().enumerate() {
                loud[a + k] |= v;
            }
        }
        let mut ranges = vec![];
        let mut from = None;
        for f in 0..=n {
            let quiet = f < n && covered[f] && !loud[f];
            match (quiet, from) {
                (true, None) => from = Some(f),
                (false, Some(a)) => {
                    let (x, y) = (s.seconds(a as i64), s.seconds(f as i64));
                    if y - x >= min_seconds {
                        // No padding at the very start and end: there is nothing to breathe for.
                        let start = if a == 0 { x } else { s.snap(x + after) };
                        let end = if f == n { y } else { s.snap(y - before) };
                        if end - start >= WORTHWHILE - 1e-6 {
                            ranges.push(TimeRange { start, end });
                        }
                    }
                    from = None;
                }
                _ => {}
            }
        }
        if ranges.is_empty() {
            return say("Er staan geen stiltes van deze lengte op de tijdlijn.");
        }
        let label = format!("{} stiltes verwijderd", ranges.len());
        self.apply(&label, vec![Command::DeleteRanges { ranges, ripple: true, track_ids: None }]).await
    }

    /// How much viewers would like to see each second again, judged by its sound. Empty when that
    /// part is not installed.
    async fn heard(&self, m: &Media) -> Result<Vec<f64>> {
        #[derive(serde::Deserialize)]
        struct Heard {
            seconds: Vec<f64>,
        }
        let Some(weights) = self.app().cfg.taste.clone().filter(|_| m.probe.info.has_audio) else {
            return Ok(vec![]);
        };
        if !media::has_analysis(self.app(), &m.id, "taste", "1").await? {
            let input = m.derived(self.app(), "proxy.mp4").to_string_lossy().into_owned();
            let args =
                ["taste", "--input", &input, "--weights", &weights.to_string_lossy()].map(String::from);
            let h = self.h.timed("Luisteren naar de leukste momenten".into());
            let v = h.blocking(move |h| worker::run(&h.app, &args, &h.ctl)).await?;
            media::save_analysis(self.app(), &m.id, "taste", "1", &v).await?;
        }
        Ok(self.analysis::<Heard>(&m.id, "taste").await?.map_or(vec![], |h| h.seconds))
    }

    /// Makes a whole video with our own model: the best moments up to the wanted length, without
    /// slips and noise, in the shape of the profile. Returns what it did and how it went.
    pub async fn own_video(&self, prompt: &str, profile: Option<Profile>) -> Result<(String, String)> {
        let cfg = &self.app().cfg;
        if !own::installed(cfg) {
            return Err(bad("Cutline AI zit niet in deze installatie"));
        }
        let media: Vec<Media> =
            self.media().await?.into_iter().filter(|m| m.probe.info.kind == MediaKind::Video).collect();
        if media.is_empty() {
            return Err(bad("voeg eerst een video toe"));
        }
        let ids = media.iter().map(|m| m.id.clone()).collect();
        let report = self.ensure(ids, vec![Stage::Transcript, Stage::Visual]).await?;
        // Everything in the order of the recordings: which one, and when.
        let mut from: Vec<usize> = vec![];
        let mut lines: Vec<own::Line> = vec![];
        let (mut loud, mut liked): (Vec<f64>, Vec<f64>) = Default::default();
        let planned = profile.as_ref().map(|p| p.target_seconds).filter(|t| *t > 0.0);
        let target = own::length(prompt).or(planned);
        for (k, m) in media.iter().enumerate() {
            if let Some(e) =
                report[&m.id]["transcript"].as_str().and_then(|s| s.strip_prefix("niet beschikbaar: "))
            {
                return Err(bad(format!("de spraak kon niet worden uitgeschreven: {e}")));
            }
            let words = media::words(self.app(), &m.id).await?;
            let audio = self.analysis::<AudioAnalysis>(&m.id, "audio").await?;
            let visual = self.analysis::<VisualAnalysis>(&m.id, "visual").await?;
            let duration = m.probe.info.duration;
            let seconds = highlights::interest(duration, audio.as_ref(), visual.as_ref(), &words);
            let heard = if target.is_some() { self.heard(m).await? } else { vec![] };
            let over = |s: &[f64], l: &own::Line| {
                let part = s
                    .get(l.start as usize..)
                    .filter(|p| !p.is_empty())
                    .or(s.last_chunk::<1>().map(|x| &x[..]));
                let part =
                    part.map_or(&[][..], |p| &p[..((l.end - l.start).ceil() as usize).clamp(1, p.len())]);
                part.iter().sum::<f64>() / part.len().max(1) as f64
            };
            for l in own::lines(&words, 0.0, duration) {
                loud.push(over(&seconds, &l));
                liked.push(over(&heard, &l));
                from.push(k);
                lines.push(l);
            }
        }
        if !lines.iter().any(|l| l.text.is_some()) {
            return Err(bad("er wordt niets gezegd in deze opname; Cutline AI werkt op wat hij hoort"));
        }
        let whole: f64 = media.iter().map(|m| m.probe.info.duration).sum();
        let mut keep = vec![true; lines.len()];
        let wish = {
            self.h.message("Wachten tot Cutline AI vrij is");
            let _turn = OWN_BUSY.lock().await;
            if !own::downloaded(cfg) {
                let h = self.h.timed("Cutline AI downloaden (eenmalig, 3 GB)".into());
                own::download(cfg, &h.ctl).await?;
            }
            self.h.message("Cutline AI start");
            let editor = own::Editor::start(cfg, &self.h.ctl).await?;
            let wish = editor.understand(prompt, &self.h.ctl).await?;
            if let Some(t) = target.filter(|t| *t < whole * 0.95) {
                let h = self.h.timed("De beste momenten zoeken".into());
                // What viewers like is mostly heard. Words alone say little about that, so they only
                // count when a subject is asked for.
                let mut score: Vec<f64> =
                    own::even(&liked).iter().zip(own::even(&loud)).map(|(a, b)| a + 0.35 * b).collect();
                if !wish.about.trim().is_empty() {
                    let fits = editor.rate(&lines, &wish.about, &h.ctl).await?;
                    score.iter_mut().zip(own::even(&fits)).for_each(|(s, f)| *s += f);
                }
                // Slips that go later make it a little shorter.
                keep = own::choose(&lines, &score, t * 1.04);
            }
            let chosen: Vec<usize> = (0..lines.len()).filter(|i| keep[*i]).collect();
            let list: Vec<own::Line> = chosen.iter().map(|i| lines[*i].clone()).collect();
            let h = self.h.timed("Versprekingen en rommel weghalen".into());
            let gone = editor.judge(&list, &h.ctl).await?;
            for (i, g) in chosen.iter().zip(gone) {
                keep[*i] = !g;
            }
            wish
        };
        let mut segments: Vec<Segment> = vec![];
        let mut shown: Vec<String> = vec![];
        for i in (0..lines.len()).filter(|i| keep[*i]) {
            let l = &lines[i];
            if i > 0 && keep[i - 1] && from[i - 1] == from[i] {
                if let Some(s) = segments.last_mut() {
                    s.end = l.end;
                    continue;
                }
            }
            segments.push(Segment { media_id: media[from[i]].id.clone(), start: l.start, end: l.end });
            let text: String = l.text.as_deref().unwrap_or("(stilte)").chars().take(80).collect();
            shown.push(format!("{}  “{text}”", clock(l.start)));
        }
        if segments.is_empty() {
            return Err(bad("Cutline AI vond niets om te houden; er is niets veranderd"));
        }
        let count = segments.len();
        let canvas = self.timeline().await?.settings;
        let shape = match (wish.vertical, &profile) {
            (Some(true), _) => Some((1080, 1920)),
            (Some(false), _) | (None, None) => None,
            (None, Some(p)) => Some((p.width, p.height)),
        };
        let shape = shape.filter(|s| *s != (canvas.width, canvas.height));
        let fast = profile.as_ref().is_some_and(|p| p.pace == "fast");
        let made = self
            .edit_video(VideoIn {
                segments: Some(segments),
                remove_silences: wish.remove_silences.unwrap_or(fast),
                zoom: wish.zoom.unwrap_or(false),
                auto_effects: (wish.effects == Some(true)).then(|| "dynamic".into()),
                captions: wish.captions.or_else(|| profile.as_ref().map(|p| p.captions.clone())),
                width: shape.map(|s| s.0),
                height: shape.map(|s| s.1),
                ..Default::default()
            })
            .await?;
        let length = self.timeline().await?.duration();
        let pieces = if count == 1 { "1 stuk".into() } else { format!("{count} stukken") };
        let mut text =
            format!("De video is klaar: {} uit {} opname, in {pieces}.", clock(length), clock(whole));
        match target {
            Some(t) if t >= whole * 0.95 => {
                text += &format!(" Je vroeg om {}, maar zoveel materiaal is er niet. Ik heb alleen de rommel weggehaald.", clock(t));
            }
            Some(t) if (length - t).abs() > t * 0.15 => {
                text += &format!(" Je vroeg om {}; dit is wat ik goed vond passen.", clock(t));
            }
            Some(_) => {}
            None => text += " Ik heb alleen de rommel weggehaald. Zeg erbij hoelang de video moet worden, dan kies ik de beste momenten.",
        }
        if !wish.about.trim().is_empty() && target.is_some_and(|t| t < whole * 0.95) {
            text += &format!(" Waar ik op lette: {}.", wish.about.trim().trim_end_matches('.'));
        }
        shown.truncate(60);
        Ok((text, format!("{}\n\nGekozen (tijd in de opname):\n{}", made.text, shown.join("\n"))))
    }

    /// Lets our own model clean up what is on the timeline, or everything when it is empty.
    async fn clean_recording(&self) -> Out {
        let cfg = &self.app().cfg;
        if !own::installed(cfg) {
            return Err(bad("je eigen AI zit niet in deze installatie"));
        }
        let mut tl = self.timeline().await?;
        if tl.clips().all(|(_, c)| c.media_id().is_none()) {
            let all = self.media().await?;
            let videos = all.iter().filter(|m| m.probe.info.kind == MediaKind::Video);
            let whole =
                |m: &Media| Segment { media_id: m.id.clone(), start: 0.0, end: m.probe.info.duration };
            let segments: Vec<Segment> = videos.map(whole).collect();
            if segments.is_empty() {
                return Err(bad("voeg eerst een video toe"));
            }
            self.montage(MontageIn { segments, transition: None, replace: true, exact: true }).await?;
            tl = self.timeline().await?;
        }
        let words = self.transcripts(&tl).await?;
        let catalog = projects::catalog(self.app(), &self.project).await?;
        let mut clips = captions::voice_clips(&tl, &catalog);
        clips.sort_by(|a, b| a.start.total_cmp(&b.start));
        // Times on the timeline from here on, so a recording in pieces reads as one story.
        let mut lines: Vec<own::Line> = vec![];
        for c in clips {
            let (Some((a, b)), Some(w)) = (c.source_range(), c.media_id().and_then(|m| words.get(&m))) else {
                continue;
            };
            lines.extend(own::lines(w, a, b).into_iter().filter_map(|l| {
                let r = captions::source_to_timeline(c, l.start, l.end)?;
                Some(own::Line { start: r.start, end: r.end, text: l.text })
            }));
        }
        if !lines.iter().any(|l| l.text.is_some()) {
            return Err(bad("er wordt niets gezegd in deze opname; je eigen AI werkt op wat hij hoort"));
        }
        let gone = {
            self.h.message("Wachten tot je eigen AI vrij is");
            let _turn = OWN_BUSY.lock().await;
            if !own::downloaded(cfg) {
                let h = self.h.timed("Je eigen AI downloaden (eenmalig, 3 GB)".into());
                own::download(cfg, &h.ctl).await?;
            }
            self.h.message("Je eigen AI start");
            let editor = own::Editor::start(cfg, &self.h.ctl).await?;
            let h = self.h.timed("Je eigen AI monteert".into());
            editor.judge(&lines, &h.ctl).await?
        };
        if lines.iter().zip(&gone).all(|(l, g)| *g || l.text.is_none()) {
            return Err(bad("je eigen AI wilde alles weghalen; er is niets veranderd"));
        }
        let taste = &self.style.taste;
        let (mut ranges, mut said): (Vec<TimeRange>, Vec<String>) = Default::default();
        let mut i = 0;
        while i < lines.len() {
            if !gone[i] {
                i += 1;
                continue;
            }
            let from = i;
            while i < lines.len() && gone[i] {
                i += 1;
            }
            // Leave room around what stays, as far as there is any.
            let before = from.checked_sub(1).map_or(0.0, |k| lines[k].end);
            let next = lines.get(i).map_or(tl.duration(), |l| l.start);
            let (first, last) = (lines[from].start, lines[i - 1].end);
            let start = if from == 0 { 0.0 } else { (before + taste.after).min(first.max(before)) };
            let end = if i == lines.len() { next } else { (next - taste.before).max(last.min(next)) };
            let (start, end) = (tl.settings.snap(start), tl.settings.snap(end));
            if end - start < 0.1 {
                continue;
            }
            let text: Vec<&str> = lines[from..i].iter().filter_map(|l| l.text.as_deref()).collect();
            if !text.is_empty() {
                let short: String = text.join(" ").chars().take(90).collect();
                said.push(format!("{}  “{short}”", clock(start)));
            }
            ranges.push(TimeRange { start, end });
        }
        if ranges.is_empty() {
            return say("Je eigen AI vond niets om weg te halen.");
        }
        let total: f64 = ranges.iter().map(|r| r.end - r.start).sum();
        let count = ranges.len();
        let pieces = format!("{count} {} weggehaald", if count == 1 { "stuk" } else { "stukken" });
        let label = format!("Eigen AI: {pieces}");
        let mut out =
            self.apply(&label, vec![Command::DeleteRanges { ranges, ripple: true, track_ids: None }]).await?;
        out.text = format!("{pieces}, samen {} van de {}.", clock(total), clock(tl.duration()));
        if !said.is_empty() {
            let more = said.len().saturating_sub(40);
            said.truncate(40);
            out.text += &format!("\n\nWeggehaald (tijd in de opname):\n{}", said.join("\n"));
            if more > 0 {
                out.text += &format!("\nen nog {more}");
            }
        }
        Ok(out)
    }

    async fn remove_repeats(&self) -> Out {
        let tl = self.timeline().await?;
        let catalog = projects::catalog(self.app(), &self.project).await?;
        let mut ranges = vec![];
        for c in captions::audible_clips(&tl, &catalog) {
            let id = c.media_id().unwrap_or_default().to_string();
            for r in self.analysis::<Vec<Repeat>>(&id, "speech_repeats").await?.unwrap_or_default() {
                // Up to the start of the next attempt, so the pause in between goes too.
                let end = if r.again.start - r.first.end < 3.0 { r.again.start - 0.05 } else { r.first.end };
                // Only when the better take is still in the edit.
                let kept = tl.clips().any(|(_, k)| {
                    k.media_id() == c.media_id()
                        && captions::source_to_timeline(k, r.again.start, r.again.end).is_some()
                });
                if kept {
                    ranges.extend(captions::source_to_timeline(c, r.first.start, end));
                }
            }
        }
        if ranges.is_empty() {
            return say(
                "Geen herhaalde zinnen gevonden. Hiervoor is een transcript nodig: kies eerst Analyseren.",
            );
        }
        let label = format!("{} herhalingen verwijderd", ranges.len());
        self.apply(&label, vec![Command::DeleteRanges { ranges, ripple: true, track_ids: None }]).await
    }

    /// Transcripts of everything heard on the timeline, made when missing.
    async fn transcripts(&self, tl: &Timeline) -> Result<HashMap<Uuid, Vec<Word>>> {
        let catalog = projects::catalog(self.app(), &self.project).await?;
        let mut ids: Vec<Uuid> = captions::audible_clips(tl, &catalog).filter_map(Clip::media_id).collect();
        ids.sort();
        ids.dedup();
        let mut out = HashMap::new();
        for id in ids {
            let key = id.to_string();
            if self.analysis::<Value>(&key, "transcript").await?.is_none() {
                let r = self.ensure(vec![key.clone()], vec![Stage::Transcript]).await?;
                if let Some(e) =
                    r[&key]["transcript"].as_str().and_then(|s| s.strip_prefix("niet beschikbaar: "))
                {
                    return Err(bad(format!("de spraak kon niet worden uitgeschreven: {e}")));
                }
            }
            out.insert(id, media::words(self.app(), &key).await?);
        }
        Ok(out)
    }

    async fn caption_commands(&self, tl: &Timeline, style: &str) -> Result<Vec<Command>> {
        let (s, y, o) = self
            .style
            .taste
            .captions(style, Shape::of(&tl.settings))
            .ok_or_else(|| bad("de stijl moet clean, bold of karaoke zijn"))?;
        let catalog = projects::catalog(self.app(), &self.project).await?;
        let cues = captions::captions_from_transcripts(tl, &catalog, &self.transcripts(tl).await?, &o);
        if cues.is_empty() {
            return Err(bad("op de tijdlijn is geen spraak gevonden"));
        }
        let track_id =
            tl.tracks.iter().find(|t| t.kind == TrackKind::Subtitle && !t.locked).map(|t| t.id.clone());
        Ok(vec![Command::AddCaptions { track_id, cues, style: Some(s), y: Some(y), replace: true }])
    }

    async fn captions(&self, i: CaptionsIn) -> Out {
        let tl = self.timeline().await?;
        let c = self.caption_commands(&tl, &i.style).await?;
        self.apply("Ondertiteling toegevoegd", c).await
    }

    /// Horizontal position keyframes that keep the main face inside a narrower canvas.
    async fn follow(&self, clip: &Clip, info: &MediaInfo, s: &Settings) -> Result<Option<Vec<Keyframe>>> {
        let Some((a, b)) = clip.source_range() else { return Ok(None) };
        let id = clip.media_id().unwrap_or_default().to_string();
        let Some(d) = self.analysis::<Value>(&id, "detect").await? else { return Ok(None) };
        let (cw, ch) = (s.width as f64, s.height as f64);
        let width = info.width as f64 * (cw / info.width as f64).max(ch / info.height as f64) / cw;
        let room = (width - 1.0) / 2.0;
        if room < 0.01 {
            return Ok(None);
        }
        let step = 1.0 / d["fps"].as_f64().unwrap_or(1.0);
        let mut last: Option<f64> = None;
        let mut points: Vec<(f64, f64)> = vec![];
        for f in d["faces"].as_array().into_iter().flatten() {
            let time = f["time"].as_f64().unwrap_or(-1.0);
            if time < a - step || time > b + step {
                continue;
            }
            // The largest face, with a preference for the one already in view.
            let best = f["faces"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| {
                    let v = |i: usize| x["box"][i].as_f64();
                    let (x0, w, h) = (v(0)?, v(2)?, v(3)?);
                    let c = x0 + w / 2.0;
                    let near = last.map_or(0.0, |l| (c - l).abs());
                    Some((w * h / (1.0 + 4.0 * near), c))
                })
                .max_by(|p, q| p.0.total_cmp(&q.0));
            if let Some((_, c)) = best {
                last = Some(c);
                points.push((
                    ((time - a) / clip.speed()).clamp(0.0, clip.duration),
                    ((0.5 - c) * width).clamp(-room, room),
                ));
            }
        }
        let Some(first) = points.first() else { return Ok(None) };
        // Hold still until the face has really moved, then glide; constant tracking is tiring.
        let mut keys = vec![Keyframe { time: 0.0, value: first.1, easing: Easing::Linear }];
        for (time, x) in points {
            let prev = keys.last().map_or(0.0, |k| k.value);
            if (x - prev).abs() > 0.12 {
                let from = (time - 0.4).max(keys.last().map_or(0.0, |k| k.time) + 0.02);
                let to = time.max(from + 0.05);
                keys.push(Keyframe { time: from, value: prev, easing: Easing::EaseInOut });
                keys.push(Keyframe { time: to, value: x, easing: Easing::Linear });
            }
        }
        Ok(Some(keys))
    }

    async fn reframe_commands(&self, tl: &Timeline, i: &ReframeIn) -> Result<Vec<Command>> {
        let catalog = projects::catalog(self.app(), &self.project).await?;
        let mut s = tl.settings.clone();
        (s.width, s.height) = (i.width, i.height);
        let mut c = vec![Command::SetSettings {
            width: Some(i.width),
            height: Some(i.height),
            fps_num: None,
            fps_den: None,
            background: None,
            master_volume_db: None,
        }];
        let clips: Vec<&Clip> = tl
            .clips()
            .filter(|(t, c)| t.kind == TrackKind::Video && !t.locked && c.media_id().is_some())
            .map(|(_, c)| c)
            .collect();
        if clips.is_empty() {
            return Ok(c);
        }
        c.push(Command::UpdateClips {
            clip_ids: clips.iter().map(|c| c.id.clone()).collect(),
            patch: json!({"transform": {"fit": "cover", "x": 0.0, "y": 0.0}})
                .as_object()
                .cloned()
                .unwrap_or_default(),
        });
        for clip in clips {
            let info = &catalog[&clip.media_id().unwrap_or_default()];
            let keys = if i.follow_faces { self.follow(clip, info, &s).await? } else { None };
            c.push(Command::SetKeyframes {
                clip_id: clip.id.clone(),
                property: "x".into(),
                keyframes: keys.unwrap_or_default(),
            });
        }
        Ok(c)
    }

    async fn reframe(&self, i: ReframeIn) -> Out {
        let tl = self.timeline().await?;
        if i.follow_faces {
            self.detect_faces(&tl).await?;
        }
        let c = self.reframe_commands(&tl, &i).await?;
        self.apply(&format!("Formaat {}×{}", i.width, i.height), c).await
    }

    /// Face detection is optional; without it the picture stays centred.
    async fn detect_faces(&self, tl: &Timeline) -> Result<()> {
        let ids: Vec<String> = tl.media_ids().iter().map(|m| m.to_string()).collect();
        if !ids.is_empty() {
            self.ensure(ids, vec![Stage::Detect]).await?;
        }
        Ok(())
    }

    async fn enhance(&self, i: EnhanceIn) -> Out {
        let tl = self.timeline().await?;
        let catalog = projects::catalog(self.app(), &self.project).await?;
        let ids = match i.clip_ids {
            Some(ids) => ids,
            None => {
                let locked = |c: &Clip| tl.find_clip(&c.id).is_none_or(|(t, _)| tl.tracks[t].locked);
                captions::voice_clips(&tl, &catalog)
                    .into_iter()
                    .filter(|c| !locked(c))
                    .map(|c| c.id.clone())
                    .collect::<Vec<_>>()
            }
        };
        if ids.is_empty() {
            return Err(bad("er zijn geen clips met geluid"));
        }
        let patch = json!({"audio": {"processing": {"denoise": i.denoise, "voice_enhance": i.voice_enhance, "normalize": i.normalize}}});
        self.apply(
            "Geluid verbeterd",
            vec![Command::UpdateClips {
                clip_ids: ids,
                patch: patch.as_object().cloned().unwrap_or_default(),
            }],
        )
        .await
    }

    async fn duck(&self, i: DuckIn) -> Out {
        if !(1.0..=60.0).contains(&i.reduction_db) {
            return Err(bad("reduction_db moet 1 tot 60 zijn"));
        }
        let tl = self.timeline().await?;
        let catalog = projects::catalog(self.app(), &self.project).await?;
        let music = tl
            .tracks
            .iter()
            .find(|t| t.id == i.track_id && t.kind == TrackKind::Audio)
            .ok_or_else(|| bad("kies een audiotrack"))?;
        let own: Vec<&str> = music.clips.iter().map(|c| c.id.as_str()).collect();
        // Speech = everything in the other clips that is not silent.
        let mut speech: Vec<(f64, f64)> = vec![];
        for c in captions::audible_clips(&tl, &catalog).filter(|c| !own.contains(&c.id.as_str())) {
            let Some(a) = self
                .analysis::<AudioAnalysis>(&c.media_id().unwrap_or_default().to_string(), "audio")
                .await?
            else {
                continue;
            };
            let mut at = c.start;
            for q in a.silences.iter().filter_map(|q| captions::source_to_timeline(c, q.start, q.end)) {
                if q.start > at {
                    speech.push((at, q.start));
                }
                at = q.end;
            }
            if c.end() > at {
                speech.push((at, c.end()));
            }
        }
        speech.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f64, f64)> = vec![];
        for s in speech {
            match merged.last_mut() {
                // Bridges short pauses, so the music does not pump.
                Some(l) if s.0 - l.1 < 1.2 => l.1 = l.1.max(s.1),
                _ => merged.push(s),
            }
        }
        let mut c = vec![];
        for clip in &music.clips {
            let base = clip.audio.volume_db;
            let low = (base - i.reduction_db).max(-60.0);
            let mut keys: Vec<Keyframe> = vec![];
            let mut push = |time: f64, value: f64| {
                let time = (time - clip.start).clamp(0.0, clip.duration);
                if keys.last().is_none_or(|k| time > k.time + 0.001) {
                    keys.push(Keyframe { time, value, easing: Easing::Linear });
                } else if let Some(k) = keys.last_mut() {
                    k.value = value;
                }
            };
            push(clip.start, base);
            for (a, b) in merged.iter().filter(|s| s.1 > clip.start && s.0 < clip.end()) {
                push(a - 0.3, base);
                push(*a, low);
                push(*b, low);
                push(b + 0.5, base);
            }
            c.push(Command::SetKeyframes {
                clip_id: clip.id.clone(),
                property: "volume_db".into(),
                keyframes: keys,
            });
        }
        if c.is_empty() || merged.is_empty() {
            return Err(bad("er is geen muziek of geen spraak om op af te stemmen"));
        }
        self.apply("Muziek zachter onder spraak", c).await
    }

    async fn zoom(&self, i: ZoomIn) -> Out {
        let strength = i.strength.unwrap_or(self.style.taste.zoom);
        if !(0.05..=0.5).contains(&strength) {
            return Err(bad("strength moet 0,05 tot 0,5 zijn"));
        }
        let tl = self.timeline().await?;
        self.detect_faces(&tl).await?;
        let track = Self::main_track(&tl)?;
        let mut c = vec![];
        for clip in track
            .clips
            .iter()
            .skip(1)
            .step_by(2)
            .filter(|c| c.media_id().is_some() && !c.keyframes.contains_key("x"))
        {
            let (a, b) = clip.source_range().unwrap_or_default();
            let d = self
                .analysis::<Value>(&clip.media_id().unwrap_or_default().to_string(), "detect")
                .await?
                .unwrap_or_default();
            let centers: Vec<(f64, f64)> = d["faces"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|f| f["time"].as_f64().is_some_and(|t| t >= a && t <= b))
                .filter_map(|f| {
                    let v = |i: usize| f["faces"][0]["box"][i].as_f64();
                    Some((v(0)? + v(2)? / 2.0, v(1)? + v(3)? / 2.0))
                })
                .collect();
            let n = centers.len().max(1) as f64;
            let (fx, fy) = if centers.is_empty() {
                (0.5, 0.5)
            } else {
                (centers.iter().map(|c| c.0).sum::<f64>() / n, centers.iter().map(|c| c.1).sum::<f64>() / n)
            };
            // Move towards the face, but never so far that the edge of the picture shows.
            let z = strength;
            let off = |f: f64| ((0.5 - f) * z).clamp(-z / 2.0, z / 2.0);
            let scale = clip.transform.scale * (1.0 + z);
            c.push(Command::UpdateClips {
                clip_ids: vec![clip.id.clone()],
                patch: json!({"transform": {"scale": scale, "x": off(fx), "y": off(fy)}})
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
            });
        }
        if c.is_empty() {
            return Err(bad("hiervoor zijn minstens twee clips op de videotrack nodig"));
        }
        self.apply("Ingezoomd op afwisselende clips", c).await
    }

    async fn effects(&self, list: Vec<EffectIn>) -> Out {
        if list.is_empty() || list.len() > 200 {
            return Err(bad("geef 1 tot 200 effecten op"));
        }
        let tl = self.timeline().await?;
        let mut c = vec![];
        for e in &list {
            let command = |clip_ids, start, end| Command::ApplyEffect {
                effect: e.effect,
                strength: e.strength,
                clip_ids,
                start,
                end,
            };
            let Some(id) = &e.media_id else {
                c.push(command(None, e.start, e.end));
                continue;
            };
            let id = self.medium(id).await?.uuid();
            for (t, clip) in tl.clips() {
                if t.kind != TrackKind::Video || t.locked || clip.media_id() != Some(id) {
                    continue;
                }
                let range = (e.start.unwrap_or(0.0), e.end.unwrap_or(f64::MAX));
                if e.start.is_none() && e.end.is_none() {
                    c.push(command(Some(vec![clip.id.clone()]), None, None));
                } else if let Some(r) = captions::source_to_timeline(clip, range.0, range.1) {
                    c.push(command(Some(vec![clip.id.clone()]), Some(r.start), Some(r.end)));
                }
            }
        }
        if c.is_empty() {
            return Err(bad("deze momenten zitten niet in de montage"));
        }
        let label = if list.len() == 1 {
            "Effect toegevoegd".into()
        } else {
            format!("{} effecten toegevoegd", list.len())
        };
        self.apply(&label, c).await
    }

    async fn auto_effects(&self, i: AutoEffectsIn) -> Out {
        use Preset::{Flash, Glitch, Invert, Pixelate, PunchIn, RgbSplit, Shake, ZoomIn};
        // Seconds between effects, strength, the effects in turn, and one transition per so many cuts.
        type Kind = (f64, f64, &'static [(Preset, f64)], &'static [TransitionKind], usize);
        let (gap, strength, turns, transitions, every): Kind = match i.style.as_str() {
            "subtle" => (12.0, 0.3, &[(PunchIn, 2.0), (ZoomIn, 3.0)], &[TransitionKind::Crossfade], 3),
            "dynamic" => (
                5.0,
                0.55,
                &[(PunchIn, 1.4), (Flash, 0.4), (Shake, 0.6), (PunchIn, 1.2), (RgbSplit, 0.5)],
                &[TransitionKind::Whip, TransitionKind::Flash, TransitionKind::Zoom],
                3,
            ),
            "wild" => (
                2.5,
                0.9,
                &[
                    (Glitch, 0.5),
                    (Shake, 0.7),
                    (PunchIn, 0.8),
                    (Flash, 0.4),
                    (RgbSplit, 0.6),
                    (Pixelate, 0.3),
                    (Invert, 0.2),
                ],
                &[TransitionKind::Glitch, TransitionKind::Spin, TransitionKind::Whip, TransitionKind::Flash],
                1,
            ),
            _ => return Err(bad("de stijl moet subtle, dynamic of wild zijn")),
        };
        // Without what this user always takes off, and with what they add themselves.
        let taste = &self.style.taste;
        let likes = |p: &&(Preset, f64)| taste.likes(p.0);
        let extra =
            [(Glitch, 0.5), (Shake, 0.6), (Flash, 0.4), (RgbSplit, 0.5), (Pixelate, 0.3), (PunchIn, 1.4)];
        let more = extra.iter().filter(likes).filter(|e| !turns.iter().any(|t| t.0 == e.0));
        let turns: Vec<(Preset, f64)> =
            turns.iter().chain(more).filter(|t| !taste.avoid.contains(&t.0)).copied().collect();
        let transitions: Vec<TransitionKind> =
            transitions.iter().filter(|k| !taste.avoid_transitions.contains(k)).copied().collect();
        let tl = self.timeline().await?;
        let total = tl.duration();
        // Spread further apart in a long video, where constant effects become tiring.
        let gap = gap.max(total / 100.0) * taste.spacing;
        let catalog = projects::catalog(self.app(), &self.project).await?;
        // Loud moments first, then cuts, never too close together.
        let mut moments: Vec<(f64, f64)> = vec![];
        for clip in captions::voice_clips(&tl, &catalog) {
            let id = clip.media_id().unwrap_or_default().to_string();
            let Some(a) = self.analysis::<AudioAnalysis>(&id, "audio").await? else { continue };
            for p in &a.peaks {
                if let Some(r) = captions::source_to_timeline(clip, p.time, p.time + 0.1) {
                    moments.push((100.0 + p.above_db, r.start));
                }
            }
        }
        let track = Self::main_track(&tl)?;
        moments.extend(track.clips.iter().skip(1).map(|c| (50.0, c.start)));
        // Without either, spread them evenly.
        moments
            .extend((1..).map(|n| n as f64 * gap * 1.3).take_while(|t| *t < total - 1.0).map(|t| (0.0, t)));
        moments.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.total_cmp(&b.1)));
        let mut chosen: Vec<f64> = vec![];
        for (_, t) in moments {
            if chosen.len() < 200 && t < total - 0.3 && chosen.iter().all(|c| (c - t).abs() >= gap) {
                chosen.push(t);
            }
        }
        chosen.sort_by(f64::total_cmp);
        let mut c: Vec<Command> = chosen
            .iter()
            .zip(turns.iter().cycle())
            .map(|(t, (effect, seconds))| Command::ApplyEffect {
                effect: *effect,
                strength: Some(strength),
                clip_ids: None,
                start: Some(*t),
                end: Some((t + seconds).min(total)),
            })
            .collect();
        let cuts: Vec<(&Clip, &Clip)> = track
            .clips
            .windows(2)
            .filter(|w| (w[0].end() - w[1].start).abs() < 0.02)
            .map(|w| (&w[0], &w[1]))
            .collect();
        // Where the story moves to another moment. A cut that only took out a pause stays unnoticed.
        let moves: Vec<_> = cuts
            .iter()
            .copied()
            .filter(|(a, b)| {
                let (x, y) = (a.source_range().unwrap_or_default().1, b.source_range().unwrap_or_default().0);
                a.media_id() != b.media_id() || (y - x).abs() > 5.0
            })
            .collect();
        let (cuts, every) = if moves.is_empty() { (cuts, every) } else { (moves, 1) };
        for (n, (_, clip)) in cuts.into_iter().enumerate().filter(|(n, _)| n % every == 0) {
            let Some(&kind) = transitions.get(n / every % transitions.len().max(1)) else { break };
            let duration = 0.35f64.min(clip.duration / 2.0);
            if duration > 0.1 && clip.transition_in.is_none() {
                c.push(Command::SetTransition {
                    clip_id: clip.id.clone(),
                    transition: Some(Transition { kind, duration }),
                });
            }
        }
        if c.is_empty() {
            return Err(bad(if turns.is_empty() {
                "volgens Mijn stijl wil je deze effecten niet; zet daar een regel uit of kies zelf effecten"
            } else {
                "de video is te kort voor automatische effecten"
            }));
        }
        let label = format!("{} effecten geplaatst", c.len());
        self.apply(&label, c).await
    }

    async fn short(&self, i: ShortIn) -> Out {
        if self.draft.is_some() {
            return Err(bad("losse video's kunnen alleen met een plan of op de autopilot worden gemaakt"));
        }
        let base = self.timeline().await?;
        let mut tl = Timeline::new(
            base.settings.width,
            base.settings.height,
            base.settings.fps_num,
            base.settings.fps_den,
        );
        let catalog = projects::catalog(self.app(), &self.project).await?;
        let track = tl.tracks[0].id.clone();
        tl = apply_all(&tl, &self.segments(&tl, &track, &i.segments, &None, 0.0, false).await?, &catalog)?;
        if i.follow_faces {
            self.detect_faces(&tl).await?;
        }
        let r = ReframeIn { width: i.width, height: i.height, follow_faces: i.follow_faces };
        tl = apply_all(&tl, &self.reframe_commands(&tl, &r).await?, &catalog)?;
        let mut note = String::new();
        let habit = self.style.taste.rules.get("captions@tall").and_then(Value::as_str);
        let captions = i.captions.as_deref().or(habit).unwrap_or("karaoke");
        if captions != "none" {
            match self.caption_commands(&tl, captions).await {
                Ok(c) => tl = apply_all(&tl, &c, &catalog)?,
                // A short without speech is still a valid short.
                Err(e) => note = format!(" Zonder ondertiteling: {e}."),
            }
        }
        let seconds = tl.duration();
        let p =
            projects::create_from(self.app(), self.user(), &self.project, &i.title, tl, Actor::Ai).await?;
        self.sign(p.revision).await?;
        self.created.lock().unwrap().push(json!({"id": p.id, "name": p.name, "duration": seconds}));
        say(format!("Project \"{}\" gemaakt van {} s.{note}", p.name, t(seconds)))
    }

    /// Best moments over all footage: (media id, highlight), best first.
    async fn all_best(&self, count: usize, seconds: f64) -> Result<Vec<(String, highlights::Highlight)>> {
        let media: Vec<Media> =
            self.media().await?.into_iter().filter(|m| m.probe.info.kind == MediaKind::Video).collect();
        if media.is_empty() {
            return Err(bad("het project heeft geen video"));
        }
        // The transcript improves the choice but is not required.
        self.ensure(media.iter().map(|m| m.id.clone()).collect(), vec![Stage::Visual, Stage::Transcript])
            .await?;
        let mut all = vec![];
        for m in &media {
            all.extend(self.best(m, count, seconds).await?.into_iter().map(|h| (m.id.clone(), h)));
        }
        all.sort_by(|a, b| b.1.score.total_cmp(&a.1.score));
        all.truncate(count);
        Ok(all)
    }

    async fn make_shorts(&self, i: MakeShortsIn) -> Out {
        if !(1..=20).contains(&i.count) || !(3.0..=180.0).contains(&i.seconds) {
            return Err(bad("maak 1 tot 20 video's van 3 tot 180 seconden"));
        }
        let mut report = String::new();
        let name = projects::load(self.app(), self.user(), &self.project).await?.name;
        for (n, (id, h)) in self.all_best(i.count, i.seconds).await?.into_iter().enumerate() {
            let words: Vec<&str> = h.transcript.split_whitespace().take(6).collect();
            let title = if words.len() < 3 {
                format!("{name} – short {}", n + 1)
            } else {
                format!("{} – {}…", n + 1, words.join(" "))
            };
            let s = ShortIn {
                title,
                segments: vec![Segment { media_id: id, start: h.start, end: h.end }],
                width: 1080,
                height: 1920,
                captions: i.captions.clone(),
                follow_faces: true,
            };
            report += &self.short(s).await?.text;
            report.push('\n');
        }
        say(report)
    }

    async fn auto_highlights(&self, i: AutoHighlightsIn) -> Out {
        if !(3.0..=36_000.0).contains(&i.target_seconds) || !(2.0..=600.0).contains(&i.moment_seconds) {
            return Err(bad("target_seconds moet 3 tot 36000 zijn en moment_seconds 2 tot 600"));
        }
        let moment = i.moment_seconds.min(i.target_seconds);
        let count = (i.target_seconds / moment).round().max(1.0) as usize;
        let mut best = self.all_best(count, moment).await?;
        let media: Vec<Media> =
            self.media().await?.into_iter().filter(|m| m.probe.info.kind == MediaKind::Video).collect();
        // Close with a real ending instead of whatever happened to come last.
        if let Some(m) = media.last().filter(|_| count >= 3) {
            let words = media::words(self.app(), &m.id).await?;
            let own: Vec<_> = best.iter().filter(|b| b.0 == m.id).map(|b| b.1.clone()).collect();
            if let Some(e) = highlights::endings(m.probe.info.duration, &own, &words).into_iter().next() {
                best.retain(|b| {
                    b.0 != m.id || b.1.end <= e.start || (b.1.start < e.start && b.1.end <= e.end)
                });
                best.truncate(count - 1);
                best.push((m.id.clone(), e));
            }
        }
        let order: Vec<String> = media.into_iter().map(|m| m.id).collect();
        best.sort_by(|a, b| {
            let p = |x: &str| order.iter().position(|o| o == x);
            p(&a.0).cmp(&p(&b.0)).then(a.1.start.total_cmp(&b.1.start))
        });
        // Snapping edges to pauses can make neighbours touch or overlap by a moment.
        let mut segments: Vec<Segment> = vec![];
        for (media_id, h) in best {
            match segments.last_mut() {
                Some(l) if l.media_id == media_id && h.start <= l.end => l.end = l.end.max(h.end),
                _ => segments.push(Segment { media_id, start: h.start, end: h.end }),
            }
        }
        self.montage(MontageIn { segments, transition: None, replace: true, exact: false }).await
    }

    // --- checking ------------------------------------------------------------------------------

    /// How the video ends: with which words, and whether that is halfway a sentence.
    async fn closing(&self, tl: &Timeline) -> Result<Option<String>> {
        let catalog = projects::catalog(self.app(), &self.project).await?;
        let voices = captions::voice_clips(tl, &catalog);
        let Some(clip) = voices.into_iter().max_by(|a, b| a.end().total_cmp(&b.end())) else {
            return Ok(None);
        };
        let id = clip.media_id().unwrap_or_default().to_string();
        let words = media::words(self.app(), &id).await?;
        let (from, to) = clip.source_range().unwrap_or_default();
        let Some(last) = speech::last_word(&words, from, to) else { return Ok(None) };
        let cut_off = !speech::ends_sentence(&words, last);
        let warning = if cut_off { "LET OP: de video stopt midden in een zin" } else { "Laatste woorden" };
        let first = last.saturating_sub(11);
        let text = words[first..=last].iter().map(|w| w.text.trim()).collect::<Vec<_>>().join(" ");
        Ok(Some(if self.text_allowed {
            format!("{warning}: \"{text}\" (opname tot {} s).", t(to))
        } else {
            format!("{warning} (opname tot {} s).", t(to))
        }))
    }

    async fn check(&self, i: CheckIn) -> Out {
        let tl = self.timeline().await?;
        let total = tl.duration();
        if total <= 0.0 {
            return say("De tijdlijn is leeg.");
        }
        let half = 0.5 / tl.settings.fps();
        let mut out = vec![format!("Lengte {} s.", t(total))];
        if let Some(want) = i.target_seconds.filter(|w| *w > 0.0) {
            let off = (total - want) / want * 100.0;
            if off.abs() > 25.0 {
                out.push(format!("LET OP: de lengte wijkt {off:.0}% af van de gewenste {} s.", t(want)));
            }
        }
        out.extend(self.closing(&tl).await?);
        // Moments where nothing is visible on any video track.
        let mut spans: Vec<(f64, f64)> = tl
            .clips()
            .filter(|(t, _)| t.kind == TrackKind::Video && !t.hidden)
            .map(|(_, c)| (c.start, c.end()))
            .collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut at = 0.0;
        for (a, b) in spans.iter().chain([&(total, total)]) {
            if a - at > half {
                out.push(format!("LET OP: geen beeld van {} tot {} s.", t(at), t(*a)));
            }
            at = at.max(*b);
        }
        for (_, c) in tl.clips().filter(|(t, c)| t.kind == TrackKind::Video && c.duration < 0.25).take(20) {
            out.push(format!("LET OP: clip {} op {} s duurt maar {} s.", c.id, t(c.start), t(c.duration)));
        }
        let cues = captions::timeline_cues(&tl);
        for c in cues.iter().filter(|c| c.text.chars().count() as f64 / (c.end - c.start) > 30.0).take(10) {
            out.push(format!("LET OP: de ondertitel op {} s is te snel om te lezen.", t(c.start)));
        }
        let n = 12.min((total / 0.5) as usize).max(1);
        let times: Vec<f64> = (0..n).map(|k| total * (k as f64 + 0.5) / n as f64).collect();
        let frames = self.frames(&times, 270).await?;
        for (f, x) in frames.iter().zip(&times) {
            let luma = f
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64)
                .sum::<f64>()
                / (f.w * f.h) as f64;
            if luma < 6.0 {
                out.push(format!("LET OP: het beeld op {} s is bijna zwart.", t(*x)));
            }
        }
        if total <= 3600.0 {
            let processed = tasks::processed_for(self.app(), &self.project, &tl).await?;
            let sources = media::sources(self.app(), &self.project).await?;
            let copy = tl.clone();
            let lufs = self
                .h
                .blocking(move |h| {
                    let file = h.app.cfg.dir("tmp").join(format!("{}.mka", crate::new_id()));
                    let r = audio::mixdown(
                        &h.app.ffmpeg,
                        &copy,
                        &sources,
                        &processed,
                        (0.0, copy.duration()),
                        None,
                        &file,
                        &Default::default(),
                    )
                    .and_then(|_| audio::measure_loudness(&h.app.ffmpeg, &file, ""));
                    std::fs::remove_file(&file).ok();
                    r
                })
                .await?;
            out.push(if lufs <= -70.0 {
                "LET OP: er is geen geluid.".into()
            } else {
                format!("Volume {lufs:.1} LUFS.")
            });
        }
        // A second opinion from the quality-control model, when the user set one up.
        if settings::load(self.app(), self.user()).await?.models.contains_key(&Purpose::QualityControl) {
            if let Some(ai) = settings::model(self.app(), self.user(), Purpose::QualityControl, false).await?
            {
                let mut parts = vec![Part::Text { text: format!(
                    "You review a finished video edit. Findings of automatic checks:\n{}\n\nTimeline:\n{}\nList concrete problems a viewer would notice, with times, or say that it is good. Be brief.",
                    out.join("\n"), self.describe(&tl, 0.0, f64::MAX).await?.chars().take(20_000).collect::<String>()) }];
                if ai.local || ai.privacy.frames {
                    for f in frames.iter().take(8) {
                        parts.push(Part::Image { data: jpeg(f)? });
                    }
                }
                let req = cutline_ai::Request {
                    messages: vec![Message::User { parts }],
                    max_tokens: 4000,
                    ..Default::default()
                };
                match ai.client.chat(&req).await {
                    Ok(r) => {
                        settings::record_usage(self.app(), self.user(), Some(&self.h.task.id), &ai, &r.usage)
                            .await;
                        out.push(format!("Beoordeling: {}", r.text));
                    }
                    Err(e) => {
                        out.push(format!("Het model voor kwaliteitscontrole kon niet worden gebruikt: {e}"))
                    }
                }
            }
        }
        if !out.iter().any(|l| l.starts_with("LET OP")) {
            out.push("Geen technische problemen gevonden.".into());
        }
        say(out.join("\n"))
    }
}

fn jpeg(s: &cutline_media::compose::Sprite) -> Result<String> {
    let rgb: Vec<u8> = s.data.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    let mut out = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80)
        .encode(&rgb, s.w, s.h, image::ExtendedColorType::Rgb8)
        .map_err(anyhow::Error::from)?;
    Ok(STANDARD.encode(out))
}

/// "[12.3-15.8] S1: text" lines, one per sentence or pause.
pub fn transcript_lines(words: &[Word], speakers: Option<&Value>) -> Vec<String> {
    let who = |at: f64| {
        speakers?["turns"].as_array()?.iter().find(|x| {
            x["start"].as_f64().is_some_and(|s| s <= at) && x["end"].as_f64().is_some_and(|e| e >= at)
        })?["speaker"]
            .as_i64()
    };
    let mut out = vec![];
    let mut current: Vec<&Word> = vec![];
    for (i, w) in words.iter().enumerate() {
        current.push(w);
        let gap = words.get(i + 1).is_none_or(|n| n.start - w.end > 0.8);
        if gap || w.text.ends_with(['.', '?', '!']) || current.len() >= 40 {
            let text = current.iter().map(|w| w.text.trim()).collect::<Vec<_>>().join(" ");
            let speaker = who((current[0].start + w.end) / 2.0).map_or(String::new(), |s| format!(" S{s}:"));
            out.push(format!("[{:.1}-{:.1}]{speaker} {text}", current[0].start, w.end));
            current.clear();
        }
    }
    out
}

// --- running a tool without a language model -----------------------------------------------------

#[derive(Debug, Serialize, JsonSchema)]
pub struct ToolInfo {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub edits: bool,
}

async fn list(_: Auth) -> Json<Vec<ToolInfo>> {
    Json(
        SPECS
            .iter()
            .map(|s| ToolInfo {
                name: s.name.into(),
                description: s.description.into(),
                input_schema: (s.schema)(),
                edits: s.edits,
            })
            .collect(),
    )
}

async fn start(
    State(app): State<App>,
    a: Auth,
    Path((id, tool)): Path<(String, String)>,
    Json(input): Json<Value>,
) -> Result<Json<Task>> {
    projects::check_owner(&app, &a.user_id, &id).await?;
    if !SPECS.iter().any(|s| s.name == tool) {
        return Err(crate::error::missing("tool"));
    }
    Ok(Json(
        tasks::create(
            &app,
            &a.user_id,
            Some(&id),
            None,
            tasks::Kind::Tool,
            json!({"tool": tool, "input": input}),
        )
        .await?,
    ))
}

pub async fn run_task(h: &Handle) -> anyhow::Result<Done> {
    let name = h.task.params["tool"].as_str().unwrap_or("").to_string();
    let project = h.task.project_id.clone().unwrap_or_default();
    let revision = || async { projects::load(&h.app, &h.task.user_id, &project).await.map(|p| p.revision) };
    let mut ctx = Ctx::new(h.clone(), project.clone(), None);
    ctx.style = style::load(&h.app, &h.task.user_id).await?;
    let first = revision().await?;
    let out = ctx.call(&name, h.task.params["input"].clone()).await;
    if out.is_error {
        anyhow::bail!("{}", out.text.trim_start_matches("Fout: "));
    }
    let created = ctx.created.lock().unwrap().clone();
    let exports = ctx.exports.lock().unwrap().clone();
    Ok(Done::Completed(json!({
        "text": out.text,
        // Lets the user go back to the situation before this action.
        "first_revision": first,
        "last_revision": revision().await?,
        "projects": created,
        "exports": exports,
        "style": ctx.style.rules,
    })))
}

pub fn routes(api: Api) -> Api {
    let t = "AI-opdrachten";
    api.add::<Empty, Vec<ToolInfo>>(
        "get",
        "/tools",
        Scope::Read,
        t,
        "Montagetools met hun invoerschema",
        &[],
        get(list),
    )
    .add::<Value, Task>(
        "post",
        "/projects/{id}/tools/{tool}",
        Scope::Write,
        t,
        "Eén montagetool uitvoeren, zonder taalmodel",
        &[],
        post(start),
    )
}

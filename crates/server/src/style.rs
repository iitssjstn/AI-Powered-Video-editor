//! The user's own style: habits learned from what they change, and wishes in their own words.
//! Everything stays in the local database; only the rules themselves go along to the AI.

use crate::api::{Api, Binary, Empty, Scope};
use crate::auth::Auth;
use crate::error::{bad, conflict, missing, Result};
use crate::tasks::{self, Kind, Status};
use crate::{media, new_id, now, projects, settings, App};
use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::Json;
use cutline_core::taste::{self, By, Number, Part, Past, Proof, Shape, Signal, Step, Taste, Video};
use cutline_core::{Catalog, Timeline, Word};
use cutline_media::analyze::{AudioAnalysis, Span};
use cutline_media::speech;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as Db;
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;

/// Rules in words that fit in an instruction without drowning it.
const MAX_RULES: i64 = 40;
const MAX_RULE: usize = 200;

// --- what is stored -------------------------------------------------------------------------------

/// What can be wrong with a video.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    CutOff,
    TooManyCuts,
    TooSlow,
    TooBusy,
    TooPlain,
    TooLong,
    TooShort,
    BadEnding,
    WrongParts,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Data {
    /// Version of the project this was learned from.
    revision: i64,
    shape: Option<Shape>,
    kept: Option<f64>,
    signals: Vec<Signal>,
    changes: Vec<String>,
    /// What is said in the parts the user took out or put back.
    removed: Vec<String>,
    added: Vec<String>,
    good: Option<bool>,
    reasons: Vec<Reason>,
    /// What the rating says, and when it was given.
    told: Vec<Signal>,
    told_at: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct LessonRow {
    id: String,
    project_id: String,
    name: String,
    data: Db<Data>,
    created_at: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct RuleRow {
    id: String,
    habit: Option<String>,
    text: String,
    value: Option<Db<Value>>,
    enabled: bool,
    since: i64,
    told: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// From what the user changed or left.
    Learned,
    /// Said during an assignment or in a rating.
    Told,
    /// Typed or set by the user.
    Own,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Rule {
    /// Name of the habit for learned rules, otherwise a unique id.
    pub id: String,
    pub text: String,
    pub origin: Origin,
    pub enabled: bool,
    /// In how many of the latest videos where it could show it was seen.
    pub times: usize,
    pub of: usize,
    /// The number in the rule, when it has one.
    pub value: Option<f64>,
    pub range: Option<Number>,
    #[serde(skip)]
    raw: Option<Value>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Learned {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub at: i64,
    /// Share of the automatic work that was left as it was, 0-1.
    pub kept: Option<f64>,
    /// The rating, when the user gave one.
    pub good: Option<bool>,
    pub reasons: Vec<Reason>,
    /// What the user changed.
    pub changes: Vec<String>,
}

/// Corrected videos that are kept to train a model with.
#[derive(Debug, Serialize, JsonSchema, sqlx::FromRow)]
pub struct Examples {
    pub count: i64,
    pub bytes: i64,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Overview {
    pub learning: bool,
    pub examples: Examples,
    /// Rules the AI and the tools follow, unless they are switched off.
    pub rules: Vec<Rule>,
    /// Seen once. Becomes a rule when it happens again, or when the user confirms it.
    pub noticed: Vec<Rule>,
    /// Newest first.
    pub videos: Vec<Learned>,
}

struct Known {
    /// Newest first.
    lessons: Vec<LessonRow>,
    rows: Vec<RuleRow>,
}

async fn known(app: &App, user: &str) -> Result<Known> {
    let lessons = sqlx::query_as(
        "SELECT id, project_id, name, data, created_at FROM style_lessons WHERE user_id = ? ORDER BY created_at DESC, rowid DESC LIMIT 60",
    )
    .bind(user)
    .fetch_all(&app.db)
    .await?;
    let rows = sqlx::query_as(
        "SELECT id, habit, text, value, enabled, since, told FROM style_rules WHERE user_id = ? ORDER BY created_at, rowid",
    )
    .bind(user)
    .fetch_all(&app.db)
    .await?;
    Ok(Known { lessons, rows })
}

impl Known {
    fn row(&self, habit: &str) -> Option<&RuleRow> {
        self.rows.iter().find(|r| r.habit.as_deref() == Some(habit))
    }

    /// Rules to follow, and what was noticed but is not certain enough yet.
    fn rules(&self) -> (Vec<Rule>, Vec<Rule>) {
        let counts = |s: &Signal, at: i64| at > self.row(&s.habit).map_or(0, |r| r.since);
        let past: Vec<Past> = self
            .lessons
            .iter()
            .map(|l| {
                let seen = l.data.signals.iter().filter(|s| counts(s, l.created_at));
                let told = l.data.told.iter().filter(|s| counts(s, l.data.told_at));
                Past {
                    shape: l.data.shape.unwrap_or(Shape::Wide),
                    signals: seen.chain(told).cloned().collect(),
                }
            })
            .collect();
        let shapes = [Shape::Wide, Shape::Tall].iter().all(|s| past.iter().any(|p| p.shape == *s));
        let found = taste::derive(&past);
        let build = |habit: &str, value: &Value, origin: Origin, enabled: bool| {
            let evidence = found.iter().find(|f| f.habit == habit);
            Some(Rule {
                id: habit.into(),
                text: taste::phrase(habit, value, shapes)?,
                origin,
                enabled,
                times: evidence.map_or(0, |f| f.times),
                of: evidence.map_or(0, |f| f.of),
                value: taste::range(habit).and(value.as_f64()),
                range: taste::range(habit),
                raw: Some(value.clone()),
            })
        };
        let (mut rules, mut noticed) = (vec![], vec![]);
        for r in &self.rows {
            match (&r.habit, &r.value) {
                (None, _) => rules.push(Rule {
                    id: r.id.clone(),
                    text: r.text.clone(),
                    origin: if r.told { Origin::Told } else { Origin::Own },
                    enabled: r.enabled,
                    times: 0,
                    of: 0,
                    value: None,
                    range: None,
                    raw: None,
                }),
                (Some(habit), Some(value)) => rules.extend(build(habit, value, Origin::Own, r.enabled)),
                _ => {}
            }
        }
        for f in &found {
            let row = self.row(&f.habit);
            if row.is_some_and(|r| r.value.is_some()) {
                continue;
            }
            let rated = past.iter().flat_map(|p| &p.signals);
            let told =
                rated.clone().any(|s| s.habit == f.habit && s.proof == Proof::Told && s.value == f.value);
            let origin = if told { Origin::Told } else { Origin::Learned };
            let list = if f.sure { &mut rules } else { &mut noticed };
            list.extend(build(&f.habit, &f.value, origin, row.is_none_or(|r| r.enabled)));
        }
        (rules, noticed)
    }
}

async fn overview(app: &App, user: &str) -> Result<Overview> {
    let known = known(app, user).await?;
    let (rules, noticed) = known.rules();
    let video = |l: LessonRow| Learned {
        id: l.id,
        project_id: l.project_id,
        name: l.name,
        at: l.created_at,
        kept: l.data.0.kept,
        good: l.data.0.good,
        reasons: l.data.0.reasons,
        changes: l.data.0.changes,
    };
    let examples = sqlx::query_as(
        "SELECT count(*) AS count, coalesce(sum(length(data)), 0) AS bytes FROM style_examples WHERE user_id = ?",
    )
    .bind(user)
    .fetch_one(&app.db)
    .await?;
    Ok(Overview {
        examples,
        learning: settings::load(app, user).await?.learning,
        rules,
        noticed,
        videos: known.lessons.into_iter().map(video).collect(),
    })
}

// --- using it -------------------------------------------------------------------------------------

/// The rules in force, for the AI and for the tools.
#[derive(Debug, Clone, Default)]
pub struct Style {
    pub taste: Taste,
    /// In words, in the order they are shown to the AI.
    pub rules: Vec<String>,
    ids: Vec<String>,
    /// Exact setting of a tool that belongs to a rule.
    hints: Vec<Option<String>>,
    /// What the user changed in the latest videos: in general, and with quotes from transcripts.
    recent: Vec<(String, String)>,
}

pub async fn load(app: &App, user: &str) -> Result<Style> {
    let known = known(app, user).await?;
    let rules: Vec<Rule> = known.rules().0.into_iter().filter(|r| r.enabled).collect();
    let recent = known.lessons.iter().filter_map(|l| {
        let d = &l.data.0;
        let quotes = |what: &str, list: &[String]| match list {
            [] => String::new(),
            _ => format!(" {what}: \"{}\".", list.join("\" / \"")),
        };
        let mut changes = d.changes.clone();
        if !d.reasons.is_empty() {
            let names = json!(d.reasons).to_string().replace(['[', ']', '"'], "").replace(',', ", ");
            changes.push(format!("complaints: {names}"));
        }
        let said = quotes("Took out", &d.removed) + &quotes("Put back", &d.added);
        (!changes.is_empty() || !said.is_empty()).then(|| (changes.join("; "), said))
    });
    Ok(Style {
        recent: recent.take(3).collect(),
        taste: Taste::new(rules.iter().filter_map(|r| Some((r.id.clone(), r.raw.clone()?))).collect()),
        hints: rules
            .iter()
            .map(|r| {
                r.raw
                    .as_ref()?
                    .as_str()
                    .filter(|_| r.id.starts_with("captions@"))
                    .map(|v| format!("captions: {v}"))
            })
            .collect(),
        ids: rules.iter().map(|r| r.id.clone()).collect(),
        rules: rules.into_iter().map(|r| r.text).collect(),
    })
}

impl Style {
    /// Part of the first message to the AI. `quotes` says whether transcripts may be sent.
    pub fn prompt(&self, quotes: bool) -> String {
        let mut out = String::new();
        if !self.rules.is_empty() {
            out += "What this user likes:\n";
            for (n, (r, hint)) in self.rules.iter().zip(&self.hints).enumerate() {
                let hint = hint.as_ref().map_or(String::new(), |h| format!(" ({h})"));
                out += &format!("{}. {r}{hint}\n", n + 1);
            }
        }
        if !self.recent.is_empty() {
            out += "What this user changed after your latest videos, newest first:\n";
            for (changes, said) in &self.recent {
                out += &format!("- {changes}.{}\n", if quotes { said } else { "" });
            }
        }
        if out.is_empty() {
            return out;
        }
        format!("<style>\n{out}</style>\n\n")
    }
}

/// Keeps a wish in words. The same wish twice is one rule.
async fn add_rule(app: &App, user: &str, text: &str, told: bool) -> Result<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() || text.chars().count() > MAX_RULE {
        return Err(bad(format!("een regel is 1 tot {MAX_RULE} tekens lang")));
    }
    let known = known(app, user).await?;
    let plain = |s: &str| s.to_lowercase().replace(|c: char| !c.is_alphanumeric(), "");
    if let Some(r) = known.rows.iter().find(|r| r.habit.is_none() && plain(&r.text) == plain(&text)) {
        sqlx::query("UPDATE style_rules SET enabled = 1 WHERE id = ?").bind(&r.id).execute(&app.db).await?;
        return Ok(r.text.clone());
    }
    if known.rows.iter().filter(|r| r.habit.is_none()).count() as i64 >= MAX_RULES {
        return Err(bad(format!("er zijn al {MAX_RULES} eigen regels; haal er eerst een weg")));
    }
    sqlx::query("INSERT INTO style_rules (id, user_id, text, told, created_at) VALUES (?,?,?,?,?)")
        .bind(new_id())
        .bind(user)
        .bind(&text)
        .bind(told)
        .bind(now())
        .execute(&app.db)
        .await?;
    Ok(text)
}

/// Used by the AI when someone tells it what they always want. `replaces` is the number of a rule
/// as shown in the instruction.
pub async fn remember(
    app: &App,
    user: &str,
    style: &Style,
    text: &str,
    replaces: Option<usize>,
) -> Result<String> {
    if let Some(id) = replaces.and_then(|n| style.ids.get(n.checked_sub(1)?)) {
        let own = known(app, user).await?.rows.iter().any(|r| r.id == *id && r.habit.is_none());
        if own {
            sqlx::query("DELETE FROM style_rules WHERE id = ?").bind(id).execute(&app.db).await?;
        } else {
            override_habit(app, user, id, None, false).await?;
        }
    }
    let text = add_rule(app, user, text, true).await?;
    app.emit(user, "style.updated", json!({"learned": []}));
    Ok(text)
}

/// Sentences in an instruction that are clearly meant for every video from now on.
pub fn wishes(prompt: &str) -> Vec<String> {
    const MARKS: [&str; 6] =
        ["voortaan", "vanaf nu", "onthoud dat", "onthoud:", "from now on", "remember that i"];
    let chars: Vec<char> = prompt.chars().collect();
    let mut sentences = vec![String::new()];
    for (i, c) in chars.iter().enumerate() {
        let ends = ".!?;".contains(*c) && chars.get(i + 1).is_none_or(|n| n.is_whitespace());
        if ends || *c == '\n' {
            sentences.push(String::new());
        } else if let Some(s) = sentences.last_mut() {
            s.push(*c);
        }
    }
    let tidy = |s: &String| {
        let low = s.to_lowercase();
        MARKS.iter().find(|m| low.contains(*m))?;
        // Only when lowering the case left every character in its place.
        let start = low.find("onthoud:").map_or(0, |i| i + "onthoud:".len());
        let text = s.get(start..)?.trim();
        let mut letters = text.chars();
        let text: String = letters.next()?.to_uppercase().chain(letters).collect();
        (8..MAX_RULE).contains(&text.chars().count()).then(|| text + ".")
    };
    sentences.iter().filter_map(tidy).collect()
}

/// Saves the wishes in an instruction and gives them back.
pub async fn hear(app: &App, user: &str, prompt: &str) -> Vec<String> {
    let mut out = vec![];
    for w in wishes(prompt) {
        match add_rule(app, user, &w, true).await {
            Ok(text) => out.push(text),
            Err(e) => tracing::warn!("wish: {e}"),
        }
    }
    out
}

// --- learning -------------------------------------------------------------------------------------

/// An automatic version and the one before it.
struct Edit {
    by: By,
    before: Arc<Timeline>,
    after: Arc<Timeline>,
    /// Their version numbers.
    from: i64,
    to: i64,
}

struct Episode {
    /// First automatic version of this video.
    start: i64,
    edits: Vec<Edit>,
    /// Habits the first edit worked with. Unknown for videos from before they were kept.
    taste: Option<Taste>,
}

#[derive(sqlx::FromRow)]
struct Version {
    id: i64,
    parent: Option<i64>,
    label: String,
    task_id: Option<String>,
    taste: Option<Db<Taste>>,
}

/// The automatic versions that belong to the video as it was at `until`: everything since the last
/// time it was put together from scratch. Versions that were undone are included, because undoing
/// says something too.
async fn episode(app: &App, project: &str, until: i64) -> Result<Option<Episode>> {
    let versions: Vec<Version> = sqlx::query_as(
        "SELECT id, parent, label, task_id, taste FROM revisions WHERE project_id = ? AND actor = 'ai' AND created_at <= ? ORDER BY id DESC LIMIT 60",
    )
    .bind(project)
    .bind(until)
    .fetch_all(&app.db)
    .await?;
    let catalog = projects::catalog(app, project).await?;
    let mut list = vec![];
    let mut built = false;
    // What one step ends with is usually where the next begins, and a long video is a lot of data.
    let mut loaded: HashMap<i64, Arc<Timeline>> = HashMap::new();
    for v in versions {
        let Some(parent) = v.parent else { continue };
        for id in [parent, v.id] {
            if let std::collections::hash_map::Entry::Vacant(e) = loaded.entry(id) {
                // Old versions are thrown away after a while.
                if let Ok((t, _)) = projects::revision(app, project, id).await {
                    e.insert(Arc::new(t));
                }
            }
        }
        let (Some(before), Some(after)) = (loaded.get(&parent).cloned(), loaded.get(&v.id).cloned()) else {
            continue;
        };
        built = projects::BUILT.contains(&v.label.as_str()) || taste::rebuilt(&before, &after, &catalog);
        list.push((v, before, after));
        if built {
            break;
        }
    }
    list.reverse();
    let Some((first, ..)) = list.first() else { return Ok(None) };
    let (start, root) = (first.id, first.task_id.clone());
    let taste = first.taste.as_ref().map(|t| t.0.clone());
    let kind: Option<Kind> =
        sqlx::query_scalar("SELECT kind FROM tasks WHERE id = ?").bind(&root).fetch_optional(&app.db).await?;
    let edits = list.into_iter().enumerate().map(|(i, (v, before, after))| {
        // The first assignment is the AI's own idea of a good video. What was asked for after
        // that, and every quick action, is what the user wants.
        let own = match kind {
            Some(Kind::Tool) => i == 0 && built,
            _ => v.task_id.is_none() || v.task_id == root,
        };
        let (from, to) = (v.parent.unwrap_or_default(), v.id);
        Edit { by: if own { By::Ai } else { By::Asked }, before, after, from, to }
    });
    Ok(Some(Episode { start, edits: edits.collect(), taste }))
}

/// Compares the video as the AI made it with `end`, which is version `revision`.
fn study(
    e: &Episode,
    (revision, end): (i64, &Timeline),
    catalog: &Catalog,
    quiet: &HashMap<Uuid, Vec<Span>>,
) -> Option<taste::Lesson> {
    let mut steps: Vec<Step> = vec![];
    for (i, edit) in e.edits.iter().enumerate() {
        // Whatever happened in between was done by the user, undoing included.
        if let Some(last) = i.checked_sub(1).map(|i| &e.edits[i]).filter(|l| l.to != edit.from) {
            steps.push(Step { by: By::User, before: &last.after, after: &edit.before });
        }
        steps.push(Step { by: edit.by, before: &edit.before, after: &edit.after });
    }
    if let Some(last) = e.edits.last().filter(|l| l.to != revision) {
        steps.push(Step { by: By::User, before: &last.after, after: end });
    }
    let pause = |media: Uuid, at: f64| {
        let span = quiet.get(&media)?.iter().find(|s| s.start <= at && at < s.end)?;
        Some(span.end - span.start)
    };
    let taste = e.taste.clone().unwrap_or_default();
    let mut lesson = taste::compare(&Video { steps: &steps, media: catalog, taste: &taste, pause: &pause })?;
    if e.taste.is_none() {
        // A number only means something compared to the one the tools worked with.
        lesson.signals.retain(|s| !s.value.is_number());
    }
    Some(lesson)
}

/// What is said in the longest of these parts.
fn quotes(parts: &[Part], words: &HashMap<Uuid, Vec<Word>>) -> Vec<String> {
    let mut parts: Vec<&Part> = parts.iter().collect();
    parts.sort_by(|a, b| (b.to - b.from).total_cmp(&(a.to - a.from)));
    let said = |p: &Part| {
        let inside = |w: &&Word| (p.from..p.to).contains(&((w.start + w.end) / 2.0));
        let text: Vec<&str> = words.get(&p.media)?.iter().filter(inside).map(|w| w.text.trim()).collect();
        let text: String = text.join(" ").chars().take(160).collect();
        (!text.is_empty()).then_some(text)
    };
    parts.into_iter().filter_map(said).take(4).collect()
}

async fn lesson(app: &App, id: &str) -> Result<Option<Data>> {
    let d: Option<Db<Data>> = sqlx::query_scalar("SELECT data FROM style_lessons WHERE id = ?")
        .bind(id)
        .fetch_optional(&app.db)
        .await?;
    Ok(d.map(|d| d.0))
}

async fn save_lesson(app: &App, user: &str, project: &str, id: &str, d: &Data) -> Result<()> {
    // The moment stays that of the first time, so the order of the videos does not change.
    sqlx::query(
        "INSERT INTO style_lessons (id, user_id, project_id, name, data, created_at)
         VALUES (?1, ?2, ?3, coalesce((SELECT name FROM projects WHERE id = ?3), ''), ?4, ?5)
         ON CONFLICT (id) DO UPDATE SET name = excluded.name, data = excluded.data",
    )
    .bind(id)
    .bind(user)
    .bind(project)
    .bind(Db(d))
    .bind(now())
    .execute(&app.db)
    .await?;
    Ok(())
}

/// Keeps the video as the AI made it and as the user left it, with all that is known about the
/// recordings. The recordings themselves are not copied.
async fn keep(app: &App, user: &str, project: &str, id: &str, e: &Episode, revision: i64) -> Result<()> {
    let kept: Option<i64> = sqlx::query_scalar("SELECT revision FROM style_examples WHERE id = ?")
        .bind(id)
        .fetch_optional(&app.db)
        .await?;
    // Up to the first moment someone else had a say in it.
    let Some(made) = e.edits.iter().take_while(|e| e.by == By::Ai).last() else { return Ok(()) };
    if kept == Some(revision) {
        return Ok(());
    }
    let (end, _) = projects::revision(app, project, revision).await?;
    let (was, is) = (made.after.media_ids(), end.media_ids());
    if is.is_empty() {
        return Ok(());
    }
    let mut recordings = vec![];
    for m in media::of_project(app, project)
        .await?
        .iter()
        .filter(|m| was.contains(&m.uuid()) || is.contains(&m.uuid()))
    {
        recordings.push(json!({
            "id": m.id,
            "info": m.probe.info,
            "words": media::words(app, &m.id).await?,
            "audio": media::analysis::<Value>(app, &m.id, "audio").await?,
            "visual": media::analysis::<Value>(app, &m.id, "visual").await?,
        }));
    }
    let data = json!({"made": *made.after, "final": end, "recordings": recordings});
    sqlx::query(
        "INSERT INTO style_examples (id, user_id, revision, data, created_at) VALUES (?,?,?,?,?)
         ON CONFLICT (id) DO UPDATE SET revision = excluded.revision, data = excluded.data",
    )
    .bind(id)
    .bind(user)
    .bind(revision)
    .bind(Db(data))
    .bind(now())
    .execute(&app.db)
    .await?;
    Ok(())
}

/// Learns from a version the user is happy with, because it is exported or approved. `until` is
/// when that version was chosen. Nothing happens when there is no automatic work in the project.
pub async fn learn(app: &App, user: &str, project: &str, revision: i64, until: i64) -> Result<()> {
    let prefs = settings::load(app, user).await?;
    if !prefs.learning {
        return Ok(());
    }
    let Some(e) = episode(app, project, until).await? else { return Ok(()) };
    let id = format!("{project}:{}", e.start);
    if prefs.examples {
        keep(app, user, project, &id, &e, revision).await?;
    }
    let old = lesson(app, &id).await?.unwrap_or_default();
    if old.kept.is_some() && old.revision == revision {
        return Ok(());
    }
    let (end, _) = projects::revision(app, project, revision).await?;
    let catalog = projects::catalog(app, project).await?;
    let (mut quiet, mut words) = (HashMap::new(), HashMap::new());
    for id in catalog.keys() {
        let spoken = media::words(app, &id.to_string()).await?;
        if let Some(a) = media::analysis::<AudioAnalysis>(app, &id.to_string(), "audio").await? {
            quiet.insert(*id, speech::pauses(&a, &spoken));
        }
        words.insert(*id, spoken);
    }
    let found = tokio::task::spawn_blocking(move || study(&e, (revision, &end), &catalog, &quiet));
    let Some(l) = found.await.map_err(anyhow::Error::from)? else { return Ok(()) };
    let before = load(app, user).await?.rules;
    let data = Data {
        revision,
        shape: Some(l.shape),
        kept: l.kept,
        removed: quotes(&l.removed, &words),
        added: quotes(&l.added, &words),
        signals: l.signals,
        changes: l.changes,
        ..old
    };
    save_lesson(app, user, project, &id, &data).await?;
    let after = load(app, user).await?.rules;
    let learned: Vec<&String> = after.iter().filter(|r| !before.contains(r)).collect();
    app.emit(user, "style.updated", json!({"learned": learned}));
    Ok(())
}

/// Learning never keeps anyone waiting.
pub fn learn_later(app: &App, user: &str, project: &str, revision: i64, until: i64) {
    let (app, user, project) = (app.clone(), user.to_string(), project.to_string());
    tokio::spawn(async move {
        if let Err(e) = learn(&app, &user, &project, revision, until).await {
            tracing::warn!("learning from {project}: {e}");
        }
    });
}

// --- the user's say -------------------------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rating {
    pub good: bool,
    /// What was wrong, when it was not good.
    #[serde(default)]
    pub reasons: Vec<Reason>,
    /// Kept as a rule in the user's own words.
    #[serde(default)]
    pub note: String,
}

/// What complaints say about the habits the video was made with.
fn complaints(reasons: &[Reason], used: &Taste) -> Vec<Signal> {
    let near = |v: f64| json!((v * 100.0).round() / 100.0);
    let list = reasons.iter().flat_map(|r| match r {
        Reason::CutOff => vec![("after", near(used.after + 0.15)), ("before", near(used.before + 0.05))],
        Reason::TooManyCuts => vec![("pace", json!("calm")), ("pause", near(used.pause + 0.4))],
        Reason::TooSlow => vec![("pace", json!("fast")), ("pause", near((used.pause - 0.3).max(0.3)))],
        Reason::TooBusy => vec![("effects", json!(if used.spacing >= 2.0 { "none" } else { "fewer" }))],
        Reason::TooPlain => vec![("effects", json!("more"))],
        Reason::TooLong => vec![("length", json!(0.8))],
        Reason::TooShort => vec![("length", json!(1.2))],
        Reason::BadEnding => vec![("ending", json!("care"))],
        Reason::WrongParts => vec![],
    });
    list.map(|(habit, value)| Signal { habit: habit.into(), value, proof: Proof::Told }).collect()
}

async fn rate(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
    Json(r): Json<Rating>,
) -> Result<Json<Overview>> {
    let user = &a.user_id;
    let t = tasks::load(&app, user, &id).await?;
    if !matches!(t.kind, Kind::Ai | Kind::Tool) || t.status != Status::Completed {
        return Err(conflict("alleen een afgeronde opdracht kan worden beoordeeld"));
    }
    // An assignment can also have made a separate project, such as a short.
    let made: Option<(String, Option<Db<Taste>>)> =
        sqlx::query_as("SELECT project_id, taste FROM revisions WHERE task_id = ? ORDER BY id LIMIT 1")
            .bind(&id)
            .fetch_optional(&app.db)
            .await?;
    let used = match made.as_ref().and_then(|m| m.1.as_ref()) {
        Some(t) => t.0.clone(),
        None => load(&app, user).await?.taste,
    };
    let project = made.as_ref().map(|m| m.0.clone()).or(t.project_id.clone()).unwrap_or_default();
    let start = match &made {
        Some(_) => episode(&app, &project, t.finished_at.unwrap_or_else(now)).await?.map(|e| e.start),
        None => None,
    };
    if r.good && start.is_some() {
        let p = projects::load(&app, user, &project).await?;
        learn(&app, user, &project, p.revision, now()).await?;
    }
    if !r.note.trim().is_empty() {
        add_rule(&app, user, &r.note, true).await?;
    }
    let key = start.map_or(format!("task:{id}"), |s| format!("{project}:{s}"));
    let reasons = if r.good { vec![] } else { r.reasons };
    let old = lesson(&app, &key).await?.unwrap_or_default();
    let told = complaints(&reasons, &used);
    let data = Data { good: Some(r.good), reasons, told, told_at: now(), ..old };
    save_lesson(&app, user, &project, &key, &data).await?;
    sqlx::query("UPDATE tasks SET result = json_set(coalesce(result, '{}'), '$.rating', ?) WHERE id = ?")
        .bind(if r.good { "good" } else { "bad" })
        .bind(&id)
        .execute(&app.db)
        .await?;
    app.emit(user, "task.updated", json!(tasks::load(&app, user, &id).await?));
    app.emit(user, "style.updated", json!({"learned": []}));
    Ok(Json(overview(&app, user).await?))
}

async fn show(State(app): State<App>, a: Auth) -> Result<Json<Overview>> {
    Ok(Json(overview(&app, &a.user_id).await?))
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NewRule {
    pub text: String,
}

async fn create(State(app): State<App>, a: Auth, Json(r): Json<NewRule>) -> Result<Json<Overview>> {
    add_rule(&app, &a.user_id, &r.text, false).await?;
    Ok(Json(overview(&app, &a.user_id).await?))
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RuleChange {
    /// Only for rules in words.
    pub text: Option<String>,
    /// Switches a rule on or off. On also confirms something that was only noticed.
    pub enabled: Option<bool>,
    /// Only for rules with a number.
    pub value: Option<f64>,
}

/// The user's decision about a habit goes before what is learned. Without `value` the learned
/// value stays.
async fn override_habit(
    app: &App,
    user: &str,
    habit: &str,
    value: Option<Value>,
    enabled: bool,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO style_rules (id, user_id, habit, value, enabled, created_at) VALUES (?,?,?,?,?,?)
         ON CONFLICT (user_id, habit) DO UPDATE SET value = coalesce(excluded.value, value), enabled = excluded.enabled",
    )
    .bind(new_id())
    .bind(user)
    .bind(habit)
    .bind(value.map(Db))
    .bind(enabled)
    .bind(now())
    .execute(&app.db)
    .await?;
    Ok(())
}

async fn change(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
    Json(c): Json<RuleChange>,
) -> Result<Json<Overview>> {
    let user = &a.user_id;
    let (rules, noticed) = known(&app, user).await?.rules();
    let sure = rules.iter().any(|r| r.id == id);
    let rule = rules.into_iter().chain(noticed).find(|r| r.id == id).ok_or_else(|| missing("regel"))?;
    let enabled = c.enabled.unwrap_or(rule.enabled || c.value.is_some());
    let Some(raw) = rule.raw else {
        let text = c.text.as_deref().map(str::trim).unwrap_or(&rule.text);
        if text.is_empty() || text.chars().count() > MAX_RULE {
            return Err(bad(format!("een regel is 1 tot {MAX_RULE} tekens lang")));
        }
        sqlx::query("UPDATE style_rules SET text = ?, enabled = ? WHERE id = ? AND user_id = ?")
            .bind(text)
            .bind(enabled)
            .bind(&id)
            .bind(user)
            .execute(&app.db)
            .await?;
        return Ok(Json(overview(&app, user).await?));
    };
    if c.text.is_some() {
        return Err(bad("deze regel heeft Cutline zelf geleerd; zet hem uit en voeg je eigen regel toe"));
    }
    let value = match (c.value, rule.range) {
        (Some(v), Some(r)) if (r.min..=r.max).contains(&v) => Some(json!(v)),
        (Some(_), _) => return Err(bad("dit getal kan niet bij deze regel")),
        // Confirmed before it was seen often enough.
        (None, _) => (!sure).then_some(raw),
    };
    override_habit(&app, user, &id, value, enabled).await?;
    Ok(Json(overview(&app, user).await?))
}

/// Forgets a rule. What was learned about a habit before now no longer counts.
async fn forget(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Overview>> {
    let user = &a.user_id;
    let (rules, noticed) = known(&app, user).await?.rules();
    let rule = rules.into_iter().chain(noticed).find(|r| r.id == id).ok_or_else(|| missing("regel"))?;
    if rule.raw.is_none() {
        sqlx::query("DELETE FROM style_rules WHERE id = ? AND user_id = ?")
            .bind(&id)
            .bind(user)
            .execute(&app.db)
            .await?;
    } else {
        override_habit(&app, user, &id, None, true).await?;
        sqlx::query("UPDATE style_rules SET value = NULL, since = ? WHERE user_id = ? AND habit = ?")
            .bind(now())
            .bind(user)
            .bind(&id)
            .execute(&app.db)
            .await?;
    }
    Ok(Json(overview(&app, user).await?))
}

async fn forget_all(State(app): State<App>, a: Auth) -> Result<Json<Overview>> {
    for table in ["style_lessons", "style_rules", "style_examples"] {
        sqlx::query(&format!("DELETE FROM {table} WHERE user_id = ?"))
            .bind(&a.user_id)
            .execute(&app.db)
            .await?;
    }
    Ok(Json(overview(&app, &a.user_id).await?))
}

/// All examples in one file, oldest first, with the user's rating when there is one.
async fn download_examples(State(app): State<App>, a: Auth) -> Result<Response> {
    let rows: Vec<(String, i64, Option<String>)> = sqlx::query_as(
        "SELECT e.data, e.created_at, l.data FROM style_examples e LEFT JOIN style_lessons l ON l.id = e.id
         WHERE e.user_id = ? ORDER BY e.created_at, e.rowid",
    )
    .bind(&a.user_id)
    .fetch_all(&app.db)
    .await?;
    let mut body = String::from("{\"format\":1,\"examples\":[");
    for (i, (data, at, lesson)) in rows.iter().enumerate() {
        let lesson: Data = lesson.as_deref().and_then(|l| serde_json::from_str(l).ok()).unwrap_or_default();
        let about = json!({"at": at, "kept": lesson.kept, "good": lesson.good, "reasons": lesson.reasons});
        let comma = if i > 0 { "," } else { "" };
        body += &format!("{comma}\n{{\"about\":{about},\"video\":{data}}}");
    }
    body += "\n]}\n";
    let headers = [
        (header::CONTENT_TYPE, "application/json"),
        (header::CONTENT_DISPOSITION, "attachment; filename=\"cutline-lesmateriaal.json\""),
    ];
    Ok((headers, body).into_response())
}

async fn forget_examples(State(app): State<App>, a: Auth) -> Result<Json<Overview>> {
    sqlx::query("DELETE FROM style_examples WHERE user_id = ?").bind(&a.user_id).execute(&app.db).await?;
    Ok(Json(overview(&app, &a.user_id).await?))
}

pub fn routes(api: Api) -> Api {
    use Scope::*;
    let t = "Mijn stijl";
    api.add::<Empty, Overview>("get", "/style", Read, t, "Wat Cutline over je stijl weet", &[], get(show))
        .add::<Empty, Overview>("delete", "/style", Write, t, "Alles vergeten", &[], delete(forget_all))
        .add::<NewRule, Overview>(
            "post",
            "/style/rules",
            Write,
            t,
            "Eigen regel toevoegen",
            &[],
            post(create),
        )
        .add::<RuleChange, Overview>(
            "put",
            "/style/rules/{id}",
            Write,
            t,
            "Regel aanpassen, aan- of uitzetten, of een vermoeden bevestigen",
            &[],
            put(change),
        )
        .add::<Empty, Overview>(
            "delete",
            "/style/rules/{id}",
            Write,
            t,
            "Regel vergeten",
            &[],
            delete(forget),
        )
        .add::<Empty, Binary>(
            "get",
            "/style/examples",
            Read,
            t,
            "Bewaarde montages downloaden, om een eigen model mee te trainen",
            &[],
            get(download_examples),
        )
        .add::<Empty, Overview>(
            "delete",
            "/style/examples",
            Write,
            t,
            "Bewaarde montages wissen",
            &[],
            delete(forget_examples),
        )
        .add::<Rating, Overview>(
            "post",
            "/tasks/{id}/rating",
            Write,
            t,
            "Een AI-opdracht beoordelen",
            &[],
            post(rate),
        )
}

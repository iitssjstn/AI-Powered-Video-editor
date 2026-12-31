//! Per-user preferences, AI providers and montage profiles.

use crate::api::{Api, Empty, Scope};
use crate::auth::Auth;
use crate::error::{bad, missing, Result};
use crate::{new_id, now, App};
use axum::extract::{Path, State};
use axum::routing::{delete, get, post};
use axum::Json;
use cutline_ai::{pricing, Client, ModelInfo, Price, ProviderKind, Usage};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as Db;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    /// Editing decisions: the agent itself. Also used when another purpose has no model.
    Editing,
    /// Describing scenes during analysis.
    VideoAnalysis,
    /// Looking at individual frames for the agent.
    ImageRecognition,
    /// Finding important moments in what is said.
    AudioAnalysis,
    /// Speech to text. Local Whisper when not set.
    Transcription,
    /// Reviewing the finished edit.
    QualityControl,
}

impl Purpose {
    fn key(self) -> &'static str {
        match self {
            Self::Editing => "editing",
            Self::VideoAnalysis => "video_analysis",
            Self::ImageRecognition => "image_recognition",
            Self::AudioAnalysis => "audio_analysis",
            Self::Transcription => "transcription",
            Self::QualityControl => "quality_control",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelChoice {
    pub provider_id: String,
    pub model: String,
}

/// What may be sent to AI providers outside this computer or local network.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Privacy {
    /// Never contact an external provider.
    pub local_only: bool,
    pub transcripts: bool,
    pub frames: bool,
    pub audio: bool,
}

impl Default for Privacy {
    fn default() -> Self {
        Self { local_only: false, transcripts: true, frames: false, audio: false }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub models: HashMap<Purpose, ModelChoice>,
    pub privacy: Privacy,
    /// Local Whisper size: tiny, base, small, medium, large-v3 or large-v3-turbo.
    pub whisper_model: String,
    /// Action name to key combination.
    pub shortcuts: HashMap<String, String>,
    /// dark, light or system.
    pub theme: String,
    /// Learn from what the user changes about automatic edits. Stays on this computer.
    pub learning: bool,
    /// Also keep corrected videos whole, as examples for a model of the user's own.
    pub examples: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            models: HashMap::new(),
            privacy: Privacy::default(),
            whisper_model: "small".into(),
            shortcuts: HashMap::new(),
            theme: "dark".into(),
            learning: true,
            examples: true,
        }
    }
}

pub const WHISPER: [&str; 6] = ["tiny", "base", "small", "medium", "large-v3", "large-v3-turbo"];

pub async fn load(app: &App, user: &str) -> Result<Settings> {
    let s: String =
        sqlx::query_scalar("SELECT settings FROM users WHERE id = ?").bind(user).fetch_one(&app.db).await?;
    Ok(serde_json::from_str(&s).unwrap_or_default())
}

async fn get_settings(State(app): State<App>, a: Auth) -> Result<Json<Settings>> {
    Ok(Json(load(&app, &a.user_id).await?))
}

async fn put_settings(State(app): State<App>, a: Auth, Json(s): Json<Settings>) -> Result<Json<Settings>> {
    if !WHISPER.contains(&s.whisper_model.as_str()) {
        return Err(bad(format!("kies een Whisper-model uit {WHISPER:?}")));
    }
    if !["dark", "light", "system"].contains(&s.theme.as_str()) {
        return Err(bad("het thema moet dark, light of system zijn"));
    }
    for c in s.models.values() {
        provider(&app, &a.user_id, &c.provider_id).await?;
    }
    sqlx::query("UPDATE users SET settings = ? WHERE id = ?")
        .bind(Db(&s))
        .bind(a.user_id)
        .execute(&app.db)
        .await?;
    Ok(Json(s))
}

// --- providers ---------------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
struct ProviderRow {
    id: String,
    name: String,
    kind: String,
    base_url: String,
    key_encrypted: Option<String>,
    prices: Db<HashMap<String, Price>>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ProviderView {
    pub id: String,
    pub name: String,
    pub kind: ProviderKind,
    pub base_url: String,
    pub has_key: bool,
    /// Runs on this computer or the local network.
    pub local: bool,
    /// US dollars per million tokens, per model.
    pub prices: HashMap<String, Price>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderInput {
    pub name: String,
    pub kind: ProviderKind,
    /// Leave empty for the provider's own address.
    #[serde(default)]
    pub base_url: String,
    /// Omit to keep the stored key.
    pub api_key: Option<String>,
    #[serde(default)]
    pub prices: HashMap<String, Price>,
}

impl ProviderRow {
    fn kind(&self) -> ProviderKind {
        serde_json::from_value(json!(self.kind)).unwrap_or(ProviderKind::Custom)
    }
    fn view(self) -> ProviderView {
        ProviderView {
            kind: self.kind(),
            local: is_local(&self.base_url),
            has_key: self.key_encrypted.is_some(),
            id: self.id,
            name: self.name,
            base_url: self.base_url,
            prices: self.prices.0,
        }
    }
    fn client(&self, app: &App, model: &str) -> Result<Client> {
        let key = self.key_encrypted.as_deref().map(|k| app.vault.open_secret(k)).transpose()?;
        Client::new(self.kind(), Some(&self.base_url), key, model).map_err(|e| bad(e.to_string()))
    }
}

pub fn is_private(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v) => {
            v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || (v.octets()[0] == 100 && v.octets()[1] & 0xc0 == 64)
        }
        std::net::IpAddr::V6(v) => {
            v.to_ipv4_mapped().is_some_and(|m| is_private(m.into()))
                || v.is_loopback()
                || v.is_unspecified()
                || v.is_unique_local()
                || v.is_unicast_link_local()
        }
    }
}

/// True only for addresses that certainly stay on this machine or network.
fn is_local(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url) else { return false };
    let host = u.host_str().unwrap_or("").trim_matches(['[', ']']);
    host == "localhost" || host.parse().is_ok_and(is_private)
}

async fn provider(app: &App, user: &str, id: &str) -> Result<ProviderRow> {
    sqlx::query_as(
        "SELECT id, name, kind, base_url, key_encrypted, prices FROM providers WHERE id = ? AND user_id = ?",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| missing("AI-provider"))
}

async fn list_providers(State(app): State<App>, a: Auth) -> Result<Json<Vec<ProviderView>>> {
    let rows: Vec<ProviderRow> = sqlx::query_as("SELECT id, name, kind, base_url, key_encrypted, prices FROM providers WHERE user_id = ? ORDER BY created_at")
        .bind(a.user_id).fetch_all(&app.db).await?;
    Ok(Json(rows.into_iter().map(ProviderRow::view).collect()))
}

async fn save_provider(app: &App, user: &str, id: Option<String>, p: ProviderInput) -> Result<ProviderView> {
    let base = if p.base_url.trim().is_empty() { p.kind.default_url() } else { p.base_url.trim() }
        .trim_end_matches('/')
        .to_string();
    let url = reqwest::Url::parse(&base)
        .map_err(|_| bad("vul een volledig adres in, zoals http://localhost:11434/v1"))?;
    if !["http", "https"].contains(&url.scheme()) || !url.username().is_empty() {
        return Err(bad("het adres moet met http:// of https:// beginnen"));
    }
    let old = match &id {
        Some(i) => Some(provider(app, user, i).await?),
        None => None,
    };
    let key = match p.api_key.as_deref().map(str::trim) {
        Some("") => None,
        Some(k) => Some(app.vault.seal(k)?),
        // A stored key must not follow the provider to a different address.
        None => old.as_ref().filter(|o| o.base_url == base).and_then(|o| o.key_encrypted.clone()),
    };
    if key.is_some() && url.scheme() == "http" && !is_local(&base) {
        return Err(bad("een API-key mag alleen via https:// of naar een lokaal adres"));
    }
    if p.kind.needs_key() && key.is_none() {
        return Err(bad("deze provider heeft een API-key nodig"));
    }
    let created = old.is_none();
    let id = id.unwrap_or_else(new_id);
    let kind = json!(p.kind).as_str().unwrap_or("custom").to_string();
    if created {
        sqlx::query("INSERT INTO providers (name, kind, base_url, key_encrypted, prices, id, user_id, created_at) VALUES (?,?,?,?,?,?,?,?)")
    } else {
        sqlx::query("UPDATE providers SET name = ?, kind = ?, base_url = ?, key_encrypted = ?, prices = ? WHERE id = ? AND user_id = ? AND ? > 0")
    }
    .bind(p.name.trim()).bind(kind).bind(&base).bind(key).bind(Db(p.prices)).bind(&id).bind(user).bind(now())
    .execute(&app.db)
    .await?;
    Ok(provider(app, user, &id).await?.view())
}

async fn add_provider(
    State(app): State<App>,
    a: Auth,
    Json(p): Json<ProviderInput>,
) -> Result<Json<ProviderView>> {
    Ok(Json(save_provider(&app, &a.user_id, None, p).await?))
}
async fn put_provider(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
    Json(p): Json<ProviderInput>,
) -> Result<Json<ProviderView>> {
    Ok(Json(save_provider(&app, &a.user_id, Some(id), p).await?))
}
async fn delete_provider(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Value>> {
    provider(&app, &a.user_id, &id).await?;
    let mut s = load(&app, &a.user_id).await?;
    s.models.retain(|_, c| c.provider_id != id);
    sqlx::query("UPDATE users SET settings = ? WHERE id = ?")
        .bind(Db(&s))
        .bind(&a.user_id)
        .execute(&app.db)
        .await?;
    sqlx::query("DELETE FROM providers WHERE id = ?").bind(id).execute(&app.db).await?;
    Ok(Json(json!({})))
}
async fn provider_models(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
) -> Result<Json<Vec<ModelInfo>>> {
    let c = provider(&app, &a.user_id, &id).await?.client(&app, "")?;
    Ok(Json(c.models().await.map_err(|e| bad(e.to_string()))?))
}

// --- choosing a model --------------------------------------------------------------------------

pub struct Model {
    pub client: Client,
    pub price: Option<Price>,
    pub local: bool,
    pub privacy: Privacy,
    pub purpose: Purpose,
}

/// The model for a purpose. `fallback` allows using the editing model instead.
pub async fn model(app: &App, user: &str, purpose: Purpose, fallback: bool) -> Result<Option<Model>> {
    let s = load(app, user).await?;
    let Some(c) = s.models.get(&purpose).or_else(|| s.models.get(&Purpose::Editing).filter(|_| fallback))
    else {
        return Ok(None);
    };
    let row = provider(app, user, &c.provider_id).await?;
    let local = is_local(&row.base_url);
    if s.privacy.local_only && !local {
        return Err(bad(
            "volgens je privacy-instellingen mag alleen een lokaal AI-model worden gebruikt, maar er is een externe provider gekozen",
        ));
    }
    let price = row.prices.get(&c.model).copied().or_else(|| pricing::known(row.kind(), &c.model));
    Ok(Some(Model { client: row.client(app, &c.model)?, price, local, privacy: s.privacy, purpose }))
}

pub async fn record_usage(app: &App, user: &str, task: Option<&str>, m: &Model, u: &Usage) {
    let r = sqlx::query("INSERT INTO ai_usage (user_id, task_id, purpose, model, input, cached, output, cost, created_at) VALUES (?,?,?,?,?,?,?,?,?)")
        .bind(user).bind(task).bind(m.purpose.key()).bind(&m.client.model)
        .bind(u.input as i64).bind(u.cached as i64).bind(u.output as i64)
        .bind(m.price.map(|p| p.cost(u))).bind(now())
        .execute(&app.db)
        .await;
    if let Err(e) = r {
        tracing::error!("usage: {e}");
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema, sqlx::FromRow)]
pub struct UsageRow {
    pub purpose: String,
    pub model: String,
    pub requests: i64,
    pub input: i64,
    pub cached: i64,
    pub output: i64,
    /// Estimated US dollars; missing when the price is unknown.
    pub cost: Option<f64>,
}

pub async fn usage(app: &App, user: &str, task: Option<&str>) -> Result<Vec<UsageRow>> {
    Ok(sqlx::query_as(
        "SELECT purpose, model, count(*) AS requests, sum(input) AS input, sum(cached) AS cached, sum(output) AS output,
                CASE WHEN count(cost) = count(*) THEN sum(cost) END AS cost
         FROM ai_usage WHERE user_id = ?1 AND (?2 IS NULL OR task_id = ?2) GROUP BY purpose, model",
    )
    .bind(user).bind(task)
    .fetch_all(&app.db)
    .await?)
}

async fn all_usage(State(app): State<App>, a: Auth) -> Result<Json<Vec<UsageRow>>> {
    Ok(Json(usage(&app, &a.user_id, None).await?))
}

// --- montage profiles --------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub width: u32,
    pub height: u32,
    /// Desired length in seconds; 0 leaves it to the content.
    pub target_seconds: f64,
    /// calm, normal or fast.
    pub pace: String,
    /// none, clean, bold or karaoke.
    pub captions: String,
    pub audience: String,
    pub loudness_lufs: f64,
    /// Free instructions for the AI about style and structure.
    pub instructions: String,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            target_seconds: 0.0,
            pace: "normal".into(),
            captions: "none".into(),
            audience: String::new(),
            loudness_lufs: -14.0,
            instructions: String::new(),
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ProfileView {
    pub id: String,
    pub name: String,
    pub builtin: bool,
    pub profile: Profile,
}

fn builtin() -> Vec<ProfileView> {
    let p = |id: &str, name: &str, w, h, t, pace: &str, captions: &str, lufs, text: &str| ProfileView {
        id: id.into(),
        name: name.into(),
        builtin: true,
        profile: Profile {
            width: w,
            height: h,
            target_seconds: t,
            pace: pace.into(),
            captions: captions.into(),
            audience: String::new(),
            loudness_lufs: lufs,
            instructions: text.into(),
        },
    };
    vec![
        p("youtube", "YouTube", 1920, 1080, 600.0, "normal", "none", -14.0, "Open with the strongest moment as a hook within 10 seconds, then tell the story in order. Remove silences, false starts and repetition. Add markers for chapters."),
        p("youtube_shorts", "YouTube Shorts", 1080, 1920, 45.0, "fast", "karaoke", -14.0, "One idea per video. Start mid-action, no introduction. End on the payoff."),
        p("tiktok", "TikTok", 1080, 1920, 30.0, "fast", "karaoke", -14.0, "Hook in the first second. Cut every pause. Zoom on emphasis. Keep faces and captions out of the bottom fifth."),
        p("instagram_reels", "Instagram Reels", 1080, 1920, 30.0, "fast", "bold", -14.0, "Visually strong opening frame. Smooth, polished pace with clean captions."),
        p("twitch_highlights", "Twitch-highlights", 1920, 1080, 480.0, "fast", "none", -14.0, "Pick the loudest and most surprising moments with a few seconds of lead-up so viewers understand them. Keep the reaction after each moment."),
        p("podcast", "Podcast", 1920, 1080, 0.0, "calm", "none", -16.0, "Preserve the conversation. Remove only long silences, coughs and repeated sentences. Improve speech clarity and normalise loudness."),
        p("gaming", "Gamingvideo", 1920, 1080, 720.0, "fast", "none", -14.0, "Keep action and commentary, drop menus, loading and walking. Use punch-in zooms on key moments."),
        p("interview", "Interview", 1920, 1080, 0.0, "calm", "clean", -16.0, "Keep complete answers and their meaning. Never combine parts of different answers so that it changes what someone said."),
        p("tutorial", "Tutorial", 1920, 1080, 0.0, "normal", "clean", -14.0, "Keep every step needed to follow along, in order. Remove waiting and mistakes that were corrected. Add a marker per step."),
        p("corporate", "Bedrijfsvideo", 1920, 1080, 90.0, "calm", "clean", -16.0, "Calm and professional: crossfades, consistent colour, clear message, closing title."),
    ]
}

async fn list_profiles(State(app): State<App>, a: Auth) -> Result<Json<Vec<ProfileView>>> {
    let mut out = builtin();
    let own: Vec<(String, String, Db<Profile>)> =
        sqlx::query_as("SELECT id, name, data FROM profiles WHERE user_id = ? ORDER BY created_at")
            .bind(a.user_id)
            .fetch_all(&app.db)
            .await?;
    out.extend(own.into_iter().map(|(id, name, p)| ProfileView { id, name, builtin: false, profile: p.0 }));
    Ok(Json(out))
}

pub async fn profile(app: &App, user: &str, id: &str) -> Result<ProfileView> {
    if let Some(p) = builtin().into_iter().find(|p| p.id == id) {
        return Ok(p);
    }
    let r: Option<(String, Db<Profile>)> =
        sqlx::query_as("SELECT name, data FROM profiles WHERE id = ? AND user_id = ?")
            .bind(id)
            .bind(user)
            .fetch_optional(&app.db)
            .await?;
    let (name, p) = r.ok_or_else(|| missing("profiel"))?;
    Ok(ProfileView { id: id.into(), name, builtin: false, profile: p.0 })
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileInput {
    pub name: String,
    pub profile: Profile,
}

async fn add_profile(
    State(app): State<App>,
    a: Auth,
    Json(p): Json<ProfileInput>,
) -> Result<Json<ProfileView>> {
    let ok = ["calm", "normal", "fast"].contains(&p.profile.pace.as_str())
        && ["none", "clean", "bold", "karaoke"].contains(&p.profile.captions.as_str())
        && (16..=8192).contains(&p.profile.width)
        && (16..=8192).contains(&p.profile.height)
        && !p.name.trim().is_empty();
    if !ok {
        return Err(bad("het profiel bevat ongeldige waarden"));
    }
    let id = new_id();
    sqlx::query("INSERT INTO profiles (id, user_id, name, data, created_at) VALUES (?,?,?,?,?)")
        .bind(&id)
        .bind(&a.user_id)
        .bind(p.name.trim())
        .bind(Db(&p.profile))
        .bind(now())
        .execute(&app.db)
        .await?;
    Ok(Json(profile(&app, &a.user_id, &id).await?))
}
async fn delete_profile(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Value>> {
    let r = sqlx::query("DELETE FROM profiles WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(a.user_id)
        .execute(&app.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(missing("profiel"));
    }
    Ok(Json(json!({})))
}

pub fn routes(api: Api) -> Api {
    use Scope::*;
    let (s, p) = ("Instellingen", "AI-providers");
    api.add::<Empty, Settings>("get", "/settings", Read, s, "Instellingen ophalen", &[], get(get_settings))
        .add::<Settings, Settings>(
            "put",
            "/settings",
            Write,
            s,
            "Instellingen opslaan",
            &[],
            axum::routing::put(put_settings),
        )
        .add::<Empty, Vec<ProfileView>>(
            "get",
            "/profiles",
            Read,
            s,
            "Montageprofielen",
            &[],
            get(list_profiles),
        )
        .add::<ProfileInput, ProfileView>(
            "post",
            "/profiles",
            Write,
            s,
            "Eigen montageprofiel opslaan",
            &[],
            post(add_profile),
        )
        .add::<Empty, Empty>(
            "delete",
            "/profiles/{id}",
            Write,
            s,
            "Eigen montageprofiel verwijderen",
            &[],
            delete(delete_profile),
        )
        .add::<Empty, Vec<ProviderView>>(
            "get",
            "/providers",
            Read,
            p,
            "Providers tonen",
            &[],
            get(list_providers),
        )
        .add::<ProviderInput, ProviderView>(
            "post",
            "/providers",
            Write,
            p,
            "Provider toevoegen",
            &[],
            post(add_provider),
        )
        .add::<ProviderInput, ProviderView>(
            "put",
            "/providers/{id}",
            Write,
            p,
            "Provider wijzigen",
            &[],
            axum::routing::put(put_provider),
        )
        .add::<Empty, Empty>(
            "delete",
            "/providers/{id}",
            Write,
            p,
            "Provider verwijderen",
            &[],
            delete(delete_provider),
        )
        .add::<Empty, Vec<ModelInfo>>(
            "get",
            "/providers/{id}/models",
            Read,
            p,
            "Beschikbare modellen opvragen",
            &[],
            get(provider_models),
        )
        .add::<Empty, Vec<UsageRow>>(
            "get",
            "/usage",
            Read,
            p,
            "Tokenverbruik en geschatte kosten",
            &[],
            get(all_usage),
        )
}

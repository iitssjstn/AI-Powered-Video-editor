use crate::api::{Api, Empty, Scope};
use crate::error::{bad, missing, Error, Result};
use crate::{crypto, new_id, now, App};
use axum::extract::{ConnectInfo, FromRequestParts, Path, Query, Request, State};
use axum::http::{header, request::Parts, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{delete, get, patch, post};
use axum::Json;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sqlx::types::Json as Db;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::Instant;

const COOKIE: &str = "cutline_session";
const SESSION_DAYS: i64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum Role {
    Admin,
    Editor,
    Viewer,
}

impl Role {
    fn allows(self, scope: Scope) -> bool {
        match self {
            Self::Admin => true,
            Self::Editor => scope != Scope::Admin,
            Self::Viewer => matches!(scope, Scope::Public | Scope::Read),
        }
    }
}

/// The authenticated caller. Extracting it enforces the scope of the route.
#[derive(Debug, Clone)]
pub struct Auth {
    pub user_id: String,
    pub role: Role,
    pub via_key: bool,
}

fn cookie(parts: &Parts) -> Option<String> {
    let all = parts.headers.get(header::COOKIE)?.to_str().ok()?;
    all.split(';').find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('=').map(String::from))
}

fn deny(status: StatusCode, message: &str) -> Error {
    Error::Status(status, message.into())
}

impl FromRequestParts<App> for Auth {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let scope = parts.extensions.get::<Scope>().copied().unwrap_or(Scope::Admin);
        let bearer = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok()?.strip_prefix("Bearer ").map(|t| t.trim().to_string()));
        let auth = if let Some(key) = bearer {
            let row: Option<(String, String, Db<Vec<Scope>>, Role)> = sqlx::query_as(
                "SELECT k.id, u.id, k.scopes, u.role FROM api_keys k JOIN users u ON u.id = k.user_id WHERE k.token_hash = ? AND u.disabled = 0",
            )
            .bind(crypto::hash_token(&key))
            .fetch_optional(&app.db)
            .await?;
            let Some((key_id, user_id, scopes, role)) = row else {
                return Err(deny(StatusCode::UNAUTHORIZED, "ongeldige API-key"));
            };
            if !scopes.contains(&scope) {
                return Err(deny(StatusCode::FORBIDDEN, "deze API-key heeft hier geen recht op"));
            }
            sqlx::query(
                "UPDATE api_keys SET last_used_at = ? WHERE id = ? AND coalesce(last_used_at, 0) < ?",
            )
            .bind(now())
            .bind(key_id)
            .bind(now() - 60_000)
            .execute(&app.db)
            .await?;
            Auth { user_id, role, via_key: true }
        } else {
            let token = cookie(parts).ok_or_else(|| deny(StatusCode::UNAUTHORIZED, "niet ingelogd"))?;
            let row: Option<(String, Role)> = sqlx::query_as(
                "SELECT u.id, u.role FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.token_hash = ? AND s.expires_at > ? AND u.disabled = 0",
            )
            .bind(crypto::hash_token(&token))
            .bind(now())
            .fetch_optional(&app.db)
            .await?;
            let (user_id, role) =
                row.ok_or_else(|| deny(StatusCode::UNAUTHORIZED, "je sessie is verlopen"))?;
            Auth { user_id, role, via_key: false }
        };
        if !auth.role.allows(scope) {
            return Err(deny(StatusCode::FORBIDDEN, "je rol geeft hier geen toegang toe"));
        }
        Ok(auth)
    }
}

/// Token bucket per caller.
#[derive(Default)]
pub struct Limiter(Mutex<HashMap<String, (f64, Instant)>>);

impl Limiter {
    /// Returns the seconds to wait when the caller is over the limit.
    pub fn take(&self, key: String, per_minute: u32) -> std::result::Result<(), u64> {
        let mut map = self.0.lock().unwrap();
        if map.len() > 10_000 {
            map.retain(|_, v| v.1.elapsed().as_secs() < 120);
        }
        let rate = per_minute as f64 / 60.0;
        let e = map.entry(key).or_insert((per_minute as f64, Instant::now()));
        e.0 = (e.0 + e.1.elapsed().as_secs_f64() * rate).min(per_minute as f64);
        e.1 = Instant::now();
        if e.0 < 1.0 {
            return Err(((1.0 - e.0) / rate).ceil() as u64);
        }
        e.0 -= 1.0;
        Ok(())
    }
}

pub async fn rate_limit(State(app): State<App>, req: Request, next: Next) -> Response {
    let ip =
        req.extensions().get::<ConnectInfo<SocketAddr>>().map_or(IpAddr::from([0, 0, 0, 0]), |c| c.0.ip());
    let path = req.uri().path();
    let login =
        path.ends_with("/auth/login") || path.ends_with("/auth/setup") || path.ends_with("/auth/register");
    let result = if login {
        app.limiter.take(format!("login:{ip}"), 10)
    } else {
        // Per credential, so users behind one address do not hinder each other.
        let h = req.headers();
        let id = h
            .get(header::AUTHORIZATION)
            .or(h.get(header::COOKIE))
            .map(|v| crypto::hash_token(&format!("{v:?}")));
        app.limiter.take(id.unwrap_or_else(|| format!("ip:{ip}")), app.cfg.requests_per_minute)
    };
    match result {
        Ok(()) => next.run(req).await,
        Err(wait) => {
            let mut r = deny(StatusCode::TOO_MANY_REQUESTS, "te veel aanvragen, probeer het zo opnieuw")
                .into_response();
            r.headers_mut().insert(header::RETRY_AFTER, wait.max(1).into());
            r
        }
    }
}

#[derive(Debug, Serialize, JsonSchema, sqlx::FromRow)]
pub struct User {
    pub id: String,
    pub email: String,
    pub name: String,
    pub role: Role,
    pub disabled: bool,
    pub created_at: i64,
}

#[derive(Deserialize, JsonSchema)]
pub struct Credentials {
    pub email: String,
    pub password: String,
    pub name: Option<String>,
}

#[derive(Serialize, JsonSchema)]
pub struct AuthState {
    /// No account exists yet; the first registration becomes administrator.
    pub setup_required: bool,
    pub registration_open: bool,
    pub desktop: bool,
    pub user: Option<User>,
}

async fn user_count(app: &App) -> Result<i64> {
    Ok(sqlx::query_scalar("SELECT count(*) FROM users").fetch_one(&app.db).await?)
}

async fn load(app: &App, id: &str) -> Result<User> {
    sqlx::query_as("SELECT * FROM users WHERE id = ?")
        .bind(id)
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| missing("gebruiker"))
}

async fn create_user(app: &App, c: &Credentials, role: Role) -> Result<User> {
    let email = c.email.trim();
    if !email.contains('@') || email.len() > 254 {
        return Err(bad("vul een geldig e-mailadres in"));
    }
    if c.password.chars().count() < 10 {
        return Err(bad("het wachtwoord moet minstens 10 tekens hebben"));
    }
    let password = c.password.clone();
    let hash = tokio::task::spawn_blocking(move || crypto::hash_password(&password))
        .await
        .map_err(anyhow::Error::from)??;
    let id = new_id();
    let name = c
        .name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| email.split('@').next().unwrap_or("").into());
    sqlx::query("INSERT INTO users (id, email, name, password_hash, role, created_at) VALUES (?,?,?,?,?,?)")
        .bind(&id)
        .bind(email)
        .bind(name)
        .bind(hash)
        .bind(role)
        .bind(now())
        .execute(&app.db)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(d) if d.is_unique_violation() => bad("dit e-mailadres is al in gebruik"),
            _ => e.into(),
        })?;
    load(app, &id).await
}

async fn session(app: &App, user_id: &str) -> Result<String> {
    let token = crypto::random_token("");
    sqlx::query("DELETE FROM sessions WHERE expires_at < ?").bind(now()).execute(&app.db).await?;
    sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (?,?,?)")
        .bind(crypto::hash_token(&token))
        .bind(user_id)
        .bind(now() + SESSION_DAYS * 86_400_000)
        .execute(&app.db)
        .await?;
    let secure = if app.cfg.secure_cookies { "; Secure" } else { "" };
    Ok(format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{secure}", SESSION_DAYS * 86_400))
}

async fn state(State(app): State<App>, auth: Option<OptionalAuth>) -> Result<Json<AuthState>> {
    let user = match auth {
        Some(OptionalAuth(a)) => Some(load(&app, &a.user_id).await?),
        None => None,
    };
    Ok(Json(AuthState {
        setup_required: app.desktop.is_none() && user_count(&app).await? == 0,
        registration_open: app.cfg.allow_registration,
        desktop: app.desktop.is_some(),
        user,
    }))
}

pub struct OptionalAuth(Auth);
impl axum::extract::OptionalFromRequestParts<App> for OptionalAuth {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Option<Self>> {
        Ok(<Auth as FromRequestParts<App>>::from_request_parts(parts, app).await.ok().map(Self))
    }
}

async fn setup(State(app): State<App>, Json(c): Json<Credentials>) -> Result<Response> {
    let _guard = app.edit_lock.lock().await;
    if app.desktop.is_some() || user_count(&app).await? > 0 {
        return Err(deny(StatusCode::FORBIDDEN, "het eerste account bestaat al"));
    }
    let u = create_user(&app, &c, Role::Admin).await?;
    Ok(([(header::SET_COOKIE, session(&app, &u.id).await?)], Json(u)).into_response())
}

async fn register(State(app): State<App>, Json(c): Json<Credentials>) -> Result<Response> {
    if !app.cfg.allow_registration || user_count(&app).await? == 0 {
        return Err(deny(StatusCode::FORBIDDEN, "registreren is uitgeschakeld"));
    }
    let u = create_user(&app, &c, Role::Editor).await?;
    Ok(([(header::SET_COOKIE, session(&app, &u.id).await?)], Json(u)).into_response())
}

async fn login(State(app): State<App>, Json(c): Json<Credentials>) -> Result<Response> {
    let row: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT id, password_hash FROM users WHERE email = ? AND disabled = 0")
            .bind(c.email.trim())
            .fetch_optional(&app.db)
            .await?;
    let (id, hash) = row.map_or((None, None), |(i, h)| (Some(i), h));
    // Always do the work of one verification, so timing does not reveal which accounts exist.
    let ok = tokio::task::spawn_blocking(move || match hash {
        Some(h) => crypto::verify_password(&c.password, &h),
        None => {
            let _ = crypto::hash_password(&c.password);
            false
        }
    })
    .await
    .map_err(anyhow::Error::from)?;
    let id = id
        .filter(|_| ok)
        .ok_or_else(|| deny(StatusCode::UNAUTHORIZED, "e-mailadres of wachtwoord klopt niet"))?;
    let u = load(&app, &id).await?;
    Ok(([(header::SET_COOKIE, session(&app, &id).await?)], Json(u)).into_response())
}

async fn logout(State(app): State<App>, req: Request) -> Result<Response> {
    let (parts, _) = req.into_parts();
    if let Some(t) = cookie(&parts) {
        sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
            .bind(crypto::hash_token(&t))
            .execute(&app.db)
            .await?;
    }
    Ok((
        [(header::SET_COOKIE, format!("{COOKIE}=; Path=/; HttpOnly; Max-Age=0"))],
        Json(serde_json::json!({})),
    )
        .into_response())
}

async fn desktop(State(app): State<App>, Query(q): Query<HashMap<String, String>>) -> Result<Response> {
    let expected = app.desktop_token.lock().unwrap().clone();
    if expected.is_none() || q.get("token") != expected.as_ref() {
        return Err(deny(StatusCode::FORBIDDEN, "ongeldige toegangscode"));
    }
    *app.desktop_token.lock().unwrap() = None;
    let id: Option<String> = sqlx::query_scalar("SELECT id FROM users WHERE email = 'local@desktop'")
        .fetch_optional(&app.db)
        .await?;
    let id = match id {
        Some(id) => id,
        None => {
            let id = new_id();
            // No password: this account can only be used through the desktop window or API keys.
            sqlx::query("INSERT INTO users (id, email, name, role, created_at) VALUES (?, 'local@desktop', 'Deze computer', 'admin', ?)")
                .bind(&id).bind(now())
                .execute(&app.db)
                .await?;
            id
        }
    };
    Ok(([(header::SET_COOKIE, session(&app, &id).await?)], Redirect::to("/")).into_response())
}

#[derive(Serialize, JsonSchema, sqlx::FromRow)]
pub struct ApiKey {
    pub id: String,
    pub name: String,
    pub prefix: String,
    #[schemars(with = "Vec<Scope>")]
    pub scopes: Db<Vec<Scope>>,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct NewApiKey {
    pub name: String,
    pub scopes: Vec<Scope>,
}

#[derive(Serialize, JsonSchema)]
pub struct CreatedApiKey {
    /// Shown only once.
    pub key: String,
    pub id: String,
}

async fn list_keys(State(app): State<App>, a: Auth) -> Result<Json<Vec<ApiKey>>> {
    Ok(Json(
        sqlx::query_as("SELECT * FROM api_keys WHERE user_id = ? ORDER BY created_at DESC")
            .bind(a.user_id)
            .fetch_all(&app.db)
            .await?,
    ))
}

async fn create_key(
    State(app): State<App>,
    a: Auth,
    Json(n): Json<NewApiKey>,
) -> Result<Json<CreatedApiKey>> {
    if a.via_key {
        return Err(deny(StatusCode::FORBIDDEN, "maak API-keys aan terwijl je bent ingelogd"));
    }
    if n.scopes.is_empty() || n.scopes.iter().any(|s| !a.role.allows(*s)) {
        return Err(bad("kies minstens één recht dat bij je rol past"));
    }
    let key = crypto::random_token("ck_");
    let id = new_id();
    sqlx::query("INSERT INTO api_keys (id, user_id, name, prefix, token_hash, scopes, created_at) VALUES (?,?,?,?,?,?,?)")
        .bind(&id).bind(a.user_id).bind(n.name.trim()).bind(&key[..10]).bind(crypto::hash_token(&key)).bind(Db(n.scopes)).bind(now())
        .execute(&app.db)
        .await?;
    Ok(Json(CreatedApiKey { key, id }))
}

async fn delete_key(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>> {
    let r = sqlx::query("DELETE FROM api_keys WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(a.user_id)
        .execute(&app.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(missing("API key"));
    }
    Ok(Json(serde_json::json!({})))
}

#[derive(Deserialize, JsonSchema)]
pub struct NewUser {
    pub email: String,
    pub password: String,
    pub name: Option<String>,
    pub role: Role,
}

#[derive(Deserialize, JsonSchema)]
pub struct UserPatch {
    pub role: Option<Role>,
    pub disabled: Option<bool>,
    pub password: Option<String>,
}

async fn list_users(State(app): State<App>, _: Auth) -> Result<Json<Vec<User>>> {
    Ok(Json(sqlx::query_as("SELECT * FROM users ORDER BY created_at").fetch_all(&app.db).await?))
}

async fn add_user(State(app): State<App>, _: Auth, Json(n): Json<NewUser>) -> Result<Json<User>> {
    let c = Credentials { email: n.email, password: n.password, name: n.name };
    Ok(Json(create_user(&app, &c, n.role).await?))
}

async fn patch_user(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
    Json(p): Json<UserPatch>,
) -> Result<Json<User>> {
    load(&app, &id).await?;
    if id == a.user_id && (p.disabled == Some(true) || p.role.is_some_and(|r| r != Role::Admin)) {
        return Err(bad("je kunt je eigen toegang niet afnemen"));
    }
    if let Some(r) = p.role {
        sqlx::query("UPDATE users SET role = ? WHERE id = ?").bind(r).bind(&id).execute(&app.db).await?;
    }
    if let Some(d) = p.disabled {
        sqlx::query("UPDATE users SET disabled = ? WHERE id = ?").bind(d).bind(&id).execute(&app.db).await?;
    }
    if let Some(pw) = p.password {
        if pw.chars().count() < 10 {
            return Err(bad("het wachtwoord moet minstens 10 tekens hebben"));
        }
        let hash = crypto::hash_password(&pw)?;
        sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
            .bind(hash)
            .bind(&id)
            .execute(&app.db)
            .await?;
    }
    if p.disabled.is_some() || p.role.is_some() {
        sqlx::query("DELETE FROM sessions WHERE user_id = ? AND ? != ?")
            .bind(&id)
            .bind(&id)
            .bind(&a.user_id)
            .execute(&app.db)
            .await?;
    }
    Ok(Json(load(&app, &id).await?))
}

pub fn routes(api: Api) -> Api {
    use Scope::*;
    let t = "Toegang";
    api.add::<Empty, AuthState>("get", "/auth/state", Public, t, "Inlogstatus", &[], get(state))
        .add::<Credentials, User>(
            "post",
            "/auth/setup",
            Public,
            t,
            "Eerste beheerder aanmaken",
            &[],
            post(setup),
        )
        .add::<Credentials, User>(
            "post",
            "/auth/register",
            Public,
            t,
            "Registreren, indien toegestaan",
            &[],
            post(register),
        )
        .add::<Credentials, User>("post", "/auth/login", Public, t, "Inloggen", &[], post(login))
        .add::<Empty, Empty>("post", "/auth/logout", Public, t, "Uitloggen", &[], post(logout))
        .add::<Empty, Empty>(
            "get",
            "/auth/desktop",
            Public,
            t,
            "Eenmalige login van het desktopvenster",
            &["token"],
            get(desktop),
        )
        .add::<Empty, Vec<ApiKey>>("get", "/api-keys", Read, t, "API-keys tonen", &[], get(list_keys))
        .add::<NewApiKey, CreatedApiKey>(
            "post",
            "/api-keys",
            Write,
            t,
            "API-key aanmaken",
            &[],
            post(create_key),
        )
        .add::<Empty, Empty>(
            "delete",
            "/api-keys/{id}",
            Write,
            t,
            "API-key intrekken",
            &[],
            delete(delete_key),
        )
        .add::<Empty, Vec<User>>(
            "get",
            "/users",
            Admin,
            "Gebruikers",
            "Gebruikers tonen",
            &[],
            get(list_users),
        )
        .add::<NewUser, User>(
            "post",
            "/users",
            Admin,
            "Gebruikers",
            "Gebruiker toevoegen",
            &[],
            post(add_user),
        )
        .add::<UserPatch, User>(
            "patch",
            "/users/{id}",
            Admin,
            "Gebruikers",
            "Rol, blokkade of wachtwoord wijzigen",
            &[],
            patch(patch_user),
        )
}

use crate::api::{Api, Empty, Scope};
use crate::auth::Auth;
use crate::error::{bad, missing, Result};
use crate::settings::is_private;
use crate::tasks::{Status, Task};
use crate::{crypto, new_id, now, App};
use axum::extract::{Path, State};
use axum::routing::{delete, get, post};
use axum::Json;
use hmac::{Hmac, Mac};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as Db;
use std::time::Duration;

const EVENTS: [&str; 4] = ["task.completed", "task.failed", "task.cancelled", "task.waiting_approval"];
const ATTEMPTS: i64 = 6;

#[derive(Serialize, JsonSchema, sqlx::FromRow)]
pub struct Webhook {
    pub id: String,
    pub url: String,
    #[schemars(with = "Vec<String>")]
    pub events: Db<Vec<String>>,
    pub created_at: i64,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NewWebhook {
    pub url: String,
    /// task.completed, task.failed, task.cancelled, task.waiting_approval. Empty means all.
    #[serde(default)]
    pub events: Vec<String>,
}

#[derive(Serialize, JsonSchema)]
pub struct CreatedWebhook {
    pub id: String,
    /// Shown once. Requests carry `X-Cutline-Signature: sha256=<HMAC of timestamp.body>`.
    pub secret: String,
}

async fn list(State(app): State<App>, a: Auth) -> Result<Json<Vec<Webhook>>> {
    Ok(Json(
        sqlx::query_as("SELECT id, url, events, created_at FROM webhooks WHERE user_id = ?")
            .bind(a.user_id)
            .fetch_all(&app.db)
            .await?,
    ))
}

async fn add(State(app): State<App>, a: Auth, Json(w): Json<NewWebhook>) -> Result<Json<CreatedWebhook>> {
    let u = reqwest::Url::parse(&w.url).map_err(|_| bad("vul een volledig adres in"))?;
    if !["http", "https"].contains(&u.scheme()) {
        return Err(bad("het adres moet met http:// of https:// beginnen"));
    }
    if w.events.iter().any(|e| !EVENTS.contains(&e.as_str())) {
        return Err(bad(format!("kies gebeurtenissen uit {EVENTS:?}")));
    }
    let (id, secret) = (new_id(), crypto::random_token("whsec_"));
    sqlx::query(
        "INSERT INTO webhooks (id, user_id, url, secret_encrypted, events, created_at) VALUES (?,?,?,?,?,?)",
    )
    .bind(&id)
    .bind(a.user_id)
    .bind(u.as_str())
    .bind(app.vault.seal(&secret)?)
    .bind(Db(w.events))
    .bind(now())
    .execute(&app.db)
    .await?;
    Ok(Json(CreatedWebhook { id, secret }))
}

async fn remove(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Value>> {
    let r = sqlx::query("DELETE FROM webhooks WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(a.user_id)
        .execute(&app.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(missing("webhook"));
    }
    Ok(Json(json!({})))
}

pub async fn task_event(app: &App, t: &Task) -> Result<()> {
    let event = match t.status {
        Status::Completed => EVENTS[0],
        Status::Failed => EVENTS[1],
        Status::Cancelled => EVENTS[2],
        Status::WaitingApproval => EVENTS[3],
        _ => return Ok(()),
    };
    let hooks: Vec<(String, Db<Vec<String>>)> =
        sqlx::query_as("SELECT id, events FROM webhooks WHERE user_id = ?")
            .bind(&t.user_id)
            .fetch_all(&app.db)
            .await?;
    for (id, events) in hooks {
        if events.is_empty() || events.iter().any(|e| e == event) {
            sqlx::query("INSERT INTO webhook_deliveries (id, webhook_id, event, payload, status, next_at) VALUES (?,?,?,?,'pending',?)")
                .bind(new_id()).bind(id).bind(event).bind(json!({"event": event, "created_at": now(), "task": t}).to_string()).bind(now())
                .execute(&app.db)
                .await?;
        }
    }
    Ok(())
}

/// Delivers in the background with growing pauses between attempts.
pub fn start(app: &App) {
    let app = app.clone();
    tokio::spawn(async move {
        loop {
            if let Err(e) = deliver(&app).await {
                tracing::error!("webhooks: {e}");
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
}

async fn deliver(app: &App) -> Result<()> {
    let due: Vec<(String, String, String, i64, String, String)> = sqlx::query_as(
        "SELECT d.id, d.event, d.payload, d.attempts, w.url, w.secret_encrypted FROM webhook_deliveries d JOIN webhooks w ON w.id = d.webhook_id WHERE d.status = 'pending' AND d.next_at <= ? LIMIT 20",
    )
    .bind(now())
    .fetch_all(&app.db)
    .await?;
    for (id, event, payload, attempts, url, secret) in due {
        let result = send(app, &url, &app.vault.open_secret(&secret)?, &id, &event, payload).await;
        let (ok, response) = match result {
            Ok(s) => ((200..300).contains(&s), s.to_string()),
            Err(e) => (false, format!("{e:#}")),
        };
        let n = attempts + 1;
        let status = if ok {
            "delivered"
        } else if n >= ATTEMPTS {
            "failed"
        } else {
            "pending"
        };
        sqlx::query(
            "UPDATE webhook_deliveries SET status = ?, attempts = ?, next_at = ?, response = ? WHERE id = ?",
        )
        .bind(status)
        .bind(n)
        .bind(now() + 5_000 * 4i64.pow(n as u32))
        .bind(response)
        .bind(id)
        .execute(&app.db)
        .await?;
    }
    Ok(())
}

pub fn sign(secret: &str, timestamp: &str, body: &str) -> String {
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).expect("any key length works");
    mac.update(format!("{timestamp}.{body}").as_bytes());
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

async fn send(
    app: &App,
    url: &str,
    secret: &str,
    id: &str,
    event: &str,
    body: String,
) -> anyhow::Result<u16> {
    let u = reqwest::Url::parse(url)?;
    let host = u.host_str().unwrap_or_default().trim_matches(['[', ']']).to_string();
    let addresses: Vec<_> =
        tokio::net::lookup_host((host.as_str(), u.port_or_known_default().unwrap_or(443))).await?.collect();
    anyhow::ensure!(!addresses.is_empty(), "het adres is niet gevonden");
    if !app.cfg.allow_private_webhooks {
        // Prevents users from making the server call internal services.
        anyhow::ensure!(
            !addresses.iter().any(|a| is_private(a.ip())),
            "webhooks naar interne adressen zijn niet toegestaan"
        );
    }
    // Pinned to the checked addresses, so DNS cannot change between check and use.
    let mut client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(&host, &addresses);
    if !app.cfg.allow_private_webhooks {
        client = client.https_only(u.scheme() == "https");
    }
    let ts = (now() / 1000).to_string();
    let r = client
        .build()?
        .post(u)
        .header("content-type", "application/json")
        .header("x-cutline-event", event)
        .header("x-cutline-delivery", id)
        .header("x-cutline-timestamp", &ts)
        .header("x-cutline-signature", sign(secret, &ts, &body))
        .body(body)
        .send()
        .await?;
    Ok(r.status().as_u16())
}

pub fn routes(api: Api) -> Api {
    use Scope::*;
    let t = "Webhooks";
    api.add::<Empty, Vec<Webhook>>("get", "/webhooks", Read, t, "Webhooks tonen", &[], get(list))
        .add::<NewWebhook, CreatedWebhook>("post", "/webhooks", Write, t, "Webhook toevoegen", &[], post(add))
        .add::<Empty, Empty>("delete", "/webhooks/{id}", Write, t, "Webhook verwijderen", &[], delete(remove))
}

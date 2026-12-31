use crate::*;
use reqwest::{header::HeaderMap, StatusCode};
use serde_json::{json, Value};
use std::time::Duration;

const ANTHROPIC_VERSION: &str = "2026-10-21";
const RETRIES: u32 = 3;

/// One configured model at one provider.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    pub kind: ProviderKind,
    base: String,
    key: Option<String>,
    pub model: String,
}

impl Client {
    pub fn new(
        kind: ProviderKind,
        base_url: Option<&str>,
        key: Option<String>,
        model: &str,
    ) -> Result<Self, AiError> {
        let base = base_url
            .filter(|u| !u.is_empty())
            .unwrap_or(kind.default_url())
            .trim_end_matches('/')
            .to_string();
        // No redirects: the API key must only go to the configured host.
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(600))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| AiError::Network(e.to_string()))?;
        Ok(Self { http, kind, base, key, model: model.to_string() })
    }

    fn headers(&self) -> HeaderMap {
        let mut h = HeaderMap::new();
        let mut put = |k: &'static str, v: String| {
            if let Ok(mut v) = v.parse::<reqwest::header::HeaderValue>() {
                v.set_sensitive(true);
                h.insert(k, v);
            }
        };
        match (self.kind, &self.key) {
            (ProviderKind::Anthropic, key) => {
                put("anthropic-version", ANTHROPIC_VERSION.into());
                if let Some(k) = key {
                    put("x-api-key", k.clone());
                }
            }
            (ProviderKind::Gemini, Some(k)) => put("x-goog-api-key", k.clone()),
            (_, Some(k)) => put("authorization", format!("Bearer {k}")),
            _ => {}
        }
        h
    }

    async fn send(&self, make: impl Fn() -> reqwest::RequestBuilder) -> Result<Value, AiError> {
        let mut attempt = 0;
        loop {
            let result = make().headers(self.headers()).send().await;
            let wait = Duration::from_millis(1000 * 2u64.pow(attempt));
            let error = match result {
                Err(e) => AiError::Network(describe(&e)),
                Ok(r) => {
                    let status = r.status();
                    let retry_after = r
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
                        .map(Duration::from_secs);
                    let body = r.text().await.map_err(|e| AiError::Network(describe(&e)))?;
                    if status.is_success() {
                        return serde_json::from_str(&body)
                            .map_err(|_| AiError::Malformed(body.chars().take(200).collect()));
                    }
                    let message = error_message(&body);
                    let e = match status {
                        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(AiError::Auth),
                        StatusCode::TOO_MANY_REQUESTS => AiError::RateLimit(message),
                        s => AiError::Api { status: s.as_u16(), message },
                    };
                    let retry = status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error();
                    if !retry || attempt >= RETRIES {
                        return Err(e);
                    }
                    tokio::time::sleep(retry_after.unwrap_or(wait).min(Duration::from_secs(60))).await;
                    attempt += 1;
                    continue;
                }
            };
            if attempt >= RETRIES {
                return Err(error);
            }
            tokio::time::sleep(wait).await;
            attempt += 1;
        }
    }

    pub async fn chat(&self, req: &Request) -> Result<Response, AiError> {
        let (url, body) = match self.kind {
            ProviderKind::Anthropic => (format!("{}/v1/messages", self.base), self.anthropic_body(req)),
            ProviderKind::Gemini => {
                (format!("{}/models/{}:generateContent", self.base, self.model), self.gemini_body(req))
            }
            _ => (format!("{}/chat/completions", self.base), self.openai_body(req)),
        };
        // Models that support it continue on another model when a safety filter misfires.
        let fallback = body.get("fallbacks").is_some();
        let v = self
            .send(|| {
                let r = self.http.post(&url).json(&body);
                if fallback {
                    r.header("anthropic-beta", "server-side-fallback-2026-07-01")
                } else {
                    r
                }
            })
            .await?;
        match self.kind {
            ProviderKind::Anthropic => self.anthropic_reply(v),
            ProviderKind::Gemini => self.gemini_reply(v),
            _ => self.openai_reply(v),
        }
    }

    fn native<'a>(&self, n: &'a Option<Native>) -> Option<&'a Value> {
        n.as_ref().filter(|n| n.model == self.model).map(|n| &n.content)
    }

    // --- Anthropic Messages -----------------------------------------------------------------

    fn anthropic_body(&self, req: &Request) -> Value {
        let image = |d: &String| json!({"type":"image","source":{"type":"base64","media_type":"image/jpeg","data":d}});
        let messages: Vec<Value> = req
            .messages
            .iter()
            .map(|m| match m {
                Message::User { parts } => json!({"role":"user","content": parts.iter().map(|p| match p {
                    Part::Text { text } => json!({"type":"text","text":text}),
                    Part::Image { data } => image(data),
                }).collect::<Vec<_>>()}),
                Message::Assistant { text, calls, native } => {
                    let content = self.native(native).cloned().unwrap_or_else(|| {
                        let mut c = vec![];
                        if !text.is_empty() {
                            c.push(json!({"type":"text","text":text}));
                        }
                        c.extend(calls.iter().map(|t| json!({"type":"tool_use","id":t.id,"name":t.name,"input":t.input})));
                        json!(c)
                    });
                    json!({"role":"assistant","content":content})
                }
                Message::Tools { results } => json!({"role":"user","content": results.iter().map(|r| {
                    let mut c = vec![json!({"type":"text","text": if r.text.is_empty() { "(empty)" } else { &r.text }})];
                    c.extend(r.images.iter().map(image));
                    json!({"type":"tool_result","tool_use_id":r.id,"is_error":r.is_error,"content":c})
                }).collect::<Vec<_>>()}),
            })
            .collect();
        let mut body = json!({
            "model": self.model,
            "max_tokens": req.max_tokens,
            "messages": messages,
            // Caches the unchanged start of the conversation between agent steps.
            "cache_control": {"type":"ephemeral"},
        });
        if !req.system.is_empty() {
            body["system"] = json!(req.system);
        }
        if !req.tools.is_empty() {
            body["tools"] = req
                .tools
                .iter()
                .map(|t| json!({"name":t.name,"description":t.description,"input_schema":t.schema}))
                .collect();
        }
        const FALLBACK: [&str; 5] = [
            "claude-fable-5-2",
            "claude-opus-5-6",
            "claude-opus-5-5",
            "claude-sonnet-5-6",
            "claude-sonnet-5-5",
        ];
        if FALLBACK.contains(&self.model.as_str()) && self.base == ProviderKind::Anthropic.default_url() {
            body["fallbacks"] = json!("default");
        }
        body
    }

    fn anthropic_reply(&self, v: Value) -> Result<Response, AiError> {
        if v["stop_reason"] == "refusal" {
            return Err(AiError::Refused);
        }
        let blocks = v["content"].as_array().ok_or_else(|| AiError::Malformed("geen inhoud".into()))?;
        let text = blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect();
        let truncated = v["stop_reason"] == "max_tokens";
        let calls = if v["stop_reason"] == "tool_use" {
            blocks
                .iter()
                .filter(|b| b["type"] == "tool_use")
                .map(|b| ToolCall { id: str(&b["id"]), name: str(&b["name"]), input: b["input"].clone() })
                .collect()
        } else {
            vec![]
        };
        let u = &v["usage"];
        Ok(Response {
            text,
            calls,
            native: Native { model: self.model.clone(), content: v["content"].clone() },
            usage: Usage {
                input: int(&u["input_tokens"]) + int(&u["cache_creation_input_tokens"]),
                cached: int(&u["cache_read_input_tokens"]),
                output: int(&u["output_tokens"]),
            },
            truncated,
        })
    }

    // --- OpenAI-compatible chat completions --------------------------------------------------

    fn openai_body(&self, req: &Request) -> Value {
        let image = |d: &String| json!({"type":"image_url","image_url":{"url":format!("data:image/jpeg;base64,{d}")}});
        let mut messages = vec![];
        if !req.system.is_empty() {
            messages.push(json!({"role":"system","content":req.system}));
        }
        for m in &req.messages {
            match m {
                Message::User { parts } => {
                    let only_text = parts.iter().all(|p| matches!(p, Part::Text { .. }));
                    let content = if only_text {
                        // Many local servers accept only plain strings.
                        json!(parts
                            .iter()
                            .map(|p| match p {
                                Part::Text { text } => text.as_str(),
                                _ => "",
                            })
                            .collect::<Vec<_>>()
                            .join("\n"))
                    } else {
                        parts
                            .iter()
                            .map(|p| match p {
                                Part::Text { text } => json!({"type":"text","text":text}),
                                Part::Image { data } => image(data),
                            })
                            .collect()
                    };
                    messages.push(json!({"role":"user","content":content}));
                }
                Message::Assistant { text, calls, native } => {
                    messages.push(self.native(native).cloned().unwrap_or_else(|| {
                        let mut m = json!({"role":"assistant","content":text});
                        if !calls.is_empty() {
                            m["tool_calls"] = calls
                                .iter()
                                .map(|c| {
                                    json!({"id":c.id,"type":"function",
                                "function":{"name":c.name,"arguments":c.input.to_string()}})
                                })
                                .collect();
                        }
                        m
                    }));
                }
                Message::Tools { results } => {
                    for r in results {
                        messages.push(json!({"role":"tool","tool_call_id":r.id,"content":r.text}));
                    }
                    // Tool messages cannot carry images in this protocol.
                    let images: Vec<Value> =
                        results.iter().flat_map(|r| r.images.iter().map(image)).collect();
                    if !images.is_empty() {
                        let mut c =
                            vec![json!({"type":"text","text":"Images returned by the tool call above:"})];
                        c.extend(images);
                        messages.push(json!({"role":"user","content":c}));
                    }
                }
            }
        }
        let limit = if self.kind == ProviderKind::Openai { "max_completion_tokens" } else { "max_tokens" };
        let mut body = json!({"model": self.model, "messages": messages});
        body[limit] = json!(req.max_tokens);
        if !req.tools.is_empty() {
            body["tools"] = req
                .tools
                .iter()
                .map(|t| {
                    json!({"type":"function",
                "function":{"name":t.name,"description":t.description,"parameters":t.schema}})
                })
                .collect();
        }
        body
    }

    fn openai_reply(&self, v: Value) -> Result<Response, AiError> {
        let choice = &v["choices"][0];
        let msg = &choice["message"];
        if !msg.is_object() {
            return Err(AiError::Malformed(error_message(&v.to_string())));
        }
        if msg["refusal"].as_str().is_some_and(|s| !s.is_empty())
            || choice["finish_reason"] == "content_filter"
        {
            return Err(AiError::Refused);
        }
        let mut calls = vec![];
        for (i, c) in msg["tool_calls"].as_array().into_iter().flatten().enumerate() {
            let args = &c["function"]["arguments"];
            // Invalid JSON is kept as text; the tool layer reports it back to the model.
            let input = match args {
                Value::String(s) if s.trim().is_empty() => json!({}),
                Value::String(s) => serde_json::from_str(s).unwrap_or_else(|_| args.clone()),
                other => other.clone(),
            };
            let id =
                c["id"].as_str().filter(|s| !s.is_empty()).map(String::from).unwrap_or(format!("call_{i}"));
            calls.push(ToolCall { id, name: str(&c["function"]["name"]), input });
        }
        let mut native = msg.clone();
        if let Some(m) = native.as_object_mut() {
            // Only what a request may contain; some servers refuse empty or unknown fields.
            const KNOWN: [&str; 5] =
                ["content", "tool_calls", "reasoning", "reasoning_content", "reasoning_details"];
            m.retain(|k, v| KNOWN.contains(&k.as_str()) && !v.is_null());
        }
        native["role"] = json!("assistant");
        if native["content"].is_null() {
            native["content"] = json!("");
        }
        for (i, call) in calls.iter().enumerate() {
            native["tool_calls"][i]["id"] = json!(call.id);
        }
        let u = &v["usage"];
        let cached = int(&u["prompt_tokens_details"]["cached_tokens"]);
        Ok(Response {
            text: str(&msg["content"]),
            calls,
            native: Native { model: self.model.clone(), content: native },
            usage: Usage {
                input: int(&u["prompt_tokens"]).saturating_sub(cached),
                cached,
                output: int(&u["completion_tokens"]),
            },
            truncated: choice["finish_reason"] == "length",
        })
    }

    // --- Google Gemini -----------------------------------------------------------------------

    fn gemini_body(&self, req: &Request) -> Value {
        let image = |d: &String| json!({"inlineData":{"mimeType":"image/jpeg","data":d}});
        let contents: Vec<Value> = req
            .messages
            .iter()
            .map(|m| match m {
                Message::User { parts } => json!({"role":"user","parts": parts.iter().map(|p| match p {
                    Part::Text { text } => json!({"text":text}),
                    Part::Image { data } => image(data),
                }).collect::<Vec<_>>()}),
                Message::Assistant { text, calls, native } => {
                    self.native(native).cloned().unwrap_or_else(|| {
                        let mut p = vec![];
                        if !text.is_empty() {
                            p.push(json!({"text":text}));
                        }
                        p.extend(
                            calls.iter().map(|c| json!({"functionCall":{"name":c.name,"args":c.input}})),
                        );
                        json!({"role":"model","parts":p})
                    })
                }
                Message::Tools { results } => {
                    let mut p: Vec<Value> = results
                        .iter()
                        .map(|r| {
                            let key = if r.is_error { "error" } else { "result" };
                            json!({"functionResponse":{"name":r.name,"response":{key:r.text}}})
                        })
                        .collect();
                    p.extend(results.iter().flat_map(|r| r.images.iter().map(image)));
                    json!({"role":"user","parts":p})
                }
            })
            .collect();
        let mut body = json!({"contents": contents, "generationConfig": {"maxOutputTokens": req.max_tokens}});
        if !req.system.is_empty() {
            body["systemInstruction"] = json!({"parts":[{"text":req.system}]});
        }
        if !req.tools.is_empty() {
            body["tools"] = json!([{"functionDeclarations": req.tools.iter().map(|t| {
                json!({"name":t.name,"description":t.description,"parametersJsonSchema":t.schema})
            }).collect::<Vec<_>>()}]);
        }
        body
    }

    fn gemini_reply(&self, v: Value) -> Result<Response, AiError> {
        if v["promptFeedback"]["blockReason"].is_string() {
            return Err(AiError::Refused);
        }
        let c = &v["candidates"][0];
        if matches!(c["finishReason"].as_str(), Some("SAFETY" | "PROHIBITED_CONTENT" | "BLOCKLIST")) {
            return Err(AiError::Refused);
        }
        let parts = c["content"]["parts"].as_array().cloned().unwrap_or_default();
        if parts.is_empty() && c["finishReason"] != "MAX_TOKENS" {
            return Err(AiError::Malformed(format!("leeg antwoord ({})", str(&c["finishReason"]))));
        }
        let text = parts.iter().filter(|p| p["thought"] != true).filter_map(|p| p["text"].as_str()).collect();
        let calls = parts
            .iter()
            .filter(|p| p["functionCall"].is_object())
            .enumerate()
            .map(|(i, p)| ToolCall {
                id: format!("call_{i}"),
                name: str(&p["functionCall"]["name"]),
                input: p["functionCall"].get("args").cloned().unwrap_or(json!({})),
            })
            .collect();
        let u = &v["usageMetadata"];
        let cached = int(&u["cachedContentTokenCount"]);
        Ok(Response {
            text,
            calls,
            native: Native { model: self.model.clone(), content: json!({"role":"model","parts":parts}) },
            usage: Usage {
                input: int(&u["promptTokenCount"]).saturating_sub(cached),
                cached,
                output: int(&u["candidatesTokenCount"]) + int(&u["thoughtsTokenCount"]),
            },
            truncated: c["finishReason"] == "MAX_TOKENS",
        })
    }

    // --- Models and transcription ------------------------------------------------------------

    pub async fn models(&self) -> Result<Vec<ModelInfo>, AiError> {
        let url = match self.kind {
            ProviderKind::Anthropic => format!("{}/v1/models?limit=1000", self.base),
            ProviderKind::Gemini => format!("{}/models?pageSize=1000", self.base),
            _ => format!("{}/models", self.base),
        };
        let v = self.send(|| self.http.get(&url)).await?;
        let list = v["data"].as_array().or(v["models"].as_array()).cloned().unwrap_or_default();
        let mut out: Vec<ModelInfo> = list
            .iter()
            .filter(|m| {
                self.kind != ProviderKind::Gemini
                    || m["supportedGenerationMethods"]
                        .as_array()
                        .is_some_and(|a| a.contains(&json!("generateContent")))
            })
            .filter_map(|m| {
                let id = m["id"].as_str().or(m["name"].as_str())?.trim_start_matches("models/").to_string();
                let per_million = |v: &Value| v.as_str().and_then(|s| s.parse::<f64>().ok()).map(|p| p * 1e6);
                let price =
                    match (per_million(&m["pricing"]["prompt"]), per_million(&m["pricing"]["completion"])) {
                        (Some(input), Some(output)) if input >= 0.0 && output >= 0.0 => Some(Price {
                            input,
                            output,
                            cached: per_million(&m["pricing"]["input_cache_read"]),
                        }),
                        _ => pricing::known(self.kind, &id),
                    };
                let name =
                    m["display_name"].as_str().or(m["displayName"].as_str()).unwrap_or(&id).to_string();
                Some(ModelInfo { id, name, price })
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(out)
    }

    /// Speech to text through an OpenAI-compatible `/audio/transcriptions` endpoint.
    /// Returns (language, [(word, start, end)]).
    pub async fn transcribe(
        &self,
        audio: Vec<u8>,
        language: Option<&str>,
    ) -> Result<(String, Vec<(String, f64, f64)>), AiError> {
        if matches!(self.kind, ProviderKind::Anthropic | ProviderKind::Gemini) {
            return Err(AiError::Api {
                status: 400,
                message: "deze provider kan geen spraak uitschrijven".into(),
            });
        }
        let url = format!("{}/audio/transcriptions", self.base);
        let v = self
            .send(|| {
                let file = reqwest::multipart::Part::bytes(audio.clone())
                    .file_name("audio.mp3")
                    .mime_str("audio/mpeg")
                    .expect("valid mime type");
                let mut form = reqwest::multipart::Form::new()
                    .part("file", file)
                    .text("model", self.model.clone())
                    .text("response_format", "verbose_json")
                    .text("timestamp_granularities[]", "word");
                if let Some(l) = language {
                    form = form.text("language", l.to_string());
                }
                self.http.post(&url).multipart(form)
            })
            .await?;
        let words = v["words"].as_array().ok_or_else(|| {
            AiError::Malformed(
                "het transcript bevat geen tijden per woord; kies een model dat die wel geeft".into(),
            )
        })?;
        Ok((
            str(&v["language"]),
            words
                .iter()
                .filter_map(|w| {
                    Some((w["word"].as_str()?.trim().to_string(), w["start"].as_f64()?, w["end"].as_f64()?))
                })
                .collect(),
        ))
    }
}

fn str(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn int(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

fn describe(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "geen antwoord binnen de tijd".into()
    } else if e.is_connect() {
        "verbinding geweigerd of adres onbekend".into()
    } else {
        "verbinding verbroken".into()
    }
}

fn error_message(body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    let m = v["error"]["message"].as_str().or(v["error"].as_str()).or(v["message"].as_str()).unwrap_or(body);
    m.chars().take(400).collect()
}

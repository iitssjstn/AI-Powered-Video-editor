use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Openai,
    Anthropic,
    Gemini,
    Openrouter,
    Nvidia,
    Ollama,
    LmStudio,
    /// Any other server that speaks the OpenAI chat completions protocol.
    Custom,
}

impl ProviderKind {
    pub fn default_url(self) -> &'static str {
        match self {
            Self::Openai => "https://api.openai.com/v1",
            Self::Anthropic => "https://api.anthropic.com",
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta",
            Self::Openrouter => "https://openrouter.ai/api/v1",
            Self::Nvidia => "https://integrate.api.nvidia.com/v1",
            Self::Ollama => "http://localhost:11434/v1",
            Self::LmStudio => "http://localhost:1234/v1",
            Self::Custom => "",
        }
    }
    /// Whether the provider can turn speech into text. The others only have chat models.
    pub fn transcribes(self) -> bool {
        !matches!(self, Self::Anthropic | Self::Gemini | Self::Openrouter | Self::Nvidia)
    }
    pub fn needs_key(self) -> bool {
        matches!(self, Self::Openai | Self::Anthropic | Self::Gemini | Self::Openrouter | Self::Nvidia)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Part {
    Text {
        text: String,
    },
    /// Base64 JPEG.
    Image {
        data: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub input: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolResult {
    pub id: String,
    pub name: String,
    pub text: String,
    #[serde(default)]
    pub images: Vec<String>,
    #[serde(default)]
    pub is_error: bool,
}

/// The provider's own representation of an assistant turn. Reasoning blocks and signatures
/// must be sent back unchanged, but only to the model that wrote them.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Native {
    pub model: String,
    pub content: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Message {
    User { parts: Vec<Part> },
    Assistant { text: String, calls: Vec<ToolCall>, native: Option<Native> },
    Tools { results: Vec<ToolResult> },
}

impl Message {
    pub fn user(text: impl Into<String>) -> Self {
        Self::User { parts: vec![Part::Text { text: text.into() }] }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub schema: Value,
}

#[derive(Debug, Clone, Default)]
pub struct Request {
    pub system: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolDef>,
    pub max_tokens: u32,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Usage {
    /// Input tokens billed at the normal rate.
    pub input: u64,
    pub cached: u64,
    pub output: u64,
}

impl std::ops::AddAssign for Usage {
    fn add_assign(&mut self, o: Self) {
        self.input += o.input;
        self.cached += o.cached;
        self.output += o.output;
    }
}

#[derive(Debug, Clone)]
pub struct Response {
    pub text: String,
    pub calls: Vec<ToolCall>,
    pub native: Native,
    pub usage: Usage,
    /// The reply was cut off by the token limit.
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    /// US dollars per million tokens, when the provider publishes it.
    pub price: Option<Price>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    #[serde(default)]
    pub cached: Option<f64>,
}

impl Price {
    pub fn cost(&self, u: &Usage) -> f64 {
        (u.input as f64 * self.input
            + u.cached as f64 * self.cached.unwrap_or(self.input)
            + u.output as f64 * self.output)
            / 1e6
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AiError {
    #[error("de AI-provider is niet bereikbaar: {0}")]
    Network(String),
    #[error("de AI-provider accepteert de API-key niet")]
    Auth,
    #[error("de limiet of het tegoed bij de AI-provider is bereikt: {0}")]
    RateLimit(String),
    #[error("de AI-provider gaf een fout ({status}): {message}")]
    Api { status: u16, message: String },
    #[error("het AI-model heeft deze opdracht geweigerd")]
    Refused,
    #[error("de AI-provider gaf een onverwacht antwoord: {0}")]
    Malformed(String),
    #[error("geannuleerd")]
    Cancelled,
}

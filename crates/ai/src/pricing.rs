use crate::{Price, ProviderKind};

/// Published first-party prices (December 2026). Models that are not listed have no estimate
/// until the user enters a price or the provider reports one.
const CLAUDE: [(&str, f64, f64, f64); 11] = [
    ("claude-fable-5-2", 8.0, 40.0, 0.2),
    ("claude-fable-5-1", 10.0, 50.0, 1.0),
    ("claude-opus-5-6", 4.0, 20.0, 0.2),
    ("claude-opus-5-5", 4.0, 20.0, 0.2),
    ("claude-opus-5", 5.0, 25.0, 0.5),
    ("claude-opus-4-8", 5.0, 25.0, 0.5),
    ("claude-sonnet-5-6", 2.0, 10.0, 0.1),
    ("claude-sonnet-5-5", 2.0, 10.0, 0.1),
    ("claude-sonnet-5", 2.0, 10.0, 0.2),
    ("claude-haiku-5-5", 0.1, 0.5, 0.01),
    ("claude-haiku-4-5", 1.0, 5.0, 0.1),
];

pub fn known(kind: ProviderKind, model: &str) -> Option<Price> {
    match kind {
        ProviderKind::Anthropic => {
            CLAUDE.iter().find(|p| p.0 == model).map(|p| Price { input: p.1, output: p.2, cached: Some(p.3) })
        }
        // Local models, and Nvidia's hosted models, which are free to try within a rate limit.
        ProviderKind::Ollama | ProviderKind::LmStudio | ProviderKind::Nvidia => {
            Some(Price { input: 0.0, output: 0.0, cached: None })
        }
        _ => None,
    }
}

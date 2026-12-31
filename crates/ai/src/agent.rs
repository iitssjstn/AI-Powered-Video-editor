//! The tool loop. What the tools do, and what they are allowed to do, is up to the `Toolbox`.

use crate::*;
use std::future::Future;

#[derive(Debug, Clone, Default)]
pub struct ToolOutput {
    pub text: String,
    pub images: Vec<String>,
    pub is_error: bool,
    /// Stop after this step and hand control back, for example to wait for approval.
    pub pause: bool,
}

pub trait Toolbox: Send + Sync {
    fn definitions(&self) -> Vec<ToolDef>;
    fn call(&self, name: &str, input: serde_json::Value) -> impl Future<Output = ToolOutput> + Send;
}

pub enum Event<'a> {
    Text(&'a str),
    ToolStart(&'a ToolCall),
    ToolEnd(&'a ToolCall, &'a ToolOutput),
    Usage(Usage),
}

pub trait Observer: Send + Sync {
    fn event(&self, event: Event<'_>, messages: &[Message]) -> impl Future<Output = ()> + Send;
    fn cancelled(&self) -> bool;
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Done(String),
    Paused,
    /// The step limit was reached; work so far is kept.
    OutOfSteps,
}

/// Runs until the model stops calling tools. `messages` is only appended to, so provider
/// prompt caches and signed reasoning blocks stay valid.
pub async fn run(
    client: &Client,
    system: &str,
    messages: &mut Vec<Message>,
    tools: &impl Toolbox,
    observer: &impl Observer,
    max_steps: usize,
) -> Result<Outcome, AiError> {
    for _ in 0..max_steps {
        if observer.cancelled() {
            return Err(AiError::Cancelled);
        }
        let request = Request {
            system: system.into(),
            messages: messages.clone(),
            tools: tools.definitions(),
            max_tokens: 16_000,
        };
        let reply = tokio::select! {
            r = client.chat(&request) => r?,
            _ = wait_for_cancel(observer) => return Err(AiError::Cancelled),
        };
        observer.event(Event::Usage(reply.usage), messages).await;
        if !reply.text.trim().is_empty() {
            observer.event(Event::Text(&reply.text), messages).await;
        }
        messages.push(Message::Assistant {
            text: reply.text.clone(),
            calls: reply.calls.clone(),
            native: Some(reply.native),
        });
        if reply.calls.is_empty() {
            if reply.truncated {
                messages.push(Message::user("Your reply was cut off. Continue, using smaller steps."));
                continue;
            }
            return Ok(Outcome::Done(reply.text));
        }
        let mut results = vec![];
        let mut paused = false;
        // In order, because edits build on each other.
        for call in &reply.calls {
            if observer.cancelled() {
                return Err(AiError::Cancelled);
            }
            observer.event(Event::ToolStart(call), messages).await;
            let out = if paused {
                ToolOutput {
                    text: "Skipped: waiting for the user.".into(),
                    is_error: true,
                    ..Default::default()
                }
            } else {
                tools.call(&call.name, call.input.clone()).await
            };
            observer.event(Event::ToolEnd(call, &out), messages).await;
            paused |= out.pause;
            results.push(ToolResult {
                id: call.id.clone(),
                name: call.name.clone(),
                text: out.text,
                images: out.images,
                is_error: out.is_error,
            });
        }
        messages.push(Message::Tools { results });
        if paused {
            return Ok(Outcome::Paused);
        }
    }
    Ok(Outcome::OutOfSteps)
}

async fn wait_for_cancel(observer: &impl Observer) {
    while !observer.cancelled() {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}

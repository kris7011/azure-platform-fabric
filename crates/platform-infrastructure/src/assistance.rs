//! Optional adapter for a model server on this host that speaks the Chat Completions format, such as
//! Ollama or llama.cpp. It sends no credential and offers the model no tools.

use platform_application::assistance::{ModelError, Prompt, TextModel};
use platform_http::{Call, CallError, Limits, LocalClient, Method};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::Semaphore;

use crate::config::ModelConfig;

const PATH: &str = "/v1/chat/completions";
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const MAX_ANSWER_TOKENS: u32 = 900;
/// A local model answers one request at a time, so a longer queue would only produce timeouts.
const CONCURRENT_REQUESTS: usize = 2;

pub struct ChatModel {
    client: LocalClient,
    model: String,
    slots: Semaphore,
}

impl ChatModel {
    pub fn new(config: &ModelConfig) -> Result<Self, CallError> {
        let limits = Limits {
            timeout: config.timeout,
            response_bytes: MAX_RESPONSE_BYTES,
        };
        Ok(Self {
            client: LocalClient::new(&config.endpoint, limits)?,
            model: config.model.clone(),
            slots: Semaphore::new(CONCURRENT_REQUESTS),
        })
    }
}

#[derive(Deserialize)]
struct Completion {
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    message: Message,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct Message {
    content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<serde_json::Value>>,
}

impl TextModel for ChatModel {
    async fn complete(&self, prompt: &Prompt) -> Result<String, ModelError> {
        let _slot = self.slots.try_acquire().map_err(|_| ModelError::Busy)?;
        let body = json!({
            "model": self.model, "stream": false, "temperature": 0, "max_tokens": MAX_ANSWER_TOKENS,
            "response_format": {"type": "json_object"},
            "messages": [
                {"role": "system", "content": prompt.instructions},
                {"role": "user", "content": prompt.data},
            ],
        });
        let reply = self
            .client
            .call(Call {
                method: Method::POST,
                path: PATH,
                headers: &[
                    ("content-type", "application/json"),
                    ("accept", "application/json"),
                ],
                body: body.to_string(),
            })
            .await
            .map_err(|error| match error {
                CallError::Timeout => ModelError::Timeout,
                CallError::TooLarge => ModelError::InvalidAnswer,
                _ => ModelError::Unavailable,
            })?;
        if reply.status != 200 {
            return Err(ModelError::Unavailable);
        }
        let completion: Completion =
            serde_json::from_slice(&reply.body).map_err(|_| ModelError::InvalidAnswer)?;
        let [choice] = completion.choices.as_slice() else {
            return Err(ModelError::InvalidAnswer);
        };
        let complete = matches!(choice.finish_reason.as_deref(), None | Some("stop"));
        let calls_tools = choice
            .message
            .tool_calls
            .as_ref()
            .is_some_and(|calls| !calls.is_empty());
        match &choice.message.content {
            Some(content) if complete && !calls_tools => Ok(content.clone()),
            _ => Err(ModelError::InvalidAnswer),
        }
    }
}

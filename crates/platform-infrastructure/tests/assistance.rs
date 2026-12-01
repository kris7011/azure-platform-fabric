//! Contract tests of the model adapter against a scripted server. No model takes part.

use std::time::{Duration, Instant};

use platform_application::assistance::{Assistant, Draft, Facts, Issue, ModelError, Origin};
use platform_infrastructure::{assistance::ChatModel, config::ModelConfig};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::oneshot,
    time::sleep,
};

const ADVICE: &str = r#"{"summary":"A model wrote this.","points":[],"suggested_manifest":null}"#;

fn facts() -> Facts {
    Facts::Manifest(Draft {
        raw: None,
        outcome: Err(Issue {
            code: "invalid_manifest",
            message: "A fixed message.",
        }),
        current: None,
    })
}

fn model(endpoint: String) -> ChatModel {
    ChatModel::new(&ModelConfig {
        endpoint,
        model: "scripted".into(),
        timeout: Duration::from_millis(400),
    })
    .unwrap()
}

/// Answers one request and returns what it received.
async fn serve(
    status: &'static str,
    body: String,
    delay: Duration,
) -> (String, oneshot::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (sender, receiver) = oneshot::channel();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buffer = [0; 8192];
        loop {
            let count = stream.read(&mut buffer).await.unwrap_or(0);
            request.extend_from_slice(&buffer[..count]);
            let text = String::from_utf8_lossy(&request);
            let complete = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                let length = head
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .map(str::to_owned)
                    })
                    .and_then(|length| length.parse::<usize>().ok())
                    .unwrap_or(0);
                body.len() >= length
            });
            if complete || count == 0 {
                break;
            }
        }
        sleep(delay).await;
        let _ = sender.send(String::from_utf8_lossy(&request).into_owned());
        let response = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.shutdown().await;
    });
    (endpoint, receiver)
}

fn completion(content: Value) -> String {
    json!({"choices": [{"message": {"role": "assistant", "content": content}, "finish_reason": "stop"}]})
        .to_string()
}

async fn advise(status: &'static str, body: String) -> (Origin, Option<ModelError>) {
    let (endpoint, _request) = serve(status, body, Duration::ZERO).await;
    let result = Assistant::new(Some(model(endpoint))).advise(&facts()).await;
    (result.origin, result.degraded)
}

#[tokio::test]
async fn sends_one_bounded_request_without_tools_or_credentials() {
    let (endpoint, request) = serve("200 OK", completion(json!(ADVICE)), Duration::ZERO).await;
    let result = Assistant::new(Some(model(endpoint))).advise(&facts()).await;
    assert_eq!(result.origin, Origin::Model);
    assert_eq!(result.advice.summary, "A model wrote this.");
    let request = request.await.unwrap();
    let (head, body) = request.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("POST /v1/chat/completions HTTP/1.1"));
    assert!(!head.to_ascii_lowercase().contains("authorization"));
    let body: Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["model"], "scripted");
    assert_eq!(body["stream"], false);
    assert!(body.get("tools").is_none());
    assert_eq!(body["messages"].as_array().unwrap().len(), 2);
    // The data message is a JSON document of its own.
    let data = body["messages"][1]["content"].as_str().unwrap();
    assert!(serde_json::from_str::<Value>(data).unwrap().is_object());
}

#[tokio::test]
async fn malformed_answers_fall_back_to_rules() {
    let invalid = (Origin::DeterministicRules, Some(ModelError::InvalidAnswer));
    for body in [
        "not json".to_owned(),
        "{}".to_owned(),
        json!({"choices": []}).to_string(),
        completion(Value::Null),
        completion(json!("plain prose")),
        completion(json!({"object": "instead of text"})),
        json!({"choices": [{"message": {"content": ADVICE}, "finish_reason": "length"}]}).to_string(),
        json!({"choices": [{"message": {"content": ADVICE, "tool_calls": [{"function": {"name": "submit"}}]},
            "finish_reason": "stop"}]})
        .to_string(),
        completion(json!("x".repeat(70 * 1024))),
    ] {
        assert_eq!(advise("200 OK", body.clone()).await, invalid, "{body:.80}");
    }
}

#[tokio::test]
async fn provider_failures_are_classified() {
    let unavailable = (Origin::DeterministicRules, Some(ModelError::Unavailable));
    for status in [
        "500 Internal Server Error",
        "429 Too Many Requests",
        "302 Found",
    ] {
        assert_eq!(
            advise(status, completion(json!(ADVICE))).await,
            unavailable,
            "{status}"
        );
    }
}

#[tokio::test]
async fn a_slow_model_is_abandoned_at_the_deadline() {
    let (endpoint, _request) =
        serve("200 OK", completion(json!(ADVICE)), Duration::from_secs(5)).await;
    let start = Instant::now();
    let result = Assistant::new(Some(model(endpoint))).advise(&facts()).await;
    assert_eq!(result.degraded, Some(ModelError::Timeout));
    assert!(start.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn a_third_concurrent_request_is_refused_and_a_dropped_one_frees_its_slot() {
    // The listener accepts connections and never answers.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let assistant = Assistant::new(Some(
        ChatModel::new(&ModelConfig {
            endpoint,
            model: "scripted".into(),
            timeout: Duration::from_secs(20),
        })
        .unwrap(),
    ));
    let facts = facts();
    let hold = async { tokio::join!(assistant.advise(&facts), assistant.advise(&facts)) };
    tokio::select! {
        _ = hold => panic!("the requests were answered"),
        () = async {
            sleep(Duration::from_millis(100)).await;
            let third = assistant.advise(&facts).await;
            assert_eq!(third.degraded, Some(ModelError::Busy));
        } => {}
    }
    // Leaving the select dropped both requests, as a disconnecting client does.
    let next = tokio::time::timeout(Duration::from_millis(200), assistant.advise(&facts)).await;
    assert!(next.is_err(), "the request did not reach the model again");
}

use anyhow::{anyhow, Result};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::process::Command;
use std::time::Instant;

/// Receiver for streamed model output. Plain mode prints, the TUI sends events.
pub trait Sink: Send + Sync {
    fn delta(&self, text: &str);
    /// Approximate progress while the model streams (chars written so far, seconds).
    fn progress(&self, _chars: usize, _secs: f64) {}
    /// A status line from the agent (tool call, tool result, error).
    fn note(&self, text: &str) {
        let _ = text;
    }
}

pub struct PlainSink;

impl Sink for PlainSink {
    fn delta(&self, text: &str) {
        use std::io::Write;
        print!("{text}");
        let _ = std::io::stdout().flush();
    }
    fn note(&self, text: &str) {
        println!("\x1b[2m{text}\x1b[0m");
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Message {
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tool_name: Option<String>,
}

impl Message {
    pub fn system(s: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: Some(s.into()),
            ..Default::default()
        }
    }
    pub fn user(s: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: Some(s.into()),
            ..Default::default()
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ToolCall {
    pub function: FunctionCall,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct FunctionCall {
    pub name: String,
    #[serde(default)]
    pub arguments: Value,
}

impl FunctionCall {
    /// Arguments can arrive as a JSON object or as a JSON string.
    pub fn args(&self) -> Value {
        match &self.arguments {
            Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
            other => other.clone(),
        }
    }
}

pub struct Turn {
    pub message: Message,
    pub tokens: u64,
    pub eval_ns: u64,
    pub prompt_tokens: u64,
}

/// Some models (e.g. qwen2.5-coder with the Ollama template) put the tool call
/// in the text instead of the `tool_calls` field. Pull those out of the text.
pub fn extract_tool_calls(text: &str) -> Vec<ToolCall> {
    let mut candidates: Vec<String> = Vec::new();

    // 1. <tool_call>{...}</tool_call> blocks
    let mut rest = text;
    while let Some(start) = rest.find("<tool_call>") {
        let after = &rest[start + 11..];
        let Some(end) = after.find("</tool_call>") else {
            rest = after;
            continue;
        };
        candidates.push(after[..end].trim().to_string());
        rest = &after[end..];
    }

    // 2. the whole text
    let trimmed = text.trim();
    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        candidates.push(trimmed.to_string());
    }

    // 3. every balanced {...} block in the text
    if candidates.is_empty() {
        let chars: Vec<char> = trimmed.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '{' {
                let mut depth = 0i32;
                let mut j = i;
                let mut in_str = false;
                let mut esc = false;
                while j < chars.len() {
                    let c = chars[j];
                    if in_str {
                        if esc {
                            esc = false;
                        } else if c == '\\' {
                            esc = true;
                        } else if c == '"' {
                            in_str = false;
                        }
                    } else if c == '"' {
                        in_str = true;
                    } else if c == '{' {
                        depth += 1;
                    } else if c == '}' {
                        depth -= 1;
                        if depth == 0 {
                            candidates.push(chars[i..=j].iter().collect());
                            i = j;
                            break;
                        }
                    }
                    j += 1;
                }
            }
            i += 1;
        }
    }

    let mut calls = Vec::new();
    for c in candidates {
        let Ok(v) = serde_json::from_str::<Value>(&c) else {
            continue;
        };
        let f = if v.get("function").is_some() {
            &v["function"]
        } else {
            &v
        };
        let Some(name) = f.get("name").and_then(|n| n.as_str()) else {
            continue;
        };
        let args = f
            .get("arguments")
            .or_else(|| f.get("parameters"))
            .cloned()
            .unwrap_or(Value::Null);
        calls.push(ToolCall {
            function: FunctionCall {
                name: name.to_string(),
                arguments: args,
            },
        });
    }
    calls
}

#[derive(Clone)]
pub struct Ollama {
    pub host: String,
    client: reqwest::Client,
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max).collect();
    format!("{cut}\n...[truncated, {} chars total]", s.chars().count())
}

impl Ollama {
    pub fn new() -> Self {
        let host = std::env::var("OLLAMA_HOST").unwrap_or_else(|_| "http://127.0.0.1:11434".into());
        let host = if host.starts_with("http") {
            host
        } else {
            format!("http://{host}")
        };
        let client = reqwest::Client::builder()
            .user_agent("localharness/0.1")
            .connect_timeout(std::time::Duration::from_secs(5))
            .build()
            .expect("http client");
        Self { host, client }
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.client
    }

    /// Read the local model list from `ollama list` (fallback: /api/tags).
    pub fn list_models() -> Result<Vec<String>> {
        if let Ok(out) = Command::new("ollama").arg("list").output() {
            let text = String::from_utf8_lossy(&out.stdout);
            let mut names = Vec::new();
            for (i, line) in text.lines().enumerate() {
                let line = line.trim();
                if line.is_empty() || (i == 0 && line.starts_with("NAME")) {
                    continue;
                }
                if let Some(name) = line.split_whitespace().next() {
                    names.push(name.to_string());
                }
            }
            if !names.is_empty() {
                return Ok(names);
            }
        }
        Ok(Vec::new())
    }

    async fn list_models_http(&self) -> Result<Vec<String>> {
        let resp = self
            .client
            .get(format!("{}/api/tags", self.host))
            .send()
            .await?;
        let v: Value = resp.json().await?;
        Ok(v["models"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|m| m["name"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default())
    }

    pub async fn ensure_running(&self) -> Result<()> {
        if self
            .client
            .get(format!("{}/api/tags", self.host))
            .send()
            .await
            .is_ok()
        {
            return Ok(());
        }
        // Try to start the server in the background.
        let _ = Command::new("ollama").arg("serve").spawn();
        for _ in 0..20 {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            if self
                .client
                .get(format!("{}/api/tags", self.host))
                .send()
                .await
                .is_ok()
            {
                return Ok(());
            }
        }
        Err(anyhow!(
            "cannot reach Ollama at {} - run `ollama serve`",
            self.host
        ))
    }

    pub async fn models(&self) -> Result<Vec<String>> {
        let mut names = Self::list_models()?;
        if names.is_empty() {
            names = self.list_models_http().await?;
        }
        Ok(names)
    }

    /// Send the conversation and stream the assistant text into `sink`.
    pub async fn chat(
        &self,
        model: &str,
        messages: &[Message],
        tools: Option<Value>,
        stream: bool,
        sink: &dyn Sink,
    ) -> Result<Turn> {
        let mut body = json!({
            "model": model,
            "messages": messages,
            "stream": stream,
            "options": {
                "temperature": 0.2,
                "num_ctx": std::env::var("LH_NUM_CTX").ok()
                    .and_then(|v| v.parse::<u64>().ok()).unwrap_or(8192),
            }
        });
        if let Some(t) = tools {
            body["tools"] = t;
        }

        let resp = self
            .client
            .post(format!("{}/api/chat", self.host))
            .json(&body)
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(anyhow!("ollama error {status}: {}", truncate(&text, 500)));
        }

        if !stream {
            let v: Value = resp.json().await?;
            let mut m: Message = serde_json::from_value(v["message"].clone()).unwrap_or_default();
            m.role = "assistant".into();
            let has_calls = m
                .tool_calls
                .as_ref()
                .map(|c| !c.is_empty())
                .unwrap_or(false);
            if !has_calls {
                if let Some(c) = &m.content {
                    let calls = extract_tool_calls(c);
                    if !calls.is_empty() {
                        m.tool_calls = Some(calls);
                        m.content = None;
                    }
                }
            }
            if let Some(c) = &m.content {
                if !c.is_empty() {
                    sink.delta(c);
                }
            }
            return Ok(Turn {
                message: m,
                tokens: v["eval_count"].as_u64().unwrap_or(0),
                eval_ns: v["eval_duration"].as_u64().unwrap_or(0),
                prompt_tokens: v["prompt_eval_count"].as_u64().unwrap_or(0),
            });
        }

        let start = Instant::now();
        let mut out = String::new();
        let mut chars_seen = 0usize;
        let mut calls: Vec<ToolCall> = Vec::new();
        let mut print_mode: Option<bool> = None;
        let mut tokens = 0u64;
        let mut eval_ns = 0u64;
        let mut prompt_tokens = 0u64;
        let mut buf = Vec::<u8>::new();
        let mut bytes = resp.bytes_stream();

        macro_rules! emit {
            ($c:expr) => {{
                out.push_str($c);
                match print_mode {
                    None => {
                        // Undecided: hold back text that may be a JSON tool call.
                        let may_be_call =
                            $c.trim_start().starts_with('{') || $c.contains("<tool_call>");
                        print_mode = Some(!may_be_call);
                        if !may_be_call {
                            sink.delta(&out);
                        }
                    }
                    Some(true) => sink.delta($c),
                    Some(false) => {}
                }
            }};
        }

        while let Some(chunk) = bytes.next().await {
            let chunk = chunk?;
            buf.extend_from_slice(&chunk);
            while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&line).trim().to_string();
                if line.is_empty() {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if let Some(err) = v["error"].as_str() {
                    return Err(anyhow!("ollama error: {err}"));
                }
                if let Some(c) = v["message"]["content"].as_str() {
                    if !c.is_empty() {
                        chars_seen += c.chars().count();
                        emit!(c);
                        sink.progress(chars_seen, start.elapsed().as_secs_f64());
                    }
                }
                if let Some(tc) = v["message"]["tool_calls"].as_array() {
                    for t in tc {
                        if let Ok(call) = serde_json::from_value::<ToolCall>(t.clone()) {
                            calls.push(call);
                        }
                    }
                }
                if v["done"].as_bool() == Some(true) {
                    tokens = v["eval_count"].as_u64().unwrap_or(0);
                    eval_ns = v["eval_duration"].as_u64().unwrap_or(0);
                    prompt_tokens = v["prompt_eval_count"].as_u64().unwrap_or(0);
                }
            }
        }

        if calls.is_empty() && !out.trim().is_empty() {
            let parsed = extract_tool_calls(&out);
            if !parsed.is_empty() {
                calls = parsed;
                out.clear();
            } else if print_mode == Some(false) {
                sink.delta(&out);
            }
        }

        let content = if out.is_empty() { None } else { Some(out) };
        Ok(Turn {
            message: Message {
                role: "assistant".into(),
                content,
                tool_calls: if calls.is_empty() { None } else { Some(calls) },
                tool_name: None,
            },
            tokens,
            eval_ns,
            prompt_tokens,
        })
    }
}

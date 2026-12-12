use crate::ollama::{Cancel, Message, Ollama, Sink};
use crate::tools::{self, ConfirmReq};
use anyhow::{anyhow, Result};
use tokio::sync::mpsc;

pub const MAX_TOOL_ROUNDS: usize = 16;

#[derive(Default, Clone, Copy)]
pub struct Stats {
    pub tokens: u64,
    pub eval_ns: u64,
    pub prompt_tokens: u64,
}

impl Stats {
    pub fn tokens_per_sec(&self) -> Option<f64> {
        if self.tokens == 0 || self.eval_ns == 0 {
            return None;
        }
        Some(self.tokens as f64 / (self.eval_ns as f64 / 1e9))
    }
    pub fn merged(self, other: Stats) -> Stats {
        Stats {
            tokens: self.tokens + other.tokens,
            eval_ns: self.eval_ns + other.eval_ns,
            prompt_tokens: self.prompt_tokens + other.prompt_tokens,
        }
    }
}

/// Run one user turn: stream the model, run the tools it asks for, repeat.
pub async fn turn(
    o: &Ollama,
    model: &str,
    messages: &mut Vec<Message>,
    root: &std::path::Path,
    yolo: bool,
    sink: &dyn Sink,
    ask: Option<&mpsc::UnboundedSender<ConfirmReq>>,
    cancel: Option<&Cancel>,
) -> Result<Stats> {
    let mut total = Stats::default();
    for round in 0..MAX_TOOL_ROUNDS {
        if cancel.map(|c| c.is_stopped()).unwrap_or(false) {
            sink.note("(stopped by user)");
            return Ok(total);
        }
        let stream = round == 0;
        let t = o
            .chat(model, messages, Some(tools::definitions()), stream, sink, cancel)
            .await?;
        total = total.merged(Stats {
            tokens: t.tokens,
            eval_ns: t.eval_ns,
            prompt_tokens: t.prompt_tokens,
        });

        if t.stopped {
            if let Some(content) = t.message.content.clone() {
                if !content.trim().is_empty() {
                    messages.push(Message {
                        role: "assistant".into(),
                        content: Some(content),
                        ..Default::default()
                    });
                }
            }
            sink.note("(stopped by user)");
            return Ok(total);
        }

        let calls = t.message.tool_calls.clone().unwrap_or_default();
        if calls.is_empty() {
            if t.message
                .content
                .as_deref()
                .map(|c| c.trim().is_empty())
                .unwrap_or(true)
            {
                sink.note("(no answer from the model)");
            }
            messages.push(Message {
                role: "assistant".into(),
                content: t.message.content.clone(),
                ..Default::default()
            });
            return Ok(total);
        }

        messages.push(t.message);
        for (i, call) in calls.iter().enumerate() {
            if cancel.map(|c| c.is_stopped()).unwrap_or(false) {
                // Answer the pending calls so the chat stays valid for the next turn.
                for extra in &calls[i..] {
                    messages.push(Message {
                        role: "tool".into(),
                        content: Some("User stopped the turn.".into()),
                        tool_name: Some(extra.function.name.clone()),
                        tool_calls: None,
                        ..Default::default()
                    });
                }
                sink.note("(stopped by user)");
                return Ok(total);
            }
            let name = call.function.name.clone();
            let args = call.function.args();
            let short = serde_json::to_string(&args).unwrap_or_default();
            sink.note(&format!(
                "[tool] {name} {}",
                crate::web::truncate(&short, 140)
            ));

            let ctx = tools::Ctx {
                root: root.to_path_buf(),
                client: o.http(),
                yolo,
                ask,
            };
            let result = tools::run(&ctx, &name, args).await;
            let first = result.lines().take(2).collect::<Vec<_>>().join(" / ");
            sink.note(&format!("[tool] -> {}", crate::web::truncate(&first, 140)));

            messages.push(Message {
                role: "tool".into(),
                content: Some(result),
                tool_name: Some(name),
                tool_calls: None,
                ..Default::default()
            });
        }
    }
    Err(anyhow!("stopped after {MAX_TOOL_ROUNDS} tool rounds"))
}

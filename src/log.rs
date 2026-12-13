//! The work log: the only memory the harness keeps.
//!
//! The harness has no context window: it does not keep chat history and does not
//! send earlier messages back to the model. Instead the model writes short
//! point-form notes into a log file, and the log goes into the system prompt of
//! the next request. The log is trimmed to a token budget (10k by default).

use anyhow::Result;
use std::path::{Path, PathBuf};

/// The log must not grow past this many tokens.
pub const DEFAULT_MAX_TOKENS: usize = 10_000;

/// Rough token count. About 4 characters per token.
pub fn estimate_tokens(s: &str) -> usize {
    (s.chars().count() + 3) / 4
}

pub fn log_path(root: &Path) -> PathBuf {
    root.join(".lh").join("log.md")
}

/// Token budget from `LH_LOG_TOKENS`, default 10000.
pub fn max_tokens() -> usize {
    std::env::var("LH_LOG_TOKENS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(DEFAULT_MAX_TOKENS)
}

/// Read the log. An empty string means "no log yet".
pub fn load(root: &Path) -> String {
    std::fs::read_to_string(log_path(root)).unwrap_or_default()
}

/// Keep the newest lines that fit the budget and drop the oldest ones.
pub fn fit(text: &str) -> String {
    let max = max_tokens();
    let text = text.trim();
    if estimate_tokens(text) <= max {
        return text.to_string();
    }
    let note = "- (older log lines were removed to stay under the token limit)";
    let mut kept: Vec<&str> = Vec::new();
    let mut used = estimate_tokens(note);
    for line in text.lines().rev() {
        let n = estimate_tokens(line) + 1;
        if used + n > max {
            break;
        }
        kept.push(line);
        used += n;
    }
    kept.reverse();
    let mut out = String::from(note);
    for line in kept {
        out.push('\n');
        out.push_str(line);
    }
    if out.lines().count() == 1 {
        // Not even one line fits: keep the start of the newest line.
        if let Some(last) = text.lines().last() {
            out.push('\n');
            out.push_str(last.trim());
        }
    }
    // Hard cap, so the log never goes over the budget.
    let room = max * 4;
    if out.chars().count() > room {
        out = out.chars().take(room).collect();
    }
    out
}

/// Replace the log, trimmed to the budget. Returns the new token count.
pub fn save(root: &Path, text: &str) -> Result<usize> {
    let fitted = fit(text);
    let path = log_path(root);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, fitted.as_bytes())?;
    Ok(estimate_tokens(&fitted))
}

/// Shorten text to one clean line for the log.
fn one_line(s: &str) -> String {
    let mut t: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() > 300 {
        t = t.chars().take(300).collect::<String>();
        t.push('…');
    }
    t
}

/// Record a user request as a `TODO:` line, if that line is not there yet.
/// The harness calls this when the model did not update the log itself, so
/// the next request still knows what the user asked for.
pub fn remember(root: &Path, request: &str) -> Result<usize> {
    let line = format!("TODO: {}", one_line(request));
    let mut text = load(root);
    if text.lines().any(|l| l.trim() == line) {
        return Ok(estimate_tokens(&text));
    }
    if !text.trim().is_empty() {
        text.push('\n');
    }
    text.push_str(&line);
    save(root, &text)
}

/// Delete the log. It starts empty again on the next turn.
pub fn clear(root: &Path) -> Result<()> {
    let path = log_path(root);
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    Ok(())
}

/// The log part of the system prompt, with the rules for writing it.
pub fn section(root: &Path) -> String {
    let max = max_tokens();
    let text = load(root);
    let mut s = String::from(
        "\n\nWORK LOG (your only memory)\n\
This harness has no context window and keeps no chat history. Each request holds only \
this system prompt, the log below and the new user request. Nothing else is remembered.\n\
- The log is short point-form notes in English: one line per item.\n\
- `TODO:` is what the user told us to do, or what still must be done.\n\
- `DONE:` is what is already done.\n\
- When an item is done, move it to DONE. When it is no longer needed, delete the line.\n\
- Do not put prose, code or long text in the log. Keep it to the point.\n",
    );
    s.push_str(&format!(
        "The log must stay under {max} tokens.\n\n--- log start ---\n"
    ));
    if text.trim().is_empty() {
        s.push_str("(the log is empty)\n");
    } else {
        s.push_str(text.trim());
        s.push_str(&format!(
            "\n[about {} tokens]\n",
            estimate_tokens(&text)
        ));
    }
    s.push_str("--- log end ---\n");
    s.push_str(
        "\nREMINDER: your message is not memory. Before you finish the request, call the \
update_log tool with the full new log: what the user told us, what is done (DONE:), \
what is still to do (TODO:). Never write log lines as normal text.",
    );
    s
}

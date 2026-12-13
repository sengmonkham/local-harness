use crate::web;
use anyhow::Result;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Tool schemas sent to Ollama.
pub fn definitions() -> Value {
    json!([
        {
            "type": "function",
            "function": {
                "name": "update_log",
                "description": "REQUIRED at the end of every request. Replace the whole work log, your only memory. Write what the user told us (TODO:) and what is already done (DONE:) in short point form. Delete lines that are done and no longer needed.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "content": {"type": "string", "description": "The full new log text: TODO: and DONE: lines only"}
                    },
                    "required": ["content"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "list_dir",
                "description": "List files and folders in a directory (relative to the project root).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": {"type": "string", "description": "Directory path, default '.'"}
                    }
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "read_file",
                "description": "Read a text file. Returns numbered lines. Use offset and limit for big files.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": {"type": "string"},
                        "offset": {"type": "integer", "description": "First line, 1-based"},
                        "limit": {"type": "integer", "description": "Max lines to read, default 400"}
                    },
                    "required": ["path"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "write_file",
                "description": "Create a file or replace all of its content. Parent folders are created.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": {"type": "string"},
                        "content": {"type": "string"}
                    },
                    "required": ["path", "content"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "edit_file",
                "description": "Replace one exact block of text in a file with new text. old_text must match the file exactly.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": {"type": "string"},
                        "old_text": {"type": "string"},
                        "new_text": {"type": "string"}
                    },
                    "required": ["path", "old_text", "new_text"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "search_files",
                "description": "Search file contents with a plain-text query and return matching lines.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": {"type": "string"},
                        "path": {"type": "string", "description": "Directory to search, default '.'"}
                    },
                    "required": ["query"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "run_command",
                "description": "Run a shell command in the project root and return stdout and stderr.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "command": {"type": "string"}
                    },
                    "required": ["command"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "use_skill",
                "description": "Load a skill by name. Returns its rules. Follow them for the rest of the session.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "name": {"type": "string", "description": "Skill name from the system prompt"}
                    },
                    "required": ["name"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "browser_open",
                "description": "Open a web page in Chrome and return its text and its controls. Use this before any other browser tool.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "url": {"type": "string", "description": "Page address"}
                    },
                    "required": ["url"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "browser_snapshot",
                "description": "Read the current page: text plus the visible links and form fields, each with an id.",
                "parameters": {"type": "object", "properties": {}}
            }
        },
        {
            "type": "function",
            "function": {
                "name": "browser_click",
                "description": "Click a link, button or checkbox. target is the control id from the snapshot, or a CSS selector.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "target": {"type": "string", "description": "Control id from the snapshot, or a CSS selector"}
                    },
                    "required": ["target"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "browser_type",
                "description": "Type text into a form field. target is the control id from the snapshot, or a CSS selector. Set submit to true to send the form.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "target": {"type": "string", "description": "Control id from the snapshot, or a CSS selector"},
                        "text": {"type": "string"},
                        "submit": {"type": "boolean", "description": "Send the form after typing, default false"}
                    },
                    "required": ["target", "text"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "browser_eval",
                "description": "Run JavaScript in the current page and return the JSON result. Use it to scrape lists, tables and links.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "expression": {"type": "string", "description": "JavaScript expression"}
                    },
                    "required": ["expression"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "browser_close",
                "description": "Close the page tab the harness controls.",
                "parameters": {"type": "object", "properties": {}}
            }
        },
        {
            "type": "function",
            "function": {
                "name": "web_search",
                "description": "Search the internet and return result titles and links.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": {"type": "string"}
                    },
                    "required": ["query"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "web_fetch",
                "description": "Download a web page and return its readable text.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "url": {"type": "string"}
                    },
                    "required": ["url"]
                }
            }
        }
    ])
}

/// A question for the user ("run `cargo test` ?"). The UI answers on `reply`.
pub struct ConfirmReq {
    pub prompt: String,
    pub reply: tokio::sync::oneshot::Sender<bool>,
}

pub struct Ctx<'a> {
    pub root: PathBuf,
    pub client: &'a reqwest::Client,
    pub yolo: bool,
    pub ask: Option<&'a tokio::sync::mpsc::UnboundedSender<ConfirmReq>>,
}

fn resolve(root: &Path, p: &str) -> PathBuf {
    let path = Path::new(p);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

fn s(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or("").to_string()
}

/// Commands that can delete data, change the machine or leave it. These ask first.
/// Normal work (build, test, read, git status, writes inside the project) does not ask.
fn is_sensitive(cmd: &str) -> bool {
    let lower = cmd.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| c.is_whitespace() || ";&|()`$<>".contains(c))
        .filter(|w| !w.is_empty())
        .collect();

    const ALONE: &[&str] = &[
        "sudo", "doas", "rm", "rmdir", "dd", "mkfs", "shutdown", "reboot", "halt",
        "kill", "killall", "pkill", "chmod", "chown", "chgrp", "launchctl", "diskutil",
    ];
    if words.iter().any(|w| ALONE.contains(w)) {
        return true;
    }

    for pair in words.windows(2) {
        let sensitive = matches!(
            (pair[0], pair[1]),
            ("git", "push")
                | ("git", "reset")
                | ("git", "clean")
                | ("git", "checkout")
                | ("git", "rebase")
                | ("git", "branch")
                | ("npm", "publish")
                | ("cargo", "publish")
                | ("npm", "install")
                | ("npm", "i")
                | ("npm", "uninstall")
                | ("pip", "install")
                | ("pip3", "install")
                | ("cargo", "install")
                | ("brew", "install")
                | ("brew", "uninstall")
                | ("brew", "upgrade")
                | ("docker", "run")
                | ("docker", "rm")
                | ("docker", "system")
                | ("defaults", "write")
        );
        if sensitive {
            return true;
        }
    }

    // Piping a download into a shell, or writing to a device.
    lower.contains("|sh")
        || lower.contains("| sh")
        || lower.contains("|bash")
        || lower.contains("| bash")
        || lower.contains(">/dev/")
        || lower.contains("> /dev/")
}

async fn confirm(ctx: &Ctx<'_>, prompt: &str) -> bool {
    if ctx.yolo {
        return true;
    }
    if let Some(tx) = ctx.ask {
        let (reply, wait) = tokio::sync::oneshot::channel();
        if tx
            .send(ConfirmReq {
                prompt: prompt.to_string(),
                reply,
            })
            .is_err()
        {
            return false;
        }
        return wait.await.unwrap_or(false);
    }
    print!("{prompt} [y/N] ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).is_err() {
        return false;
    }
    let l = line.trim().to_lowercase();
    l == "y" || l == "yes"
}

pub async fn run(ctx: &Ctx<'_>, name: &str, raw_args: Value) -> String {
    match inner(ctx, name, raw_args).await {
        Ok(v) => v,
        Err(e) => format!("ERROR: {e}"),
    }
}

async fn inner(ctx: &Ctx<'_>, name: &str, a: Value) -> Result<String> {
    match name {
        "list_dir" => {
            let p = {
                let d = s(&a, "path");
                if d.is_empty() {
                    ".".to_string()
                } else {
                    d
                }
            };
            let dir = resolve(&ctx.root, &p);
            let mut entries: Vec<String> = Vec::new();
            for e in std::fs::read_dir(&dir)? {
                let e = e?;
                let ft = e.file_type()?;
                let suffix = if ft.is_dir() { "/" } else { "" };
                entries.push(format!("{}{}", e.file_name().to_string_lossy(), suffix));
            }
            entries.sort();
            if entries.is_empty() {
                return Ok(format!("(empty directory {})", dir.display()));
            }
            Ok(format!(
                "{} entries in {}:\n{}",
                entries.len(),
                dir.display(),
                entries.join("\n")
            ))
        }
        "read_file" => {
            let path = resolve(&ctx.root, &s(&a, "path"));
            let text = std::fs::read_to_string(&path)
                .map_err(|e| anyhow::anyhow!("cannot read {}: {e}", path.display()))?;
            let offset = a["offset"].as_u64().unwrap_or(1).max(1) as usize;
            let limit = a["limit"].as_u64().unwrap_or(400).clamp(1, 3000) as usize;
            let lines: Vec<&str> = text.lines().collect();
            let total = lines.len();
            let end = (offset + limit - 1).min(total);
            let mut out = String::new();
            for i in offset..=end {
                if let Some(l) = lines.get(i - 1) {
                    out.push_str(&format!("{i:>5}  {l}\n"));
                }
            }
            if end < total {
                out.push_str(&format!("...[{} of {total} lines shown]", end));
            }
            Ok(format!("{}\n{}", path.display(), out))
        }
        "write_file" => {
            let path = resolve(&ctx.root, &s(&a, "path"));
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let content = s(&a, "content");
            std::fs::write(&path, &content)?;
            Ok(format!(
                "Wrote {} bytes to {}",
                content.len(),
                path.display()
            ))
        }
        "edit_file" => {
            let path = resolve(&ctx.root, &s(&a, "path"));
            let old = s(&a, "old_text");
            let new = s(&a, "new_text");
            if old.is_empty() {
                return Ok("ERROR: old_text is empty".into());
            }
            let text = std::fs::read_to_string(&path)
                .map_err(|e| anyhow::anyhow!("cannot read {}: {e}", path.display()))?;
            let count = text.matches(&old).count();
            if count == 0 {
                return Ok(format!(
                    "ERROR: old_text not found in {}. Read the file again and copy the exact text.",
                    path.display()
                ));
            }
            let updated = text.replacen(&old, &new, 1);
            std::fs::write(&path, &updated)?;
            Ok(format!(
                "Edited {} ({} match{} found, replaced 1)",
                path.display(),
                count,
                if count == 1 { "" } else { "es" }
            ))
        }
        "search_files" => {
            let q = s(&a, "query");
            if q.is_empty() {
                return Ok("ERROR: query is empty".into());
            }
            let dir = {
                let d = s(&a, "path");
                if d.is_empty() {
                    ctx.root.clone()
                } else {
                    resolve(&ctx.root, &d)
                }
            };
            let out = tokio::process::Command::new("rg")
                .args([
                    "--line-number",
                    "--no-heading",
                    "--color",
                    "never",
                    "-m",
                    "3",
                    "-F",
                ])
                .arg(&q)
                .arg(&dir)
                .output()
                .await;
            match out {
                Ok(o) if !o.stdout.is_empty() => {
                    Ok(web::truncate(&String::from_utf8_lossy(&o.stdout), 6000))
                }
                Ok(_) => Ok(format!("No matches for \"{q}\".")),
                Err(_) => Ok("ERROR: ripgrep (rg) is not available".into()),
            }
        }
        "run_command" => {
            let cmd = s(&a, "command");
            if cmd.is_empty() {
                return Ok("ERROR: command is empty".into());
            }
            if is_sensitive(&cmd) && !confirm(ctx, &format!("run `{cmd}` ?")).await {
                return Ok("User rejected the command.".into());
            }
            let fut = tokio::process::Command::new("sh")
                .arg("-c")
                .arg(&cmd)
                .current_dir(&ctx.root)
                .output();
            let out = match tokio::time::timeout(Duration::from_secs(120), fut).await {
                Ok(r) => r?,
                Err(_) => return Ok("ERROR: command timed out after 120s".into()),
            };
            let mut text = String::new();
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            if !stdout.trim().is_empty() {
                text.push_str(&stdout);
            }
            if !stderr.trim().is_empty() {
                text.push_str("\n[stderr]\n");
                text.push_str(&stderr);
            }
            if text.trim().is_empty() {
                text = format!("(exit code {})", out.status.code().unwrap_or(-1));
            }
            Ok(web::truncate(&text, 8000))
        }
        "update_log" => {
            let content = s(&a, "content");
            let tokens = crate::log::save(&ctx.root, &content)?;
            Ok(format!(
                "Log saved (about {tokens} tokens). This log is your memory for the next request."
            ))
        }
        "use_skill" => {
            let name = s(&a, "name");
            match crate::skills::find(&ctx.root, &name) {
                Some(sk) => Ok(format!(
                    "Skill `{}` loaded. Follow these rules for the rest of the session.\n\n{}",
                    sk.name,
                    sk.body()?
                )),
                None => {
                    let names: Vec<String> = crate::skills::discover(&ctx.root)
                        .into_iter()
                        .map(|s| s.name)
                        .collect();
                    if names.is_empty() {
                        Ok(format!(
                            "ERROR: no skill named {name}. No skills are installed. Run `lh skills add <git-url>`."
                        ))
                    } else {
                        Ok(format!(
                            "ERROR: no skill named {name}. Installed: {}",
                            names.join(", ")
                        ))
                    }
                }
            }
        }
        "browser_open" => crate::browser::open(&s(&a, "url")).await,
        "browser_snapshot" => crate::browser::snapshot().await,
        "browser_click" => crate::browser::click(&s(&a, "target")).await,
        "browser_type" => {
            crate::browser::type_text(
                &s(&a, "target"),
                &s(&a, "text"),
                a["submit"].as_bool().unwrap_or(false),
            )
            .await
        }
        "browser_eval" => crate::browser::eval(&s(&a, "expression")).await,
        "browser_close" => crate::browser::close().await,
        "web_search" => web::search(ctx.client, &s(&a, "query")).await,
        "web_fetch" => web::fetch(ctx.client, &s(&a, "url"), 14000).await,
        other => Ok(format!("ERROR: unknown tool {other}")),
    }
}

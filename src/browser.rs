//! Control a local Chrome browser through the DevTools protocol.
//!
//! The agent can open a page, read it, click, fill form fields and run JS to
//! scrape data. Chrome runs with its own profile in `~/.localharness/chrome`,
//! so the user's normal browser profile is not touched.

use anyhow::{anyhow, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

const PORT: u16 = 9222;
const MAX_TEXT: usize = 6000;
const MAX_ELS: usize = 150;
const CALL_TIMEOUT: Duration = Duration::from_secs(40);

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Session {
    ws: Ws,
    next_id: u64,
}

static SESSION: OnceLock<Mutex<Option<Session>>> = OnceLock::new();

fn session() -> &'static Mutex<Option<Session>> {
    SESSION.get_or_init(|| Mutex::new(None))
}

impl Session {
    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({"id": id, "method": method, "params": params});
        self.ws
            .send(Message::Text(msg.to_string().into()))
            .await
            .map_err(|e| anyhow!("browser connection lost: {e}"))?;
        let deadline = Instant::now() + CALL_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(anyhow!("browser did not answer {method} in time"));
            }
            let next = tokio::time::timeout(left, self.ws.next())
                .await
                .map_err(|_| anyhow!("browser did not answer {method} in time"))?;
            let Some(frame) = next else {
                return Err(anyhow!("browser closed the connection"));
            };
            let frame = frame.map_err(|e| anyhow!("browser connection error: {e}"))?;
            let text = match frame {
                Message::Text(t) => t.to_string(),
                Message::Close(_) => return Err(anyhow!("browser closed the connection")),
                _ => continue,
            };
            let v: Value = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if v["id"].as_u64() != Some(id) {
                continue; // an event, not our answer
            }
            if let Some(e) = v.get("error") {
                return Err(anyhow!("browser error: {e}"));
            }
            return Ok(v["result"].clone());
        }
    }

    /// Run JS in the page and return the value as JSON.
    async fn eval(&mut self, js: &str) -> Result<Value> {
        let r = self
            .call(
                "Runtime.evaluate",
                json!({
                    "expression": js,
                    "returnByValue": true,
                    "awaitPromise": true,
                    "userGesture": true,
                }),
            )
            .await?;
        if !r["exceptionDetails"].is_null() {
            let msg = r["exceptionDetails"]["exception"]["description"]
                .as_str()
                .or_else(|| r["exceptionDetails"]["text"].as_str())
                .unwrap_or("script error");
            return Err(anyhow!("page script error: {msg}"));
        }
        Ok(r["result"]["value"].clone())
    }
}

fn data_dir() -> PathBuf {
    match std::env::var("HOME") {
        Ok(h) if !h.is_empty() => PathBuf::from(h).join(".localharness"),
        _ => std::env::temp_dir().join("localharness"),
    }
}

fn chrome_exe() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("LH_CHROME") {
        if !p.trim().is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    const CANDIDATES: &[&str] = &[
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/usr/bin/google-chrome",
        "/usr/bin/google-chrome-stable",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
        "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
    ];
    CANDIDATES
        .iter()
        .map(PathBuf::from)
        .find(|p| p.exists())
}

fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(2))
        .build()
        .unwrap_or_default()
}

async fn devtools_ready(c: &reqwest::Client) -> bool {
    c.get(format!("http://127.0.0.1:{PORT}/json/version"))
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false)
}

async fn ensure_browser() -> Result<()> {
    let c = http();
    if devtools_ready(&c).await {
        return Ok(());
    }
    let exe = chrome_exe().ok_or_else(|| {
        anyhow!("Chrome was not found. Set LH_CHROME to the Chrome program path")
    })?;
    let profile = data_dir().join("chrome");
    std::fs::create_dir_all(&profile)?;
    std::process::Command::new(exe)
        .arg(format!("--remote-debugging-port={PORT}"))
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-background-networking")
        .arg("about:blank")
        .spawn()
        .map_err(|e| anyhow!("cannot start Chrome: {e}"))?;
    for _ in 0..60 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if devtools_ready(&c).await {
            return Ok(());
        }
    }
    Err(anyhow!(
        "Chrome did not open its debugging port {PORT}. Close Chrome and try again"
    ))
}

/// URL of a page tab, or a new tab.
async fn page_ws(c: &reqwest::Client) -> Result<String> {
    let list: Value = c
        .get(format!("http://127.0.0.1:{PORT}/json/list"))
        .send()
        .await?
        .json()
        .await?;
    let pages = list.as_array().cloned().unwrap_or_default();
    if let Some(ws) = pages
        .iter()
        .filter(|p| p["type"].as_str() == Some("page"))
        .find_map(|p| p["webSocketDebuggerUrl"].as_str())
    {
        return Ok(ws.to_string());
    }
    let new: Value = c
        .put(format!("http://127.0.0.1:{PORT}/json/new?about:blank"))
        .send()
        .await?
        .json()
        .await?;
    new["webSocketDebuggerUrl"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| anyhow!("cannot open a browser tab"))
}

async fn connect_page() -> Result<Session> {
    let c = http();
    let url = page_ws(&c).await?;
    let (ws, _) = connect_async(&url)
        .await
        .map_err(|e| anyhow!("cannot talk to the browser tab: {e}"))?;
    let mut s = Session { ws, next_id: 1 };
    let _ = s.call("Page.enable", json!({})).await;
    let _ = s.call("Runtime.enable", json!({})).await;
    Ok(s)
}

fn normalize_url(url: &str) -> String {
    let u = url.trim();
    if u.is_empty() {
        return "about:blank".into();
    }
    if u.contains("://") || u.starts_with("about:") {
        u.to_string()
    } else {
        format!("https://{u}")
    }
}

async fn wait_ready(s: &mut Session) -> Result<()> {
    for _ in 0..60 {
        let v = s.eval("document.readyState").await?;
        if v.as_str() == Some("complete") {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    Ok(())
}

/// JS that marks the visible controls with `data-lh-id` and returns the page.
const SNAPSHOT_JS: &str = r#"
(() => {
  const out = [];
  const sel = 'a[href],button,input,textarea,select,[role=button],[role=link],[role=checkbox],[role=radio],[contenteditable=true]';
  let id = 0;
  for (const el of document.querySelectorAll(sel)) {
    const r = el.getBoundingClientRect();
    if (r.width === 0 && r.height === 0) continue;
    if (el.disabled || el.type === 'hidden') continue;
    el.setAttribute('data-lh-id', String(id));
    const text = (el.innerText || el.value || el.getAttribute('aria-label') || el.placeholder || el.name || el.title || '').replace(/\s+/g, ' ').trim().slice(0, 90);
    out.push([
      id,
      el.tagName.toLowerCase(),
      (el.type || '').toLowerCase(),
      text,
      el.name || '',
      el.id || '',
      el.checked === true ? 'checked' : ''
    ].join(' | '));
    id++;
    if (id >= 150) break;
  }
  const body = document.body ? document.body.innerText : '';
  return {
    url: location.href,
    title: document.title,
    text: body.replace(/\n{3,}/g, '\n\n').trim().slice(0, 6000),
    els: out
  };
})()
"#;

async fn snapshot_of(s: &mut Session) -> Result<String> {
    let v = s.eval(SNAPSHOT_JS).await?;
    let mut out = String::new();
    out.push_str(&format!(
        "url: {}\ntitle: {}\n\n{}\n",
        v["url"].as_str().unwrap_or(""),
        v["title"].as_str().unwrap_or(""),
        crate::web::truncate(v["text"].as_str().unwrap_or(""), MAX_TEXT)
    ));
    let els = v["els"].as_array().cloned().unwrap_or_default();
    if els.is_empty() {
        out.push_str("\n(no links or form fields)");
    } else {
        out.push_str(&format!(
            "\ncontrols (id | tag | type | text | name | element id):\n"
        ));
        for (i, e) in els.iter().enumerate() {
            if i >= MAX_ELS {
                out.push_str(&format!("... {} more\n", els.len() - MAX_ELS));
                break;
            }
            out.push_str(&format!("{}\n", e.as_str().unwrap_or("")));
        }
    }
    Ok(out)
}

/// Find an element by snapshot id ("12") or CSS selector.
fn find_js(target: &str) -> String {
    let t = target.trim();
    if let Ok(n) = t.parse::<u64>() {
        format!("document.querySelector('[data-lh-id=\"{n}\"]')")
    } else {
        format!(
            "document.querySelector({})",
            serde_json::to_string(t).unwrap_or_else(|_| "\"body\"".into())
        )
    }
}

async fn session_guard() -> Result<tokio::sync::MutexGuard<'static, Option<Session>>> {
    ensure_browser().await?;
    let mut g = session().lock().await;
    if g.is_none() {
        *g = Some(connect_page().await?);
    }
    Ok(g)
}

async fn navigate(url: &str) -> Result<String> {
    let mut g = session_guard().await?;
    let s = g.as_mut().unwrap();
    match s.call("Page.navigate", json!({"url": url})).await {
        Ok(_) => {}
        Err(e) => {
            *g = None;
            return Err(e);
        }
    }
    let out = match wait_ready(s).await {
        Ok(()) => snapshot_of(s).await,
        Err(e) => Err(e),
    };
    if out.is_err() {
        *g = None;
    }
    out
}

/// Open a URL and return the page snapshot.
pub async fn open(url: &str) -> Result<String> {
    let url = normalize_url(url);
    // Maybe an old tab was closed. One retry with a fresh tab covers that.
    match navigate(&url).await {
        Ok(text) => Ok(text),
        Err(_) => navigate(&url).await,
    }
}

/// Read the current page.
pub async fn snapshot() -> Result<String> {
    let mut g = session_guard().await?;
    let s = g.as_mut().unwrap();
    let out = snapshot_of(s).await;
    if out.is_err() {
        *g = None;
    }
    out
}

/// Click an element by snapshot id or CSS selector.
pub async fn click(target: &str) -> Result<String> {
    let js = format!(
        r#"
(() => {{
  const el = {find};
  if (!el) return {{ ok: false, error: 'element not found' }};
  el.scrollIntoView({{ block: 'center' }});
  el.focus();
  el.click();
  return {{ ok: true, tag: el.tagName.toLowerCase(), text: (el.innerText || el.value || '').trim().slice(0, 80) }};
}})()
"#,
        find = find_js(target)
    );
    let mut g = session_guard().await?;
    let s = g.as_mut().unwrap();
    let out = async {
        let v = s.eval(&js).await?;
        if v["ok"].as_bool() != Some(true) {
            return Ok(format!(
                "click failed: {}",
                v["error"].as_str().unwrap_or("element not found")
            ));
        }
        tokio::time::sleep(Duration::from_millis(600)).await;
        let _ = wait_ready(s).await;
        snapshot_of(s).await
    }
    .await;
    if out.is_err() {
        *g = None;
    }
    out
}

/// Type text into an element by snapshot id or CSS selector.
pub async fn type_text(target: &str, text: &str, submit: bool) -> Result<String> {
    let js = format!(
        r#"
(() => {{
  const el = {find};
  if (!el) return {{ ok: false, error: 'element not found' }};
  el.scrollIntoView({{ block: 'center' }});
  el.focus();
  if (el.tagName === 'SELECT') {{
    el.value = {text};
    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
    return {{ ok: true }};
  }}
  if (el.isContentEditable) {{
    el.textContent = {text};
    el.dispatchEvent(new InputEvent('input', {{ bubbles: true }}));
    return {{ ok: true }};
  }}
  const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  const setter = Object.getOwnPropertyDescriptor(proto, 'value').set;
  setter.call(el, {text});
  el.dispatchEvent(new Event('input', {{ bubbles: true }}));
  el.dispatchEvent(new Event('change', {{ bubbles: true }}));
  {submit}
  return {{ ok: true, value: el.value }};
}})()
"#,
        find = find_js(target),
        text = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into()),
        submit = if submit {
            "if (el.form) { if (el.form.requestSubmit) el.form.requestSubmit(); else el.form.submit(); }"
        } else {
            ""
        }
    );
    let mut g = session_guard().await?;
    let s = g.as_mut().unwrap();
    let out = async {
        let v = s.eval(&js).await?;
        if v["ok"].as_bool() != Some(true) {
            return Ok(format!(
                "type failed: {}",
                v["error"].as_str().unwrap_or("element not found")
            ));
        }
        if submit {
            tokio::time::sleep(Duration::from_millis(800)).await;
            let _ = wait_ready(s).await;
            return snapshot_of(s).await;
        }
        Ok(format!(
            "typed into {}: {}",
            target,
            v["value"].as_str().unwrap_or(text)
        ))
    }
    .await;
    if out.is_err() {
        *g = None;
    }
    out
}

/// Run JS in the page and return the JSON result. Use this to scrape data.
pub async fn eval(js: &str) -> Result<String> {
    let mut g = session_guard().await?;
    let s = g.as_mut().unwrap();
    let out = async {
        let v = s.eval(js).await?;
        let text = match v {
            Value::String(s) => s,
            other => serde_json::to_string_pretty(&other).unwrap_or_default(),
        };
        Ok(crate::web::truncate(&text, MAX_TEXT * 2))
    }
    .await;
    if out.is_err() {
        *g = None;
    }
    out
}

/// Close the tab the harness uses.
pub async fn close() -> Result<String> {
    let mut guard = session().lock().await;
    *guard = None;
    Ok("browser tab closed".into())
}

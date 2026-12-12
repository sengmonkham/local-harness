use anyhow::{anyhow, Result};

/// Fetch a URL and return readable text (HTML tags stripped).
pub async fn fetch(client: &reqwest::Client, url: &str, max_chars: usize) -> Result<String> {
    let url = normalize_url(url);
    let resp = client
        .get(&url)
        .header(
            "Accept",
            "text/html,application/xhtml+xml,text/plain;q=0.9,*/*;q=0.8",
        )
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| anyhow!("fetch failed: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(anyhow!("HTTP {status} for {url}"));
    }
    let ctype = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let body = resp.text().await?;
    let text = if ctype.contains("html") || body.trim_start().starts_with('<') {
        html_to_text(&body)
    } else {
        body
    };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(format!("(empty page from {url})"));
    }
    Ok(format!("URL: {url}\n\n{}", truncate(trimmed, max_chars)))
}

fn normalize_url(url: &str) -> String {
    let u = url.trim();
    if u.starts_with("http://") || u.starts_with("https://") {
        u.to_string()
    } else {
        format!("https://{u}")
    }
}

/// Search the web with DuckDuckGo Lite and return result titles, links and snippets.
pub async fn search(client: &reqwest::Client, query: &str) -> Result<String> {
    let resp = client
        .post("https://lite.duckduckgo.com/lite/")
        .form(&[("q", query)])
        .header(
            "User-Agent",
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)",
        )
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| anyhow!("search failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(anyhow!("search HTTP {}", resp.status()));
    }
    let html = resp.text().await?;
    let mut results: Vec<String> = Vec::new();

    // Result links look like: <a rel="nofollow" href="URL" class='result-link'>TITLE</a>
    let mut rest = html.as_str();
    while let Some(idx) = rest.find("result-link") {
        rest = &rest[idx..];
        let Some(href_pos) = rest.find("href=\"") else {
            break;
        };
        let after = &rest[href_pos + 6..];
        let Some(end) = after.find('"') else { break };
        let href = decode_entities(&after[..end]);
        let tail = &after[end..];
        let Some(gt) = tail.find('>') else { break };
        let after_gt = &tail[gt + 1..];
        let Some(lt) = after_gt.find("</a>") else {
            break;
        };
        let title = decode_entities(&html_to_text(&after_gt[..lt]));
        rest = &after_gt[lt..];
        if href.starts_with("http") {
            results.push(format!("- {title}\n  {href}"));
        }
        if results.len() >= 8 {
            break;
        }
    }

    if results.is_empty() {
        let text = html_to_text(&html);
        return Ok(format!(
            "No structured results. Page text:\n{}",
            truncate(text.trim(), 2500)
        ));
    }
    Ok(format!(
        "Search results for \"{query}\":\n{}",
        results.join("\n")
    ))
}

pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let mut chars = html.chars().peekable();
    let mut in_tag = false;
    let mut skip_until: Option<&'static str> = None;
    let mut tag = String::new();

    while let Some(c) = chars.next() {
        if let Some(end) = skip_until {
            // inside <script>/<style>: look for the closing tag
            if c == '<' {
                let mut probe = String::from("<");
                for _ in 0..8 {
                    match chars.peek() {
                        Some(&n) => {
                            probe.push(n);
                            chars.next();
                        }
                        None => break,
                    }
                }
                if probe.to_lowercase().starts_with(end) {
                    skip_until = None;
                }
            }
            continue;
        }
        if in_tag {
            if c == '>' {
                in_tag = false;
                let t = tag.to_lowercase();
                let name = t.split_whitespace().next().unwrap_or("");
                let name = name.trim_start_matches('/').trim_end_matches('/');
                match name {
                    "br" | "p" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
                    | "section" | "article" | "pre" | "blockquote" | "table" => out.push('\n'),
                    _ => {}
                }
                if !t.starts_with('/')
                    && (name == "script" || name == "style" || name == "noscript")
                {
                    skip_until = Some(if name == "script" {
                        "</script"
                    } else if name == "style" {
                        "</style"
                    } else {
                        "</noscript"
                    });
                }
                tag.clear();
            } else {
                tag.push(c);
            }
            continue;
        }
        if c == '<' {
            in_tag = true;
            continue;
        }
        out.push(c);
    }

    let decoded = decode_entities(&out);
    // Collapse runs of blank space.
    let mut clean = String::with_capacity(decoded.len());
    let mut blank_run = 0;
    for line in decoded.lines() {
        let l = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if l.is_empty() {
            blank_run += 1;
            if blank_run > 1 {
                continue;
            }
        } else {
            blank_run = 0;
        }
        clean.push_str(&l);
        clean.push('\n');
    }
    clean.trim().to_string()
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i..];
        if let Some(end) = after.find(';').filter(|e| *e <= 10) {
            let ent = &after[1..end];
            let rep = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" | "#39" => Some('\''),
                "nbsp" => Some(' '),
                _ => num_entity(ent),
            };
            if let Some(r) = rep {
                out.push(r);
                rest = &after[end + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &rest[i + 1..];
    }
    out.push_str(rest);
    out
}

fn num_entity(ent: &str) -> Option<char> {
    let n = ent.strip_prefix('#')?;
    let code = if let Some(hex) = n.strip_prefix('x').or_else(|| n.strip_prefix('X')) {
        u32::from_str_radix(hex, 16).ok()?
    } else {
        n.parse::<u32>().ok()?
    };
    char::from_u32(code)
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max).collect();
    format!("{cut}\n...[truncated: {} chars total]", s.chars().count())
}

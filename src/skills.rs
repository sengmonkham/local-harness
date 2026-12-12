use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};

/// A skill is a folder with a SKILL.md file (Claude Code format).
/// The frontmatter has `name` and `description`; the rest of the file is the rules.
#[derive(Clone, Debug)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
}

fn home() -> PathBuf {
    std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

/// Where `lh skills add` puts new skills.
pub fn install_dir() -> PathBuf {
    home().join(".localharness").join("skills")
}

/// Folders that are searched for skills, first match by name wins.
pub fn roots(project: &Path) -> Vec<PathBuf> {
    vec![
        project.join(".lh").join("skills"),
        project.join(".claude").join("skills"),
        install_dir(),
        home().join(".claude").join("skills"),
    ]
}

pub fn discover(project: &Path) -> Vec<Skill> {
    let mut out: Vec<Skill> = Vec::new();
    for root in roots(project) {
        let Ok(rd) = std::fs::read_dir(&root) else {
            continue;
        };
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for dir in entries {
            if !dir.is_dir() {
                continue;
            }
            let md = dir.join("SKILL.md");
            if !md.is_file() {
                continue;
            }
            if let Some(sk) = parse_skill(&md) {
                if !out.iter().any(|s| s.name == sk.name) {
                    out.push(sk);
                }
            }
        }
    }
    out
}

pub fn find(project: &Path, name: &str) -> Option<Skill> {
    let wanted = name.trim().to_lowercase();
    discover(project).into_iter().find(|s| {
        s.name.to_lowercase() == wanted || s.name.to_lowercase().replace(' ', "-") == wanted
    })
}

impl Skill {
    /// The full SKILL.md text, frontmatter removed.
    pub fn body(&self) -> Result<String> {
        let text = std::fs::read_to_string(&self.path)
            .map_err(|e| anyhow!("cannot read {}: {e}", self.path.display()))?;
        Ok(strip_frontmatter(&text))
    }
}

/// Text for the system prompt: name and description of every skill.
pub fn system_section(project: &Path) -> String {
    let skills = discover(project);
    if skills.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "\nSkills are ready-made rule sets. When one fits the request, call use_skill with its name and follow the text it returns for the rest of the session.\n",
    );
    for s in skills {
        let desc: String = s.description.chars().take(220).collect();
        out.push_str(&format!("- {}: {}\n", s.name, desc.trim()));
    }
    out
}

fn parse_skill(md: &Path) -> Option<Skill> {
    let text = std::fs::read_to_string(md).ok()?;
    let (front, _) = split_frontmatter(&text);
    let mut name = String::new();
    let mut description = String::new();
    let mut key: Option<&str> = None;
    let mut collecting = String::new();

    for line in front.lines() {
        let trimmed = line.trim();
        if let Some(k) = key {
            // Multi-line quoted value.
            collecting.push(' ');
            collecting.push_str(trimmed);
            if trimmed.ends_with('\'') || trimmed.ends_with('"') {
                let v = clean_value(&collecting);
                match k {
                    "name" => name = v,
                    "description" => description = v,
                    _ => {}
                }
                key = None;
                collecting.clear();
            }
            continue;
        }
        let Some((k, v)) = trimmed.split_once(':') else {
            continue;
        };
        let k = k.trim();
        let v = v.trim();
        if k != "name" && k != "description" {
            continue;
        }
        let v = clean_value(v);
        if v.is_empty() {
            key = Some(if k == "name" { "name" } else { "description" });
            collecting.clear();
            continue;
        }
        if k == "name" {
            name = v;
        } else {
            description = v;
        }
    }

    if name.is_empty() {
        name = md.parent()?.file_name()?.to_string_lossy().to_string();
    }
    if description.is_empty() {
        // First prose line of the body.
        let (_, body) = split_frontmatter(&text);
        description = body
            .lines()
            .map(|l| l.trim())
            .find(|l| !l.is_empty() && !l.starts_with('#'))
            .unwrap_or("")
            .to_string();
    }
    Some(Skill {
        name,
        description,
        path: md.to_path_buf(),
    })
}

fn clean_value(v: &str) -> String {
    let v = v.trim();
    let v = v
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .unwrap_or(v);
    let v = v
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(v);
    v.trim().to_string()
}

fn split_frontmatter(text: &str) -> (&str, &str) {
    let t = text.strip_prefix('\u{feff}').unwrap_or(text);
    if !t.starts_with("---") {
        return ("", t);
    }
    let rest = &t[3..];
    if let Some(end) = rest.find("\n---") {
        (&rest[..end], &rest[end + 4..])
    } else {
        ("", t)
    }
}

pub fn strip_frontmatter(text: &str) -> String {
    let (front, body) = split_frontmatter(text);
    if front.is_empty() {
        return text.trim().to_string();
    }
    body.trim().to_string()
}

/// Install every SKILL.md found in a git repo or a local folder.
pub fn install(source: &str) -> Result<Vec<String>> {
    let dir = install_dir();
    std::fs::create_dir_all(&dir)?;

    let src = source.trim().trim_end_matches('/');
    if src.is_empty() {
        return Err(anyhow!("give a git URL or a folder path"));
    }
    let remote = src.starts_with("http://")
        || src.starts_with("https://")
        || src.starts_with("git@")
        || src.starts_with("ssh://");

    // Turn "https://github.com/user/repo" into a clone URL that works.
    let clone_url = if src.starts_with("https://github.com/") && !src.ends_with(".git") {
        format!("{src}.git")
    } else {
        src.to_string()
    };

    let tmp = std::env::temp_dir().join(format!(
        "lh-skill-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));

    let result = (|| -> Result<Vec<String>> {
        if remote {
            let status = std::process::Command::new("git")
                .args(["clone", "--depth", "1", "--quiet"])
                .arg(&clone_url)
                .arg(&tmp)
                .status()
                .map_err(|e| anyhow!("cannot run git: {e}"))?;
            if !status.success() {
                return Err(anyhow!("git clone failed for {clone_url}"));
            }
        } else {
            let p = PathBuf::from(&src);
            if !p.exists() {
                return Err(anyhow!("no such file or folder: {src}"));
            }
            copy_dir(&p, &tmp)?;
        }

        // Find every folder that holds a SKILL.md.
        let mut found: Vec<PathBuf> = Vec::new();
        walk(&tmp, 0, &mut found);
        // Prefer normal `skills/<name>` folders over tool-specific mirrors.
        found.sort_by_key(|p| {
            let s = p.to_string_lossy();
            let preferred = if s.contains("/skills/") { 0 } else { 1 };
            (p.components().count(), preferred)
        });

        let mut installed: Vec<String> = Vec::new();
        for f in found {
            let md = f.join("SKILL.md");
            let Some(sk) = parse_skill(&md) else { continue };
            if installed.contains(&sk.name) {
                continue;
            }
            let target = dir.join(&sk.name);
            if target.exists() {
                std::fs::remove_dir_all(&target)?;
            }
            copy_dir(&f, &target)?;
            installed.push(sk.name);
        }
        Ok(installed)
    })();

    let _ = std::fs::remove_dir_all(&tmp);
    let installed = result?;
    if installed.is_empty() {
        return Err(anyhow!("no SKILL.md file found in {source}"));
    }
    Ok(installed)
}

/// Short description for lists.
pub fn short(description: &str) -> String {
    let d = description.trim();
    if d.chars().count() <= 140 {
        d.to_string()
    } else {
        format!("{}…", d.chars().take(140).collect::<String>())
    }
}

pub fn remove(name: &str) -> Result<bool> {
    let target = install_dir().join(name);
    if target.is_dir() {
        std::fs::remove_dir_all(target)?;
        return Ok(true);
    }
    Ok(false)
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 6 {
        return;
    }
    if dir.join("SKILL.md").is_file() {
        out.push(dir.to_path_buf());
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if name == ".git" || name == "node_modules" || name == "target" {
            continue;
        }
        if p.is_dir() {
            walk(&p, depth + 1, out);
        }
    }
}

fn copy_dir(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == ".git" {
            continue;
        }
        let from = entry.path();
        let to = dst.join(&name);
        if entry.file_type()?.is_dir() {
            copy_dir(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

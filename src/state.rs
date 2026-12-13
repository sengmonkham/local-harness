//! Small saved state between runs. Right now: the model the user used last.

use std::path::PathBuf;

fn dir() -> PathBuf {
    match std::env::var("HOME") {
        Ok(h) if !h.trim().is_empty() => PathBuf::from(h).join(".localharness"),
        _ => std::env::temp_dir().join("localharness"),
    }
}

/// The model from the last run, if any.
pub fn last_model() -> Option<String> {
    std::fs::read_to_string(dir().join("model"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Save the model, so the next start picks it again.
pub fn save_model(model: &str) {
    let _ = std::fs::create_dir_all(dir());
    let _ = std::fs::write(dir().join("model"), model.trim());
}

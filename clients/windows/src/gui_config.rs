//! Persisted preferences and recent chat history for the Freefall Windows
//! desktop app (`%USERPROFILE%\.freefall\windows-app.json`).
//! Never stores API keys (those live in `HKCU\Environment`).

use std::path::{Path, PathBuf};

use freefall_client_core::protocol::Mode;
use serde::{Deserialize, Serialize};

use crate::companion::HistoryItem;

pub const CONFIG_FILE: &str = "windows-app.json";
const MAX_HISTORY: usize = 30;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiConfig {
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub drive_consent: bool,
    #[serde(default)]
    pub private_app: Option<String>,
    #[serde(default = "default_overlay")]
    pub show_overlay: bool,
    #[serde(default = "default_provider")]
    pub provider: String,
    #[serde(default)]
    pub recent: Vec<HistoryItem>,
}

fn default_overlay() -> bool {
    true
}

fn default_provider() -> String {
    "openrouter:anthropic/claude-haiku-5.5".into()
}

impl Default for GuiConfig {
    fn default() -> Self {
        Self {
            mode: "dry-run".into(),
            drive_consent: false,
            private_app: None,
            show_overlay: true,
            provider: default_provider(),
            recent: Vec::new(),
        }
    }
}

impl GuiConfig {
    pub fn parsed_mode(&self) -> Mode {
        match self.mode.as_str() {
            "background" => Mode::Background,
            "drive" => Mode::Drive,
            "guide" => Mode::Guide,
            _ => Mode::DryRun,
        }
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = match mode {
            Mode::DryRun => "dry-run",
            Mode::Guide => "guide",
            Mode::Background => "background",
            Mode::Drive => "drive",
        }
        .into();
    }

    pub fn push_history(&mut self, item: HistoryItem) {
        self.recent.insert(0, item);
        self.recent.truncate(MAX_HISTORY);
    }

    pub fn env_key_for_provider(&self) -> Option<&'static str> {
        let lower = self.provider.trim().to_ascii_lowercase();
        if lower.starts_with("openrouter:") {
            Some("OPENROUTER_API_KEY")
        } else if lower.starts_with("openai:") {
            Some("OPENAI_API_KEY")
        } else if lower.starts_with("anthropic:") {
            Some("ANTHROPIC_API_KEY")
        } else if lower.starts_with("gemini:") || lower.starts_with("google:") {
            Some("GEMINI_API_KEY")
        } else {
            None
        }
    }

    pub fn provider_label(&self) -> String {
        let p = self.provider.trim();
        let lower = p.to_ascii_lowercase();
        if lower.starts_with("openrouter:") {
            "OpenRouter".into()
        } else if lower.starts_with("openai:") {
            "OpenAI".into()
        } else if lower.starts_with("anthropic:") {
            "Anthropic".into()
        } else if lower.starts_with("gemini:") || lower.starts_with("google:") {
            "Gemini".into()
        } else if lower.starts_with("ollama:") {
            "Ollama (local)".into()
        } else if lower.starts_with("fake:") {
            "Demo (offline)".into()
        } else if lower.starts_with("chatgpt:") || lower.starts_with("codex:") {
            "ChatGPT plan".into()
        } else if p.is_empty() {
            "Default model".into()
        } else {
            p.split(':').next().unwrap_or(p).to_string()
        }
    }

    pub fn load(path: Option<&Path>) -> Self {
        let Some(p) = path else { return Self::default() };
        let Ok(text) = std::fs::read_to_string(p) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub fn save(&self, path: Option<&Path>) {
        let Some(p) = path else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(p, text);
        }
    }
}

pub fn default_config_path() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(Path::new(&home).join(".freefall").join(CONFIG_FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_mode_and_maps_provider_keys() {
        let mut cfg = GuiConfig::default();
        assert_eq!(cfg.parsed_mode(), Mode::DryRun);
        cfg.set_mode(Mode::Drive);
        assert_eq!(cfg.parsed_mode(), Mode::Drive);
        assert_eq!(cfg.env_key_for_provider(), Some("OPENROUTER_API_KEY"));
        cfg.provider = "anthropic:claude-sonnet-4".into();
        assert_eq!(cfg.env_key_for_provider(), Some("ANTHROPIC_API_KEY"));
        assert_eq!(cfg.provider_label(), "Anthropic");
        cfg.provider = "fake:demo".into();
        assert_eq!(cfg.env_key_for_provider(), None);
        assert_eq!(cfg.provider_label(), "Demo (offline)");
    }
}

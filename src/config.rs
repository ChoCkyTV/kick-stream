//! Configuração portátil: `config.json` ao lado do executável.
use serde_json::{Value, json};
use std::path::PathBuf;

/// Sobra para os que não valem no canal aberto.
const MAX_RECENT: usize = 40;

pub struct Config {
    pub channels: Vec<String>,
    pub volume: f32,
    /// Altura máxima desejada do vídeo; 0 = melhor disponível.
    pub max_height: u32,
    /// Chat ao lado da live.
    pub chat: bool,
    /// Modo teatro: durante a live, a lateral some.
    pub theater: bool,
    /// Tamanho da letra do chat.
    pub chat_size: f32,
    /// Emotes já enviados, do mais novo ao mais antigo (só os números).
    pub recent_emotes: Vec<String>,
    pub maximized: bool,
    /// Tamanho da janela quando não está maximizada.
    pub window: [f32; 2],
}

fn path() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    exe.with_file_name("config.json")
}

impl Config {
    pub fn load() -> Self {
        let v: Value = std::fs::read(path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let channels = v["channels"].as_array().map(|a| {
            a.iter().filter_map(|s| s.as_str()).filter_map(parse_slug).collect()
        });
        let recent = v["recent_emotes"].as_array().into_iter().flatten().filter_map(|s| s.as_str());
        let side = |i: usize, default: f64, min: f64| {
            v["window"][i].as_f64().unwrap_or(default).clamp(min, 10_000.0) as f32
        };
        Self {
            channels: channels.unwrap_or_default(),
            volume: v["volume"].as_f64().unwrap_or(80.0).clamp(0.0, 100.0) as f32,
            max_height: v["max_height"].as_u64().unwrap_or(0) as u32,
            chat: v["chat"].as_bool().unwrap_or(true),
            theater: v["theater"].as_bool().unwrap_or(false),
            chat_size: v["chat_size"].as_f64().unwrap_or(14.0).clamp(10.0, 26.0) as f32,
            recent_emotes: recent.map(str::to_owned).collect(),
            maximized: v["maximized"].as_bool().unwrap_or(true),
            window: [side(0, 1280.0, 560.0), side(1, 720.0, 320.0)],
        }
    }

    /// Põe na frente os emotes de uma mensagem enviada.
    pub fn used_emotes(&mut self, mut ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        ids.append(&mut self.recent_emotes);
        for id in ids {
            if self.recent_emotes.len() < MAX_RECENT && !self.recent_emotes.contains(&id) {
                self.recent_emotes.push(id);
            }
        }
        self.save();
    }

    pub fn save(&self) {
        let v = json!({
            "channels": self.channels,
            "volume": self.volume.round(),
            "max_height": self.max_height,
            "chat": self.chat,
            "theater": self.theater,
            "chat_size": self.chat_size,
            "recent_emotes": self.recent_emotes,
            "maximized": self.maximized,
            "window": self.window.map(f32::round),
        });
        // Grava num temporário e troca, para nunca deixar a lista pela metade.
        let tmp = path().with_extension("json.tmp");
        if std::fs::write(&tmp, format!("{v:#}")).is_ok() {
            let _ = std::fs::rename(&tmp, path());
        }
    }
}

/// Aceita `gaules`, `@gaules` ou `https://kick.com/gaules?x=y`.
pub fn parse_slug(input: &str) -> Option<String> {
    let s = input.trim();
    let s = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).unwrap_or(s);
    let s = s.strip_prefix("www.").unwrap_or(s);
    let s = s.strip_prefix("kick.com/").unwrap_or(s);
    let s = s.split(['/', '?', '#']).next()?.trim_start_matches('@').to_lowercase();
    let ok = !s.is_empty()
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    ok.then_some(s)
}

#[cfg(test)]
mod tests {
    use super::parse_slug;

    #[test]
    fn slugs() {
        for s in ["gaules", " @Gaules ", "https://kick.com/gaules?a=b", "www.kick.com/gaules/videos"] {
            assert_eq!(parse_slug(s).as_deref(), Some("gaules"), "{s}");
        }
        assert_eq!(parse_slug("dois nomes"), None);
        assert_eq!(parse_slug("https://exemplo.com/x"), None);
        assert_eq!(parse_slug(""), None);
    }
}

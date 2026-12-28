//! Configuração portátil: `config.json` ao lado do executável.
use serde_json::{Value, json};
use std::path::PathBuf;

/// Sobra para os que não valem no canal aberto.
const MAX_RECENT: usize = 40;

/// Configurações que só o chat da Twitch tem.
#[derive(Clone, Copy, PartialEq)]
pub struct TwitchChat {
    pub filter: bool,
    /// Discriminação, sexual, assédio e linguagem vulgar.
    pub hide: [bool; 4],
    /// Quando o chat para: 0 só ao rolar, 1 com o mouse, 2 com Alt, 3 com os dois.
    pub pause: u8,
    /// Clarear cores que somem no fundo escuro.
    pub readable: bool,
    pub animate: bool,
    /// Mostrar sempre o que cada resposta responde.
    pub replies: bool,
}

impl TwitchChat {
    /// Os filtros ligados, um bit para cada.
    pub fn mask(&self) -> u8 {
        if !self.filter {
            return 0;
        }
        self.hide.iter().enumerate().map(|(i, on)| u8::from(*on) << i).sum()
    }
}

pub struct Config {
    pub channels: Vec<String>,
    pub volume: f32,
    /// Altura máxima desejada do vídeo; 0 = melhor disponível.
    pub max_height: u32,
    /// Chat ao lado da live.
    pub chat: bool,
    /// Modo teatro: durante a live, a lateral some.
    pub theater: bool,
    /// Recolhidos na lateral: ao vivo na Kick, na Twitch, e os offline.
    pub folded: [bool; 3],
    /// Tamanho da letra do chat.
    pub chat_size: f32,
    pub chat_width: f32,
    /// Espaço em cima e embaixo de cada mensagem.
    pub chat_spacing: f32,
    pub chat_times: bool,
    /// Com o mouse no chat, as mensagens entram mais devagar.
    pub chat_slow: bool,
    pub quick_emotes: bool,
    /// Avisos de inscrições, presentes e hosts em cima do chat.
    pub activity: bool,
    /// Emotes já enviados, do mais novo ao mais antigo (só os números).
    pub recent_emotes: Vec<String>,
    /// Mutados na Twitch, que não tem essa lista: ficam só neste programa.
    pub twitch_muted: Vec<(u64, String)>,
    pub twitch: TwitchChat,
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
        let on = |key: &str, default: bool| v[key].as_bool().unwrap_or(default);
        let number = |key: &str, default: f64, min: f64, max: f64| {
            v[key].as_f64().unwrap_or(default).clamp(min, max) as f32
        };
        Self {
            channels: channels.unwrap_or_default(),
            volume: v["volume"].as_f64().unwrap_or(80.0).clamp(0.0, 100.0) as f32,
            max_height: v["max_height"].as_u64().unwrap_or(0) as u32,
            chat: v["chat"].as_bool().unwrap_or(true),
            theater: v["theater"].as_bool().unwrap_or(false),
            folded: [0, 1, 2].map(|i| v["folded"][i].as_bool().unwrap_or(false)),
            chat_size: number("chat_size", 14.0, 10.0, 26.0),
            chat_width: number("chat_width", 340.0, 280.0, 420.0),
            chat_spacing: number("chat_spacing", 4.0, 4.0, 12.0),
            chat_times: on("chat_times", false),
            chat_slow: on("chat_slow", true),
            quick_emotes: on("quick_emotes", true),
            activity: on("activity", true),
            recent_emotes: recent.map(str::to_owned).collect(),
            twitch: {
                let t = &v["twitch"];
                let on = |key: &str, default: bool| t[key].as_bool().unwrap_or(default);
                let hide = |i: usize| t["hide"][i].as_bool().unwrap_or(i < 3);
                TwitchChat {
                    filter: on("filter", false),
                    hide: [hide(0), hide(1), hide(2), hide(3)],
                    pause: t["pause"].as_u64().unwrap_or(0).min(3) as u8,
                    readable: on("readable", true),
                    animate: on("animate", true),
                    replies: on("replies", true),
                }
            },
            twitch_muted: v["twitch_muted"].as_array().into_iter().flatten()
                .filter_map(|m| Some((m[0].as_u64()?, m[1].as_str()?.to_owned()))).collect(),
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
            "folded": self.folded,
            "chat_size": self.chat_size,
            "chat_width": self.chat_width,
            "chat_spacing": self.chat_spacing,
            "chat_times": self.chat_times,
            "chat_slow": self.chat_slow,
            "quick_emotes": self.quick_emotes,
            "activity": self.activity,
            "recent_emotes": self.recent_emotes,
            "twitch_muted": self.twitch_muted,
            "twitch": {
                "filter": self.twitch.filter, "hide": self.twitch.hide, "pause": self.twitch.pause,
                "readable": self.twitch.readable, "animate": self.twitch.animate, "replies": self.twitch.replies,
            },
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

/// Aceita `gaules`, `@gaules` ou `https://kick.com/gaules?x=y`. Os da Twitch,
/// `twitch:gaules` ou `https://twitch.tv/gaules`, ficam com o `twitch:`.
pub fn parse_slug(input: &str) -> Option<String> {
    let s = input.trim();
    let s = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).unwrap_or(s);
    let s = s.strip_prefix("www.").unwrap_or(s);
    let twitch = [crate::twitch::PREFIX, "twitch.tv/", "m.twitch.tv/"].iter().find_map(|p| s.strip_prefix(p));
    let s = twitch.or_else(|| s.strip_prefix("kick.com/")).unwrap_or(s);
    let s = s.split(['/', '?', '#']).next()?.trim_start_matches('@').to_lowercase();
    let ok = !s.is_empty()
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || (c == '-' && twitch.is_none()));
    ok.then(|| if twitch.is_some() { format!("{}{s}", crate::twitch::PREFIX) } else { s })
}

#[cfg(test)]
mod tests {
    use super::parse_slug;

    #[test]
    fn slugs() {
        for s in ["gaules", " @Gaules ", "https://kick.com/gaules?a=b", "www.kick.com/gaules/videos"] {
            assert_eq!(parse_slug(s).as_deref(), Some("gaules"), "{s}");
        }
        for s in ["twitch:Gaules", "https://www.twitch.tv/gaules?a=b", "m.twitch.tv/gaules"] {
            assert_eq!(parse_slug(s).as_deref(), Some("twitch:gaules"), "{s}");
        }
        assert_eq!(parse_slug("twitch:"), None);
        assert_eq!(parse_slug("dois nomes"), None);
        assert_eq!(parse_slug("https://exemplo.com/x"), None);
        assert_eq!(parse_slug(""), None);
    }
}

//! Identidade no chat (distintivos e cor do nome) e usuários mutados, pelos
//! mesmos endereços que o site da Kick usa.
use crate::chat::{Badge, kick_image};
use crate::net::get_auth;
use serde_json::{Value, json};

/// Cores que a Kick aceita para o nome.
pub const COLORS: [&str; 16] = [
    "#00F1FF", "#4CFF75", "#55FFC7", "#6F87FF", "#AAA9FF", "#BDFF28", "#E26EFF", "#E4D88F",
    "#E5FFAB", "#FEA0CF", "#FF2C56", "#FF4117", "#FF55B3", "#FFA600", "#FFAE76", "#FFFFFF",
];
/// Distintivos à mostra, no máximo, em cada seção.
pub const MAX_BADGES: usize = 4;
/// Estes a Kick sempre mostra.
const LOCKED: [&str; 6] = ["staff", "broadcaster", "moderator", "sidekick", "bot", "verified"];
const OF_CHANNEL: [&str; 7] = ["broadcaster", "moderator", "vip", "og", "subscriber", "founder", "sub_gifter"];

pub struct MyBadge {
    pub badge: Badge,
    /// Como a Kick o chama; os novos e os antigos vão em listas separadas.
    name: String,
    new: bool,
    pub order: u64,
    pub of_channel: bool,
    pub locked: bool,
    pub selected: bool,
}

/// Como a pessoa aparece no chat de um canal.
pub struct Identity {
    pub channel: u64,
    user: u64,
    pub name: String,
    pub badges: Vec<MyBadge>,
    pub color: String,
    pub color_changed: bool,
}

/// O que é enviado para guardar uma identidade.
pub struct Changes {
    pub channel: u64,
    user: u64,
    body: Value,
    color_changed: bool,
}

pub type Muted = Vec<(u64, String)>;

impl Identity {
    /// Liga ou desliga um distintivo; `false` se não pode.
    pub fn toggle(&mut self, i: usize) -> bool {
        if !self.can_toggle(i) {
            return false;
        }
        self.badges[i].selected = !self.badges[i].selected;
        true
    }

    pub fn can_toggle(&self, i: usize) -> bool {
        let b = &self.badges[i];
        let shown = self.badges.iter().filter(|o| o.selected && o.of_channel == b.of_channel).count();
        !b.locked && (b.selected || shown < MAX_BADGES)
    }

    pub fn changes(&self) -> Changes {
        let chosen = |new: bool| self.badges.iter().filter(move |b| b.selected && b.new == new);
        let body = json!({
            "badges": chosen(false).map(|b| &b.name).collect::<Vec<_>>(),
            "badges_v2": chosen(true).map(|b| json!({"name": b.name})).collect::<Vec<_>>(),
            "color": self.color,
        });
        Changes { channel: self.channel, user: self.user, body, color_changed: self.color_changed }
    }
}

fn base() -> String {
    #[cfg(feature = "ui-test")]
    if let Ok(url) = std::env::var("KICK_TEST_API") {
        return url;
    }
    "https://kick.com/api".into()
}

fn identity_url(channel: u64, user: u64) -> String {
    format!("{}/v2/channels/{channel}/users/{user}/identity", base())
}

fn friendly(e: ureq::Error) -> String {
    match e {
        ureq::Error::StatusCode(401) => "A sessão expirou. Saia e entre de novo na conta.".into(),
        ureq::Error::StatusCode(c) => format!("A Kick não aceitou ({c})"),
        _ => "Sem conexão com a Kick".into(),
    }
}

/// Nome e foto da conta conectada.
pub fn me(a: &ureq::Agent, token: &str) -> Option<(String, String)> {
    let v = get_auth(a, &format!("{}/v1/user", base()), token).ok()?;
    let v = if v["username"].is_string() { &v } else { &v["data"] };
    let name = v["username"].as_str()?.to_owned();
    let photo = ["profilepic", "profile_pic", "profile_picture"].iter().find_map(|k| v[*k].as_str());
    let photo = photo.filter(|p| p.starts_with("https://")).map(str::to_owned).or_else(|| {
        // O endereço do canal é o nome em minúsculas, com traço no lugar de `_`.
        let slug = crate::config::parse_slug(&name.replace('_', "-"))?;
        let v = get_auth(a, &format!("{}/v2/channels/{slug}", base()), token).ok()?;
        Some(v["user"]["profile_pic"].as_str()?.to_owned())
    });
    Some((name, photo.unwrap_or_default()))
}

pub fn load(a: &ureq::Agent, token: &str, channel: u64) -> Result<Identity, String> {
    const BAD: &str = "Não consegui carregar a sua identidade";
    let me = get_auth(a, &format!("{}/v1/user", base()), token).map_err(friendly)?;
    let me = if me["id"].is_u64() { &me } else { &me["data"] };
    let user = me["id"].as_u64().ok_or(BAD)?;
    let v = get_auth(a, &identity_url(channel, user), token).map_err(friendly)?;
    let (badges, color) = parse(&v["data"]["identity"]).ok_or(BAD)?;
    let name = me["username"].as_str().unwrap_or("Você").to_owned();
    Ok(Identity { channel, user, name, badges, color, color_changed: false })
}

fn parse(v: &Value) -> Option<(Vec<MyBadge>, String)> {
    let list = |key: &str| v[key].as_array().into_iter().flatten();
    let on = |b: &Value, key: &str| b[key].as_bool().unwrap_or(true);
    let old = list("badges").filter_map(|b| {
        let name = b["type"].as_str()?.to_owned();
        Some(MyBadge {
            order: b["sort_order"].as_u64().unwrap_or(9),
            of_channel: OF_CHANNEL.contains(&name.as_str()),
            locked: LOCKED.contains(&name.as_str()),
            selected: on(b, "active"),
            badge: Badge::parse_old(b)?,
            new: false,
            name,
        })
    });
    let new = list("badges_v2").filter_map(|b| {
        kick_image(&b["image_url"])?;
        Some(MyBadge {
            name: b["name"].as_str()?.to_owned(),
            order: b["sort_order"].as_u64().unwrap_or(4),
            of_channel: b["badge_type"] == "channel",
            locked: false,
            selected: on(b, "selected"),
            badge: Badge::parse_new(b)?,
            new: true,
        })
    });
    let color = v.as_object()?.get("color")?.as_str().unwrap_or("#FFFFFF").to_owned();
    Some((old.chain(new).collect(), color))
}

pub fn save(a: &ureq::Agent, token: &str, mut c: Changes) -> Result<(), String> {
    let url = identity_url(c.channel, c.user);
    if !c.color_changed {
        // A cor vale para todos os canais e pode ter mudado em outro lugar.
        let now = get_auth(a, &url, token).map_err(friendly)?;
        if let Some(color) = now["data"]["identity"]["color"].as_str() {
            c.body["color"] = color.into();
        }
    }
    let request = a.put(&url).header("Accept", "application/json").content_type("application/json");
    request.header("Authorization", format!("Bearer {token}")).send(c.body.to_string()).map_err(friendly)?;
    Ok(())
}

pub fn muted(a: &ureq::Agent, token: &str) -> Result<Muted, String> {
    let v = get_auth(a, &format!("{}/v2/silenced-users", base()), token).map_err(friendly)?;
    let list = v["data"].as_array().ok_or("Não consegui carregar os usuários mutados")?;
    Ok(list.iter().filter_map(|u| Some((u["id"].as_u64()?, u["username"].as_str()?.to_owned()))).collect())
}

pub fn mute(a: &ureq::Agent, token: &str, user: u64, on: bool) -> Result<(), String> {
    let url = format!("{}/v2/silenced-users", base());
    let auth = format!("Bearer {token}");
    let done = if on {
        let request = a.post(&url).header("Accept", "application/json").content_type("application/json");
        request.header("Authorization", auth).send(json!({"user_id": user}).to_string())
    } else {
        a.delete(format!("{url}/{user}")).header("Accept", "application/json").header("Authorization", auth).call()
    };
    done.map(|_| ()).map_err(friendly)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity() {
        let image = "https://files.kick.com/x.webp";
        let mut old: Vec<Value> = ["verified", "vip", "og", "founder", "sub_gifter"]
            .iter().map(|t| json!({"type": t, "active": true})).collect();
        old.push(json!({"type": "subscriber", "count": 3, "active": false}));
        let v = json!({"color": "#FF2C56", "badges": old, "badges_v2": [
            {"name": "level", "image_url": image, "badge_type": "global", "selected": false, "metadata": {"level": 45}},
            {"name": "fora", "image_url": "https://exemplo.com/x.png"},
        ]});
        let (badges, color) = parse(&v).unwrap();
        assert_eq!((badges.len(), color.as_str()), (7, "#FF2C56"));
        let mut me = Identity { channel: 1, user: 2, name: "eu".into(), badges, color, color_changed: false };
        assert!(!me.toggle(0), "o de verificado não sai");
        assert!(!me.toggle(5), "já há quatro do canal");
        assert!(me.toggle(1) && me.toggle(5) && me.toggle(6));
        assert_eq!(me.badges[6].badge.title(), "Nível 45");
        assert_eq!(me.changes().body, json!({
            "badges": ["verified", "og", "founder", "sub_gifter", "subscriber"],
            "badges_v2": [{"name": "level"}], "color": "#FF2C56",
        }));
        assert!(parse(&json!(null)).is_none());
    }
}

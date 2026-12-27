//! Twitch: canais, busca, chat e conta, pela API oficial dela. Os canais dela levam `twitch:` na
//! frente do nome; os da Kick ficam sem nada.
use crate::account;
use crate::chat::{Activity, Badge, EmoteInfo, Event, Fail, Line, Part, Room, connect, push_text, utc_offset};
use crate::net::{FollowError, Followed, Hit, Live, text};
use eframe::egui::Color32;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::Message;

pub const PREFIX: &str = "twitch:";
/// Cadastro deste programa em dev.twitch.tv. É público, não é uma senha.
const CLIENT: &str = "ux7lq40ca4eh7jujyw89hmbsqrix4k";
/// O que o programa pede à conta: nada de senha, e-mail ou pagamento.
const SCOPES: &str = "user:read:follows user:write:chat user:read:emotes user:manage:chat_color";
const FILE: &str = "twitch.bin";
const BAD: &str = "resposta inesperada da Twitch";
const OFFLINE: &str = "sem conexão com a Twitch";

/// Cores de nome abertas a todas as contas: nome na API e valor.
pub const COLORS: [(&str, Color32); 15] = [
    ("red", Color32::from_rgb(255, 0, 0)),
    ("blue", Color32::from_rgb(0, 0, 255)),
    ("green", Color32::from_rgb(0, 128, 0)),
    ("firebrick", Color32::from_rgb(178, 34, 34)),
    ("coral", Color32::from_rgb(255, 127, 80)),
    ("yellow_green", Color32::from_rgb(154, 205, 50)),
    ("orange_red", Color32::from_rgb(255, 69, 0)),
    ("sea_green", Color32::from_rgb(46, 139, 87)),
    ("golden_rod", Color32::from_rgb(218, 165, 32)),
    ("chocolate", Color32::from_rgb(210, 105, 30)),
    ("cadet_blue", Color32::from_rgb(95, 158, 160)),
    ("dodger_blue", Color32::from_rgb(30, 144, 255)),
    ("hot_pink", Color32::from_rgb(255, 105, 180)),
    ("blue_violet", Color32::from_rgb(138, 43, 226)),
    ("spring_green", Color32::from_rgb(0, 255, 127)),
];

/// Como o mesmo nome fica no endereço da Kick.
pub fn on_kick(login: &str) -> String {
    login.replace('_', "-")
}

/// O nome do canal na Twitch; `None` se o canal é da Kick.
pub fn login(slug: &str) -> Option<&str> {
    slug.strip_prefix(PREFIX)
}

fn slug(login: &str) -> Option<String> {
    crate::config::parse_slug(&format!("{PREFIX}{login}"))
}

// ---------- conta ----------

/// Conta conectada. A chave de acesso dura poucas horas e é trocada sozinha.
pub struct Session {
    pub id: String,
    pub name: String,
    pub avatar: String,
    keys: Mutex<Keys>,
    checked: Mutex<Option<Instant>>,
}

struct Keys {
    access: String,
    refresh: String,
    /// Saiu da conta: uma troca atrasada não pode gravar a sessão de volta.
    closed: bool,
}

fn base(part: &str) -> String {
    #[cfg(feature = "ui-test")]
    if let Ok(url) = std::env::var("KICK_TEST_TWITCH") {
        return format!("{url}/{part}");
    }
    match part {
        "helix" => "https://api.twitch.tv/helix".into(),
        _ => format!("https://id.twitch.tv/{part}"),
    }
}

fn client() -> String {
    #[cfg(feature = "ui-test")]
    if std::env::var("KICK_TEST_TWITCH").is_ok() {
        return "teste".into();
    }
    CLIENT.into()
}

/// Pedido ao servidor de contas: código da resposta e o conteúdo.
fn ask(a: &ureq::Agent, path: &str, form: &[(&str, &str)]) -> Result<(u16, Value), String> {
    let mut r = a
        .post(format!("{}/{path}", base("oauth2")))
        .config().http_status_as_error(false).build()
        .send_form(form.iter().copied())
        .map_err(|_| OFFLINE.to_owned())?;
    let body = r.body_mut().read_to_string().unwrap_or_default();
    Ok((r.status().as_u16(), serde_json::from_str(&body).unwrap_or_default()))
}

/// Pede um código, avisa por `show` a página onde ele é autorizado e espera.
/// `Ok(None)` = a pessoa cancelou.
pub fn sign_in(
    a: &ureq::Agent, cancel: &AtomicBool, show: impl FnOnce(String, String),
) -> Result<Option<Session>, String> {
    let client = client();
    if client.is_empty() {
        return Err("O login da Twitch ainda não foi ligado nesta versão".into());
    }
    let (status, v) = ask(a, "device", &[("client_id", &client), ("scopes", SCOPES)])?;
    let (Some(device), Some(url)) = (v["device_code"].as_str(), v["verification_uri"].as_str()) else {
        return Err(format!("A Twitch não abriu o login ({status})"));
    };
    if !url.starts_with("https://www.twitch.tv/") {
        return Err(BAD.into());
    }
    show(url.to_owned(), text(&v["user_code"]));
    let end = Instant::now() + Duration::from_secs(v["expires_in"].as_u64().unwrap_or(1800));
    let mut pause = v["interval"].as_u64().unwrap_or(5).clamp(1, 30);
    let form = [
        ("client_id", client.as_str()), ("scopes", SCOPES), ("device_code", device),
        ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
    ];
    while Instant::now() < end {
        for _ in 0..pause * 4 {
            std::thread::sleep(Duration::from_millis(250));
            if cancel.load(Ordering::Relaxed) {
                return Ok(None);
            }
        }
        // Sem internet por um instante: tenta de novo.
        let Ok((status, v)) = ask(a, "token", &form) else { continue };
        if let (Some(access), Some(refresh)) = (v["access_token"].as_str(), v["refresh_token"].as_str()) {
            let keys = Keys { access: access.into(), refresh: refresh.into(), closed: false };
            let mut me = Session { id: String::new(), name: String::new(), avatar: String::new(), keys: Mutex::new(keys), checked: Default::default() };
            let v = me.call(a, "GET", "/users", None).map_err(FollowError::text)?;
            let u = &v["data"][0];
            me.id = u["id"].as_str().ok_or(BAD)?.to_owned();
            me.name = text(&u["display_name"]);
            me.avatar = text(&u["profile_image_url"]);
            if cancel.load(Ordering::Relaxed) {
                return Ok(None);
            }
            me.store(&me.keys.lock().unwrap());
            return Ok(Some(me));
        }
        match v["message"].as_str().unwrap_or_default() {
            "authorization_pending" => {}
            "slow_down" => pause += 5,
            _ if status >= 500 => {}
            _ => return Err("O login da Twitch não foi concluído".into()),
        }
    }
    Err("O login da Twitch demorou demais. Tente de novo.".into())
}

impl Session {
    pub fn load() -> Option<Self> {
        let v: Value = serde_json::from_str(&account::read(FILE)?).ok()?;
        let get = |key: &str| v[key].as_str().map(str::to_owned);
        let keys = Keys { access: get("access")?, refresh: get("refresh")?, closed: false };
        Some(Self { id: get("id")?, name: get("name")?, avatar: get("avatar")?, keys: Mutex::new(keys), checked: Default::default() })
    }

    fn store(&self, k: &Keys) {
        if !k.closed {
            let v = json!({"id": self.id, "name": self.name, "avatar": self.avatar,
                "access": k.access, "refresh": k.refresh});
            account::write_safe(FILE, &v.to_string());
        }
    }

    /// Sai da conta: apaga a sessão daqui e devolve a chave para ser cancelada.
    pub fn close(&self) -> String {
        let mut k = self.keys.lock().unwrap();
        k.closed = true;
        account::remove(FILE);
        k.access.clone()
    }

    /// Troca a chave vencida; `old` é a que falhou.
    fn renew(&self, a: &ureq::Agent, old: &str) -> Result<(), FollowError> {
        // Cada chave de troca só vale uma vez: um pedido por vez.
        let mut k = self.keys.lock().unwrap();
        if k.access != old {
            return Ok(());
        }
        let form = [("client_id", client()), ("grant_type", "refresh_token".into()), ("refresh_token", k.refresh.clone())];
        let form: Vec<_> = form.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let (status, v) = ask(a, "token", &form).map_err(FollowError::Other)?;
        match (v["access_token"].as_str(), v["refresh_token"].as_str()) {
            (Some(access), Some(refresh)) => {
                (k.access, k.refresh) = (access.into(), refresh.into());
                self.store(&k);
                Ok(())
            }
            _ if status == 400 || status == 401 => {
                // Outra janela do programa pode ter trocado a chave antes.
                std::thread::sleep(Duration::from_millis(500));
                match Self::load().filter(|s| s.id == self.id).map(|s| s.keys.into_inner().unwrap()) {
                    Some(new) if new.refresh != k.refresh => {
                        *k = new;
                        Ok(())
                    }
                    _ => Err(FollowError::Expired),
                }
            }
            _ => Err(FollowError::Other(format!("a Twitch respondeu com erro {status}"))),
        }
    }

    /// A Twitch pede para conferir a sessão ao abrir e a cada hora.
    fn check(&self, a: &ureq::Agent) -> Result<(), FollowError> {
        let mut last = self.checked.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(3600)) {
            return Ok(());
        }
        let key = self.keys.lock().unwrap().access.clone();
        let sent = a.get(format!("{}/validate", base("oauth2"))).config().http_status_as_error(false).build()
            .header("Authorization", format!("OAuth {key}")).call();
        match sent.map(|r| r.status().as_u16()) {
            Ok(200) => {}
            Ok(401) => self.renew(a, &key)?,
            // Fora do ar não quer dizer que a sessão acabou.
            _ => return Ok(()),
        }
        *last = Some(Instant::now());
        Ok(())
    }

    fn call(&self, a: &ureq::Agent, method: &str, path: &str, body: Option<Value>) -> Result<Value, FollowError> {
        let url = format!("{}{path}", base("helix"));
        let mut renewed = false;
        loop {
            let key = self.keys.lock().unwrap().access.clone();
            let auth = format!("Bearer {key}");
            macro_rules! headers {
                ($r:expr) => {
                    $r.config().http_status_as_error(false).build()
                        .header("Client-Id", client()).header("Authorization", &auth)
                };
            }
            let sent = match (method, &body) {
                ("GET", _) => headers!(a.get(&url)).call(),
                ("PUT", _) => headers!(a.put(&url)).send_empty(),
                (_, body) => {
                    let body = body.as_ref().map(Value::to_string).unwrap_or_default();
                    headers!(a.post(&url)).content_type("application/json").send(body)
                }
            };
            let mut r = sent.map_err(|_| FollowError::Other(OFFLINE.into()))?;
            let v: Value = serde_json::from_str(&r.body_mut().read_to_string().unwrap_or_default()).unwrap_or_default();
            match r.status().as_u16() {
                200..=299 => return Ok(v),
                401 if !renewed => {
                    self.renew(a, &key)?;
                    renewed = true;
                }
                401 => return Err(FollowError::Expired),
                429 => return Err(FollowError::Other("muitos pedidos seguidos, espere um pouco".into())),
                c => {
                    let detail: String = v["message"].as_str().unwrap_or_default().chars().take(120).collect();
                    return Err(FollowError::Other(format!("a Twitch não aceitou ({c}) {detail}").trim_end().into()));
                }
            }
        }
    }

    /// Todas as páginas de uma lista.
    fn pages(&self, a: &ureq::Agent, path: &str) -> Result<Vec<Value>, FollowError> {
        const MAX_PAGES: usize = 40;
        let mut out = Vec::new();
        let mut cursor = String::new();
        for _ in 0..MAX_PAGES {
            let mut v = self.call(a, "GET", &format!("{path}{cursor}"), None)?;
            if let Value::Array(list) = v["data"].take() {
                out.extend(list);
            }
            match v["pagination"]["cursor"].as_str() {
                Some(c) if c.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_=".contains(&b)) => {
                    cursor = format!("&after={c}");
                }
                _ => break,
            }
        }
        Ok(out)
    }

    /// Nome e foto de contas, pelo número.
    fn people(&self, a: &ureq::Agent, ids: &[&str]) -> HashMap<String, (String, String)> {
        let mut out = HashMap::new();
        for group in ids.chunks(100) {
            let query: Vec<_> = group.iter().map(|id| format!("id={id}")).collect();
            let Ok(v) = self.call(a, "GET", &format!("/users?{}", query.join("&")), None) else { break };
            for u in v["data"].as_array().into_iter().flatten() {
                out.insert(text(&u["id"]), (text(&u["display_name"]), text(&u["profile_image_url"])));
            }
        }
        out
    }

    /// Canais seguidos; sem `full`, só os que estão ao vivo.
    pub fn followed(&self, a: &ureq::Agent, full: bool) -> Result<Vec<Followed>, FollowError> {
        self.check(a)?;
        let live = self.pages(a, &format!("/streams/followed?user_id={}&first=100", self.id))?;
        let all = if full { self.pages(a, &format!("/channels/followed?user_id={}&first=100", self.id))? } else { Vec::new() };
        let mut list = join_followed(&live, &all);
        let ids: Vec<&str> = live.iter().filter_map(|s| s["user_id"].as_str())
            .chain(all.iter().filter_map(|c| c["broadcaster_id"].as_str())).collect();
        let people = self.people(a, &ids);
        for (f, id) in &mut list {
            if let Some((_, avatar)) = people.get(id) {
                f.avatar = avatar.clone();
            }
        }
        Ok(list.into_iter().map(|(f, _)| f).collect())
    }

    /// Emotes que a conta pode usar, com os do canal na frente e os gerais no fim.
    pub fn emotes(&self, a: &ureq::Agent, login: &str) -> Result<Vec<(String, Vec<EmoteInfo>)>, FollowError> {
        let v = self.call(a, "GET", &format!("/users?login={login}"), None)?;
        let here = text(&v["data"][0]["id"]);
        let list = self.pages(a, &format!("/chat/emotes/user?user_id={}&broadcaster_id={here}", self.id))?;
        let mut sets: Vec<(String, Vec<EmoteInfo>)> = Vec::new();
        for e in &list {
            let (Some(id), Some(name)) = (e["id"].as_str(), e["name"].as_str()) else { continue };
            // Carinhas como `:)` a pessoa escreve direto.
            if !valid_emote(id) || name.contains(':') || name.contains(char::is_whitespace) {
                continue;
            }
            let owner = text(&e["owner_id"]);
            let owner = if owner.bytes().all(|b| b.is_ascii_digit()) && owner != "0" { owner } else { String::new() };
            let emote = EmoteInfo { id: format!("t/{id}"), name: name.to_owned(), subs_only: false };
            match sets.iter_mut().find(|(o, _)| *o == owner) {
                Some((_, set)) => set.push(emote),
                None => sets.push((owner, vec![emote])),
            }
        }
        sets.sort_by_key(|(owner, _)| if *owner == here { 0 } else if owner.is_empty() { 2 } else { 1 });
        let ids: Vec<&str> = sets.iter().map(|(o, _)| o.as_str()).filter(|o| !o.is_empty()).collect();
        let people = self.people(a, &ids);
        for (owner, _) in &mut sets {
            *owner = match people.get(owner) {
                Some((name, _)) => name.clone(),
                None => "Twitch".into(),
            };
        }
        Ok(sets)
    }

    pub fn send(&self, a: &ureq::Agent, room: u64, message: &str, reply: Option<&str>) -> Result<(), String> {
        let mut body = json!({"broadcaster_id": room.to_string(), "sender_id": self.id, "message": plain(message)});
        if let Some(id) = reply {
            body["reply_parent_message_id"] = id.into();
        }
        let v = self.call(a, "POST", "/chat/messages", Some(body)).map_err(|e| {
            let e = e.text();
            if e == OFFLINE { "Sem resposta da Twitch. Veja se a mensagem apareceu antes de repetir.".into() } else { e }
        })?;
        send_result(&v["data"][0])
    }

    /// Nome e foto do canal.
    pub fn profile(&self, a: &ureq::Agent, login: &str) -> Option<(String, String)> {
        let v = self.call(a, "GET", &format!("/users?login={login}"), None).ok()?;
        let u = &v["data"][0];
        Some((u["display_name"].as_str()?.to_owned(), text(&u["profile_image_url"])))
    }

    pub fn live(&self, a: &ureq::Agent, login: &str) -> Result<Option<Live>, String> {
        let v = self.call(a, "GET", &format!("/streams?user_login={login}"), None).map_err(FollowError::text)?;
        Ok(v["data"][0].is_object().then(|| parse_live(&v["data"][0])))
    }

    /// Gravação da live em andamento, se o canal a deixa pública: o número do
    /// vídeo e quantos segundos ele já tem.
    pub fn recording(&self, a: &ureq::Agent, login: &str) -> Option<(String, f64)> {
        let live = self.call(a, "GET", &format!("/streams?user_login={login}"), None).ok()?;
        let live = &live["data"][0];
        let path = format!("/videos?user_id={}&type=archive&first=1", live["user_id"].as_str()?);
        let v = self.call(a, "GET", &path, None).ok()?;
        let v = &v["data"][0];
        // O último vídeo pode ser de outra live.
        (v["stream_id"].as_str()? == live["id"].as_str()?).then_some(())?;
        Some((v["id"].as_str()?.to_owned(), seconds(v["duration"].as_str()?)?))
    }

    pub fn search(&self, a: &ureq::Agent, query: &str) -> Result<Vec<Hit>, String> {
        let query: String = query.bytes().map(|b| match b {
            b if b.is_ascii_alphanumeric() => (b as char).to_string(),
            b => format!("%{b:02X}"),
        }).collect();
        let path = format!("/search/channels?first=12&query={query}");
        let v = self.call(a, "GET", &path, None).map_err(FollowError::text)?;
        let list = v["data"].as_array().ok_or(BAD)?;
        Ok(list.iter().filter_map(|c| Some(Hit {
            slug: slug(c["broadcaster_login"].as_str()?)?,
            name: text(&c["display_name"]),
            live: c["is_live"].as_bool().unwrap_or(false),
        })).collect())
    }

    /// Selos gerais e, por cima deles, os do canal.
    fn badges(&self, a: &ureq::Agent, login: &str) -> Badges {
        let get = |path: &str| self.call(a, "GET", path, None).unwrap_or_default();
        let mut all = badge_list(&get("/chat/badges/global")["data"]);
        if let Some(id) = get(&format!("/users?login={login}"))["data"][0]["id"].as_str() {
            all.extend(badge_list(&get(&format!("/chat/badges?broadcaster_id={id}"))["data"]));
        }
        all
    }

    /// Cor do nome, como `#9146FF`; vazia se a pessoa nunca escolheu.
    pub fn color(&self, a: &ureq::Agent) -> Result<String, String> {
        let v = self.call(a, "GET", &format!("/chat/color?user_id={}", self.id), None).map_err(FollowError::text)?;
        Ok(text(&v["data"][0]["color"]))
    }

    pub fn set_color(&self, a: &ureq::Agent, name: &str) -> Result<(), String> {
        let path = format!("/chat/color?user_id={}&color={name}", self.id);
        self.call(a, "PUT", &path, None).map(|_| ()).map_err(FollowError::text)
    }
}

/// Cancela na Twitch uma chave que não será mais usada.
pub fn revoke(a: &ureq::Agent, access: &str) {
    let _ = ask(a, "revoke", &[("client_id", &client()), ("token", access)]);
}

impl FollowError {
    fn text(self) -> String {
        match self {
            Self::Expired => "A sessão da Twitch expirou. Saia e entre de novo na conta.".into(),
            Self::Other(e) => e,
        }
    }
}

/// `3h8m33s` em segundos.
fn seconds(text: &str) -> Option<f64> {
    let (mut total, mut n) = (0, 0u64);
    for c in text.chars() {
        let unit = match c {
            '0'..='9' => {
                n = n.checked_mul(10)? + u64::from(c as u8 - b'0');
                continue;
            }
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => return None,
        };
        total += std::mem::take(&mut n).checked_mul(unit)?;
    }
    Some(total as f64)
}

fn parse_live(s: &Value) -> Live {
    Live {
        title: text(&s["title"]),
        category: text(&s["game_name"]),
        viewers: s["viewer_count"].as_u64().unwrap_or(0),
        thumbnail: text(&s["thumbnail_url"]).replace("{width}", "640").replace("{height}", "360"),
        playback_url: String::new(),
    }
}

/// Junta os ao vivo com a lista inteira; cada canal vem com o número dele.
fn join_followed(live: &[Value], all: &[Value]) -> Vec<(Followed, String)> {
    let mut out: Vec<(Followed, String)> = Vec::new();
    for s in live {
        let Some(slug) = s["user_login"].as_str().and_then(slug) else { continue };
        let f = Followed { slug, name: text(&s["user_name"]), avatar: String::new(), live: Some(parse_live(s)) };
        out.push((f, text(&s["user_id"])));
    }
    let on: std::collections::HashSet<String> = out.iter().map(|(f, _)| f.slug.clone()).collect();
    for c in all {
        let Some(slug) = c["broadcaster_login"].as_str().and_then(slug).filter(|s| !on.contains(s)) else { continue };
        let f = Followed { slug, name: text(&c["broadcaster_name"]), avatar: String::new(), live: None };
        out.push((f, text(&c["broadcaster_id"])));
    }
    out
}

/// A Twitch responde 200 mesmo quando segura a mensagem.
fn send_result(v: &Value) -> Result<(), String> {
    if v["is_sent"].as_bool() != Some(false) {
        return Ok(());
    }
    let code = v["drop_reason"]["code"].as_str().unwrap_or_default();
    let known = [
        ("duplicate", "Você acabou de mandar essa mesma mensagem"),
        ("slow", "Modo lento: espere um pouco para mandar outra"),
        ("rate", "Muitas mensagens seguidas, espere um pouco"),
        ("follower", "Só quem segue o canal pode falar aqui"),
        ("sub", "Só inscritos podem falar aqui"),
        ("emote", "Este chat só aceita emotes"),
        ("automod", "O canal segurou a mensagem para um moderador ver"),
        ("held", "O canal segurou a mensagem para um moderador ver"),
        ("banned", "Você está banido ou suspenso neste chat"),
        ("timed", "Você está banido ou suspenso neste chat"),
        ("verified", "Este chat pede conta com e-mail ou telefone confirmado"),
    ];
    Err(match known.iter().find(|(k, _)| code.contains(k)) {
        Some((_, message)) => (*message).into(),
        None => {
            let detail: String = v["drop_reason"]["message"].as_str().unwrap_or(code).chars().take(120).collect();
            format!("A Twitch não aceitou a mensagem. {detail}").trim_end().into()
        }
    })
}

// ---------- chat ----------

pub fn valid_emote(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub fn emote_url(id: &str) -> String {
    format!("https://static-cdn.jtvnw.net/emoticons/v2/{id}/default/dark/2.0")
}

/// Na Twitch o emote vai pelo nome: `[emote:t/25:Kappa]` vira `Kappa`.
pub fn plain(content: &str) -> String {
    let mut out = String::new();
    let mut rest = content;
    while let Some(start) = rest.find("[emote:t/") {
        let Some(end) = rest[start..].find(']').map(|e| start + e) else { break };
        let name = rest[start..end].rsplit(':').next().unwrap_or_default();
        out.push_str(&format!("{} {name} ", &rest[..start]));
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Selos por `conjunto/versão`: imagem e nome.
type Badges = HashMap<String, (String, String)>;

fn badge_list(sets: &Value) -> Badges {
    let mut out = Badges::new();
    for set in sets.as_array().into_iter().flatten() {
        for v in set["versions"].as_array().into_iter().flatten() {
            let url = v["image_url_2x"].as_str().filter(|u| u.starts_with("https://static-cdn.jtvnw.net/"));
            if let (Some(set), Some(id), Some(url)) = (set["set_id"].as_str(), v["id"].as_str(), url) {
                out.insert(format!("{set}/{id}"), (url.to_owned(), text(&v["title"])));
            }
        }
    }
    out
}

/// Uma linha do chat: `@marcas :quem COMANDO #canal :texto`.
struct Irc<'a> {
    tags: HashMap<&'a str, &'a str>,
    command: &'a str,
    text: Option<&'a str>,
}

impl<'a> Irc<'a> {
    fn parse(mut s: &'a str) -> Option<Self> {
        let mut tags = HashMap::new();
        if let Some(rest) = s.strip_prefix('@') {
            let (head, rest) = rest.split_once(' ')?;
            tags = head.split(';').filter_map(|t| t.split_once('=')).collect();
            s = rest;
        }
        if s.starts_with(':') {
            s = s.split_once(' ')?.1;
        }
        let (head, text) = match s.split_once(" :") {
            Some((head, text)) => (head, Some(text)),
            None => (s, None),
        };
        Some(Self { tags, command: head.split(' ').next()?, text })
    }

    fn tag(&self, key: &str) -> Option<&'a str> {
        self.tags.get(key).copied().filter(|v| !v.is_empty())
    }

    fn number(&self, key: &str) -> Option<u64> {
        self.tag(key)?.parse().ok()
    }

    /// Texto dentro de uma marca, com os códigos da Twitch desfeitos.
    fn open(&self, key: &str) -> Option<String> {
        let mut out = String::new();
        let mut chars = self.tag(key)?.chars();
        while let Some(c) = chars.next() {
            out.push(match c {
                '\\' => match chars.next() {
                    Some('s' | 'n' | 'r') => ' ',
                    Some(':') => ';',
                    Some(c) => c,
                    None => break,
                },
                c => c,
            });
        }
        Some(out)
    }

    fn line(&self, all: &Badges) -> Option<Line> {
        let raw = self.text?;
        let content = raw.strip_prefix("\u{1}ACTION ").map_or(raw, |t| t.trim_end_matches('\u{1}'));
        let user_id = self.number("user-id")?;
        let reply = self.open("reply-parent-display-name").zip(self.open("reply-parent-msg-body"));
        // O texto de uma resposta começa com `@fulano `, que já está na linha de cima.
        let hidden = match (&reply, content.split_once(' ')) {
            (Some(_), Some((at, _))) if at.starts_with('@') => at.chars().count() + 1,
            _ => 0,
        };
        let content_shown: String = content.chars().skip(hidden).collect();
        let months = self.tag("badge-info").and_then(|b| b.split('/').nth(1)?.parse().ok());
        let badges = self.tag("badges").into_iter().flat_map(|b| b.split(','))
            .map(|key| badge(key, months, all)).collect();
        let time = self.number("tmi-sent-ts").map(|ms| {
            let m = ((ms / 60_000 % 1440) as i32 + utc_offset()).rem_euclid(1440);
            format!("{:02}:{:02}", m / 60, m % 60)
        });
        Some(Line {
            id: self.tag("id")?.to_owned(),
            user: self.open("display-name").or(self.open("login")).unwrap_or_else(|| "?".into()),
            user_id,
            badges,
            time: time.unwrap_or_default(),
            reply,
            color: self.tag("color").and_then(|c| Color32::from_hex(c).ok())
                .unwrap_or(COLORS[(user_id % 15) as usize].1),
            parts: parts(content, self.tag("emotes").unwrap_or_default(), self.tag("flags").unwrap_or_default(), hidden),
            content: content_shown,
            height: None,
        })
    }

    fn activity(&self) -> Option<Activity> {
        let plural = |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let (mut user, mut seconds) = (self.open("display-name").or(self.open("login"))?, 15);
        let text = if self.command == "PRIVMSG" {
            format!("mandou {}!", plural(self.number("bits")?, "bit", "bits"))
        } else {
            match self.tag("msg-id")? {
                "sub" => "se inscreveu no canal!".into(),
                "resub" => {
                    let n = self.number("msg-param-cumulative-months")?;
                    format!("renovou a inscrição: {}!", plural(n, "mês", "meses"))
                }
                "submysterygift" => {
                    let n = self.number("msg-param-mass-gift-count")?;
                    seconds = (15 + n).min(120);
                    format!("presenteou {}!", plural(n, "inscrição", "inscrições"))
                }
                // Os de um presente em grupo já foram contados no aviso acima.
                "subgift" if self.tag("msg-param-community-gift-id").is_none() => {
                    let to = self.open("msg-param-recipient-display-name")?;
                    format!("presenteou uma inscrição para {to}!")
                }
                "raid" => {
                    let n = self.number("msg-param-viewerCount")?;
                    user = self.open("msg-param-displayName").unwrap_or(user);
                    seconds = if n < 100 { 15 } else if n < 500 { 30 } else { 60 };
                    format!("trouxe {}!", plural(n, "espectador", "espectadores"))
                }
                _ => return None,
            }
        };
        Some(Activity { user, text, seconds: seconds as f32 })
    }
}

fn badge(key: &str, months: Option<u64>, all: &Badges) -> Badge {
    let set = key.split('/').next().unwrap_or(key);
    let Some((url, title)) = all.get(key) else {
        return Badge::Kind(set.to_owned());
    };
    let title = match set {
        "subscriber" | "founder" => Badge::Subscriber(months.unwrap_or(1)).title(),
        "moderator" | "vip" | "broadcaster" => Badge::Kind(set.to_owned()).title(),
        _ => title.clone(),
    };
    Badge::Image { url: url.clone(), title }
}

/// Clareia as cores que somem no fundo escuro, como o site faz.
pub fn readable(c: Color32) -> Color32 {
    let light = |c: Color32| 0.299 * f32::from(c.r()) + 0.587 * f32::from(c.g()) + 0.114 * f32::from(c.b());
    let mut out = c;
    for i in 1..=10 {
        if light(out) >= 95.0 {
            break;
        }
        out = c.lerp_to_gamma(Color32::WHITE, i as f32 * 0.08);
    }
    out
}

/// Os tipos de uma marca como `I.5,P.3`, um bit para cada filtro.
fn flag_mask(kinds: &str) -> u8 {
    kinds.split(',').filter_map(|k| "ISAP".find(k.chars().next()?)).fold(0, |m, i| m | 1 << i)
}

/// `emotes` diz onde cada um está, em letras: `25:0-4,12-16/1902:6-10`.
/// `flags`, os trechos ofensivos: `0-4:A.3/8-11:P.5,S.2`.
fn parts(content: &str, emotes: &str, flags: &str, skip: usize) -> Vec<Part> {
    // O emote vem antes: dentro de um trecho marcado, ele continua um emote.
    let mut found: Vec<(usize, usize, Result<&str, u8>)> = Vec::new();
    for (id, places) in emotes.split('/').filter_map(|e| e.split_once(':')) {
        for (a, b) in places.split(',').filter_map(|p| p.split_once('-')) {
            if let (Ok(a), Ok(b), true) = (a.parse(), b.parse(), valid_emote(id)) {
                found.push((a, b, Ok(id)));
            }
        }
    }
    for (place, kinds) in flags.split('/').filter_map(|f| f.split_once(':')) {
        let place = place.split_once('-').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)));
        if let (Some((a, b)), mask @ 1..) = (place, flag_mask(kinds)) {
            found.push((a, b, Err(mask)));
        }
    }
    found.sort_by_key(|(a, _, what)| (*a, what.is_err()));
    let chars: Vec<char> = content.chars().collect();
    let part = |a: usize, b: usize| chars.get(a..b.min(chars.len())).unwrap_or_default().iter().collect::<String>();
    let mut out = Vec::new();
    let mut at = skip;
    for (a, b, what) in found {
        if a < at || b < a || b >= chars.len() {
            continue;
        }
        push_text(&mut out, &part(at, a));
        out.push(match what {
            Ok(id) => Part::Emote { id: format!("t/{id}"), name: part(a, b + 1) },
            Err(mask) => Part::Flagged(mask, part(a, b + 1).trim().to_owned()),
        });
        at = b + 1;
    }
    push_text(&mut out, &part(at, chars.len()));
    out
}

/// Lê o chat como visitante; as mensagens da própria conta também chegam aqui.
/// A conta `me` só serve para as imagens dos selos.
pub fn run(a: &ureq::Agent, me: Option<&Session>, login: &str, stop: &AtomicBool, send: &dyn Fn(Event)) -> Result<(), Fail> {
    let mut ws = connect("wss://irc-ws.chat.twitch.tv:443")?;
    ws.send(Message::text("CAP REQ :twitch.tv/tags twitch.tv/commands"))?;
    ws.send(Message::text(format!("NICK justinfan{}", 10_000 + std::process::id() % 80_000)))?;
    let badges = me.map(|me| me.badges(a, login)).unwrap_or_default();
    ws.send(Message::text(format!("JOIN #{login}")))?;

    let mut room = Room::default();
    let mut last = Instant::now();
    let mut asked = false;
    while !stop.load(Ordering::Relaxed) {
        // Chat parado também é normal: pergunta se o servidor ainda está lá.
        if last.elapsed() > Duration::from_secs(60) && !asked {
            ws.send(Message::text("PING :kick-stream"))?;
            asked = true;
        } else if last.elapsed() > Duration::from_secs(80) {
            return Err("conexão parada".into());
        }
        let text = match ws.read() {
            Ok(Message::Text(t)) => t,
            Ok(Message::Close(_)) => return Err("servidor fechou".into()),
            Ok(_) => continue,
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) =>
            {
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        (last, asked) = (Instant::now(), false);
        for m in text.lines().filter_map(Irc::parse) {
            match m.command {
                "PING" => ws.send(Message::text(format!("PONG :{}", m.text.unwrap_or_default())))?,
                "RECONNECT" => return Err("servidor pediu para reconectar".into()),
                "ROOMSTATE" => {
                    room_state(&mut room, &m);
                    send(Event::Room(room.clone()));
                    send(Event::Connected);
                }
                "PRIVMSG" | "USERNOTICE" => {
                    m.activity().map(Event::Activity).into_iter().for_each(send);
                    m.line(&badges).map(Event::Line).into_iter().for_each(send);
                }
                "CLEARMSG" => {
                    m.tag("target-msg-id").map(|id| Event::Deleted(id.into())).into_iter().for_each(send);
                }
                "CLEARCHAT" => send(match m.number("target-user-id") {
                    Some(id) => Event::BannedId(id),
                    None => Event::Cleared,
                }),
                _ => {}
            }
        }
    }
    let _ = ws.close(None);
    Ok(())
}

/// Ao entrar vêm todas as regras; depois, só a que mudou.
fn room_state(room: &mut Room, m: &Irc) {
    if let Some(id) = m.number("room-id") {
        (room.id, room.channel) = (id, id);
    }
    if let Some(v) = m.tag("followers-only") {
        room.followers = v != "-1";
    }
    if let Some(v) = m.tag("subs-only") {
        room.subscribers = v == "1";
    }
    if let Some(v) = m.tag("emote-only") {
        room.emotes = v == "1";
    }
    if let Some(v) = m.number("slow") {
        room.slow = v;
    }
}

pub type Account = Arc<Session>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_line() {
        let raw = "@badge-info=subscriber/14;badges=subscriber/12,vip/1,novo/1;bits=100;color=#0000FF;display-name=Zé;\
            emotes=25:12-16;flags=7-10:A.3,P.5/12-16:P.1;id=abc;reply-parent-display-name=Ana;reply-parent-msg-body=tudo\\sbem\\:;\
            tmi-sent-ts=1798384980785;user-id=77 :ze!ze@ze.tmi.twitch.tv PRIVMSG #canal :@Ana é isso  Kappa :) https://x.com";
        let raw = raw.replace("isso  Kappa", "isso Kappa");
        let m = Irc::parse(&raw).unwrap();
        let badges = badge_list(&json!([
            {"set_id": "subscriber", "versions": [{"id": "12", "title": "1-Year", "image_url_2x": "https://static-cdn.jtvnw.net/x/2"}]},
            {"set_id": "vip", "versions": [{"id": "1", "image_url_2x": "https://exemplo.com/x"}]}]));
        let line = m.line(&badges).unwrap();
        assert_eq!((line.user.as_str(), line.user_id, line.id.as_str()), ("Zé", 77, "abc"));
        assert_eq!(line.reply, Some(("Ana".into(), "tudo bem;".into())));
        assert_eq!(line.content, "é isso Kappa :) https://x.com");
        let titles: Vec<_> = line.badges.iter().map(Badge::title).collect();
        assert_eq!(titles, ["Inscrito há 14 meses", "VIP", "novo"]);
        let shown: Vec<String> = line.parts.iter().map(|p| match p {
            Part::Text(t) | Part::Link(t) => t.clone(),
            Part::Emote { id, name } => format!("{id}={name}"),
            Part::Flagged(mask, t) => format!("{mask}!{t}"),
        }).collect();
        assert_eq!(shown, ["é", "12!isso", "t/25=Kappa", ":)", "https://x.com"]);
        assert_ne!(readable(line.color), Color32::from_rgb(0, 0, 255), "azul puro não dá para ler");
        assert_eq!(m.activity().unwrap().text, "mandou 100 bits!");
    }

    #[test]
    fn notices() {
        let says = |raw: &str| Irc::parse(raw).unwrap().activity().map(|a| format!("{} {}", a.user, a.text));
        let raid = "@display-name=Ana;msg-id=raid;msg-param-displayName=Ana;msg-param-viewerCount=1 :tmi.twitch.tv USERNOTICE #c";
        assert_eq!(says(raid).unwrap(), "Ana trouxe 1 espectador!");
        let gift = "@display-name=Ana;msg-id=submysterygift;msg-param-mass-gift-count=5 :tmi.twitch.tv USERNOTICE #c";
        assert_eq!(says(gift).unwrap(), "Ana presenteou 5 inscrições!");
        let each = "@display-name=Ana;msg-id=subgift;msg-param-community-gift-id=9;msg-param-recipient-display-name=B :t USERNOTICE #c";
        assert_eq!(says(each), None);
        let mut room = Room::default();
        room_state(&mut room, &Irc::parse("@followers-only=-1;room-id=5;slow=60;subs-only=0;emote-only=0 :t ROOMSTATE #c").unwrap());
        room_state(&mut room, &Irc::parse("@room-id=5;subs-only=1 :t ROOMSTATE #c").unwrap());
        assert_eq!((room.id, room.mode().as_str()), (5, "Apenas inscritos  ·  Modo lento (60 s)"));
        assert_eq!(Irc::parse("PING :tmi.twitch.tv").unwrap().text, Some("tmi.twitch.tv"));
    }

    #[test]
    fn follows_and_messages() {
        assert_eq!((seconds("3h8m33s"), seconds("45s"), seconds("x")), (Some(11313.0), Some(45.0), None));
        let live = [json!({"user_id": "1", "user_login": "ana", "user_name": "Ana", "viewer_count": 9,
            "thumbnail_url": "https://x/{width}x{height}.jpg"})];
        let all = [json!({"broadcaster_id": "1", "broadcaster_login": "ana"}), json!({"broadcaster_id": "2", "broadcaster_login": "bia"})];
        let list = join_followed(&live, &all);
        assert_eq!(list.iter().map(|(f, _)| f.slug.as_str()).collect::<Vec<_>>(), ["twitch:ana", "twitch:bia"]);
        assert_eq!(list[0].0.live.as_ref().unwrap().thumbnail, "https://x/640x360.jpg");
        assert_eq!(plain("oi [emote:t/25:Kappa][emote:t/x_1:LUL] fim"), "oi Kappa LUL fim");
        assert!(send_result(&json!({"is_sent": true})).is_ok());
        let slow = json!({"is_sent": false, "drop_reason": {"code": "slow_mode", "message": "x"}});
        assert!(send_result(&slow).unwrap_err().contains("Modo lento"));
    }
}

//! Chat da live em tempo real (recebimento), numa thread própria.
use crate::net::Msg;
use eframe::egui::{self, Color32};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::hash::{BuildHasher, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};
use tungstenite::{Message, stream::MaybeTlsStream};

const MAX_MESSAGES: usize = 400;

pub enum Part {
    Text(String),
    Link(String),
    Emote { id: String, name: String },
}

pub enum Badge {
    Image { url: String, title: String },
    /// Inscrito há tantos meses; a imagem é a do canal.
    Subscriber(u64),
    Kind(String),
}

impl Badge {
    pub fn title(&self) -> String {
        match self {
            Self::Image { title, .. } => title.clone(),
            Self::Subscriber(1) => "Inscrito há 1 mês".into(),
            Self::Subscriber(n) => format!("Inscrito há {n} meses"),
            Self::Kind(kind) => match kind.as_str() {
                "moderator" => "Moderador",
                "broadcaster" => "Dono do canal",
                "verified" => "Verificado",
                "vip" => "VIP",
                "og" => "OG",
                "founder" => "Fundador",
                "sub_gifter" => "Presenteou inscrições",
                "staff" => "Equipe da Kick",
                other => other,
            }
            .into(),
        }
    }
}

pub struct EmoteInfo {
    pub id: String,
    pub name: String,
    pub subs_only: bool,
}

/// Regras e selos do chat do canal.
#[derive(Default)]
pub struct Room {
    pub id: u64,
    sub_badges: Vec<(u64, String)>,
    followers: bool,
    subscribers: bool,
    emotes: bool,
    /// Segundos entre mensagens; 0 = sem modo lento.
    slow: u64,
}

impl Room {
    fn parse(info: &Value) -> Option<Self> {
        let room = &info["chatroom"];
        let on = |key: &str| room[key].as_bool().unwrap_or(false);
        let mut sub_badges: Vec<(u64, String)> = info["subscriber_badges"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| Some((b["months"].as_u64()?, kick_image(&b["badge_image"]["src"])?)))
            .collect();
        sub_badges.sort();
        Some(Self {
            id: room["id"].as_u64()?,
            sub_badges,
            followers: on("followers_mode"),
            subscribers: on("subscribers_mode"),
            emotes: on("emotes_mode"),
            slow: if on("slow_mode") { room["message_interval"].as_u64().unwrap_or(0) } else { 0 },
        })
    }

    /// O selo do maior tempo de inscrição já alcançado.
    pub fn sub_badge(&self, months: u64) -> Option<&str> {
        self.sub_badges.iter().rev().find(|(m, _)| *m <= months).map(|(_, url)| url.as_str())
    }

    pub fn mode(&self) -> String {
        let mut out = Vec::new();
        if self.followers {
            out.push("Apenas seguidores".to_owned());
        }
        if self.subscribers {
            out.push("Apenas inscritos".into());
        }
        if self.emotes {
            out.push("Apenas emotes".into());
        }
        if self.slow > 0 {
            out.push(format!("Modo lento ({} s)", self.slow));
        }
        out.join("  ·  ")
    }
}

/// Só aceita imagens servidas pela própria Kick.
fn kick_image(v: &Value) -> Option<String> {
    let url = v.as_str()?;
    let host = url.strip_prefix("https://")?.split('/').next()?;
    host.ends_with(".kick.com").then(|| url.to_owned())
}

pub struct Line {
    pub id: String,
    pub user: String,
    pub user_id: u64,
    pub badges: Vec<Badge>,
    /// Texto original, para citar numa resposta.
    pub content: String,
    /// Quem e o que esta mensagem responde.
    pub reply: Option<(String, String)>,
    pub color: Color32,
    pub parts: Vec<Part>,
    /// Altura já medida na tela; evita refazer as linhas fora da vista.
    pub height: Option<f32>,
}

pub enum Event {
    Room(Room),
    /// Conectou: traz as mensagens recentes, da mais antiga à mais nova.
    History(Vec<Line>),
    Line(Line),
    Deleted(String),
    Banned(String),
    Cleared,
    Offline,
}

/// Chat aberto; ao ser descartado, a conexão fecha.
pub struct Chat {
    pub slug: String,
    pub room: Room,
    pub lines: VecDeque<Line>,
    /// Lendo mensagens antigas: as novas esperam, para nada sair do lugar.
    pub paused: bool,
    pub waiting: VecDeque<Line>,
    /// Tamanho de letra com que as alturas foram medidas.
    pub measured: f32,
    pub connected: bool,
    stop: Arc<AtomicBool>,
}

impl Drop for Chat {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Chat {
    pub fn open(slug: &str, agent: ureq::Agent, tx: Sender<Msg>, ctx: egui::Context) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (thread_stop, thread_slug) = (stop.clone(), slug.to_owned());
        std::thread::spawn(move || {
            let send = |event| {
                let _ = tx.send(Msg::Chat { slug: thread_slug.clone(), event });
                ctx.request_repaint();
            };
            let mut wait = 2;
            while !thread_stop.load(Ordering::Relaxed) {
                let started = Instant::now();
                let _ = run(&agent, &thread_slug, &thread_stop, &send);
                if thread_stop.load(Ordering::Relaxed) {
                    return;
                }
                send(Event::Offline);
                // Conexão que durou recomeça logo; falhas seguidas esperam mais.
                wait = if started.elapsed() > Duration::from_secs(60) { 2 } else { (wait * 2).min(60) };
                for _ in 0..wait * 4 {
                    std::thread::sleep(Duration::from_millis(250));
                    if thread_stop.load(Ordering::Relaxed) {
                        return;
                    }
                }
            }
        });
        Self { slug: slug.to_owned(), room: Room::default(), lines: VecDeque::new(), paused: false,
            waiting: VecDeque::new(), measured: 0.0, connected: false, stop }
    }

    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Room(room) => self.room = room,
            Event::History(lines) => {
                self.connected = true;
                if self.paused {
                    lines.into_iter().for_each(|l| self.add(l));
                } else {
                    self.lines = lines.into();
                }
            }
            Event::Line(line) => self.add(line),
            Event::Deleted(id) => self.retain(|l| l.id != id),
            Event::Banned(user) => self.retain(|l| l.user != user),
            Event::Cleared => self.retain(|_| false),
            Event::Offline => self.connected = false,
        }
    }

    fn add(&mut self, line: Line) {
        let recent = self.waiting.iter().rev().chain(self.lines.iter().rev());
        if recent.take(60).any(|l| l.id == line.id) {
            return;
        }
        let list = if self.paused { &mut self.waiting } else { &mut self.lines };
        list.push_back(line);
        while list.len() > MAX_MESSAGES {
            list.pop_front();
        }
    }

    fn retain(&mut self, keep: impl Fn(&Line) -> bool) {
        self.lines.retain(&keep);
        self.waiting.retain(&keep);
    }

    /// Volta a acompanhar, com o que chegou durante a pausa.
    pub fn resume(&mut self) {
        self.paused = false;
        self.lines.append(&mut self.waiting);
        let extra = self.lines.len().saturating_sub(MAX_MESSAGES);
        self.lines.drain(..extra);
    }
}

type Fail = Box<dyn std::error::Error>;

fn run(agent: &ureq::Agent, slug: &str, stop: &AtomicBool, send: &dyn Fn(Event)) -> Result<(), Fail> {
    let get = |url: String| -> Result<Value, Fail> {
        let body = agent.get(url).header("Accept", "application/json").call()?.body_mut().read_to_string()?;
        Ok(serde_json::from_str(&body)?)
    };
    let post = |path: String, body: Value| -> Result<Value, Fail> {
        let body = agent
            .post(format!("https://web.kick.com/api/v1/realtime{path}"))
            .header("Accept", "application/json")
            .content_type("application/json")
            .send(body.to_string())?
            .body_mut()
            .read_to_string()?;
        Ok(serde_json::from_str(&body)?)
    };
    let info = get(format!("https://kick.com/api/v2/channels/{slug}"))?;
    let channel = info["id"].as_u64().ok_or("canal sem id")?;
    let details = Room::parse(&info).ok_or("canal sem chat")?;
    let room = details.id;
    send(Event::Room(details));

    let id = client_id();
    let conn = post(
        format!("/channels/{channel}/chat/connection"),
        json!({"client": {"id": id, "type": "web"},
               "capabilities": {"accepted_providers": [{"provider": "centrifugo"}]}}),
    )?;
    let url = conn["data"]["connections"][0]["credentials"]["url"].as_str().ok_or("sem endereço")?;
    let auth = post("/auth/connection".into(), json!({"client_id": id}))?;
    let token = auth["data"]["token"].as_str().ok_or("sem token")?;

    let (mut ws, _) = tungstenite::connect(url)?;
    let tcp = match ws.get_ref() {
        MaybeTlsStream::NativeTls(s) => s.get_ref(),
        MaybeTlsStream::Plain(s) => s,
        _ => return Err("conexão inesperada".into()),
    };
    // Acorda de tempos em tempos para notar que o chat foi fechado.
    tcp.set_read_timeout(Some(Duration::from_secs(1)))?;
    let connect = json!({"id": 1, "connect": {"token": token, "name": "kick-stream"}});
    let subscribe = json!({"id": 2, "subscribe": {"channel": format!("chatrooms.{room}.v2")}});
    ws.send(Message::text(format!("{connect}\n{subscribe}")))?;

    let recent = get(format!("https://kick.com/api/v2/channels/{channel}/messages"))?;
    let mut lines: Vec<Line> =
        recent["data"]["messages"].as_array().into_iter().flatten().filter_map(parse_line).collect();
    lines.reverse();
    send(Event::History(lines));

    let mut last = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        // O servidor manda um ping a cada 25 s.
        if last.elapsed() > Duration::from_secs(70) {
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
        last = Instant::now();
        for frame in text.lines() {
            let frame: Value = serde_json::from_str(frame)?;
            if frame.as_object().is_some_and(|o| o.is_empty()) {
                ws.send(Message::text("{}"))?;
            } else if frame.get("error").is_some() {
                return Err("chat recusado".into());
            } else if let Some(event) = parse_event(&frame["push"]["pub"]["data"]) {
                send(event);
            }
        }
    }
    let _ = ws.close(None);
    Ok(())
}

fn parse_event(v: &Value) -> Option<Event> {
    let name = v["event"].as_str()?.rsplit('\\').next()?;
    let inner;
    let data = match &v["data"] {
        Value::String(s) => {
            inner = serde_json::from_str::<Value>(s).ok()?;
            &inner
        }
        other => other,
    };
    match name {
        "ChatMessageEvent" => parse_line(data).map(Event::Line),
        "MessageDeletedEvent" => Some(Event::Deleted(data["message"]["id"].as_str()?.into())),
        "UserBannedEvent" => Some(Event::Banned(data["user"]["username"].as_str()?.into())),
        "ChatroomClearEvent" => Some(Event::Cleared),
        _ => None,
    }
}

fn parse_line(v: &Value) -> Option<Line> {
    let sender = &v["sender"];
    Some(Line {
        id: v["id"].as_str()?.to_owned(),
        user: sender["username"].as_str()?.to_owned(),
        color: sender["identity"]["color"]
            .as_str()
            .and_then(|c| Color32::from_hex(c).ok())
            .unwrap_or(Color32::from_gray(190)),
        user_id: sender["id"].as_u64().unwrap_or(0),
        badges: parse_badges(&sender["identity"]),
        reply: parse_reply(&v["metadata"]),
        parts: parse_parts(v["content"].as_str()?),
        content: v["content"].as_str()?.to_owned(),
        height: None,
    })
}

fn parse_badges(identity: &Value) -> Vec<Badge> {
    let list = |key: &str| identity[key].as_array().into_iter().flatten();
    let old = list("badges").filter_map(|b| {
        let badge = match b["type"].as_str()? {
            "subscriber" => Badge::Subscriber(b["count"].as_u64().unwrap_or(1)),
            kind => Badge::Kind(kind.to_owned()),
        };
        Some((b["sort_order"].as_u64().unwrap_or(9), badge))
    });
    let new = list("badges_v2").filter(|b| b["selected"].as_bool() != Some(false)).filter_map(|b| {
        let title = match b["metadata"]["level"].as_u64() {
            Some(level) => format!("Nível {level}"),
            None => b["name"].as_str().unwrap_or_default().to_owned(),
        };
        let badge = Badge::Image { url: kick_image(&b["image_url"])?, title };
        Some((b["sort_order"].as_u64().unwrap_or(4), badge))
    });
    let mut all: Vec<_> = old.chain(new).collect();
    all.sort_by_key(|(order, _)| *order);
    all.into_iter().map(|(_, badge)| badge).collect()
}

/// O histórico traz `metadata` como texto; o tempo real, como objeto.
fn parse_reply(metadata: &Value) -> Option<(String, String)> {
    let inner;
    let m = match metadata {
        Value::String(s) => {
            inner = serde_json::from_str::<Value>(s).ok()?;
            &inner
        }
        other => other,
    };
    let user = m["original_sender"]["username"].as_str()?.to_owned();
    let mut text = String::new();
    for part in parse_parts(m["original_message"]["content"].as_str()?) {
        let (Part::Text(t) | Part::Link(t) | Part::Emote { name: t, .. }) = part;
        text.push_str(&t);
        text.push(' ');
    }
    Some((user, text))
}

/// Texto corrido, com os endereços separados para virarem links.
fn push_text(out: &mut Vec<Part>, text: &str) {
    let mut plain: Vec<&str> = Vec::new();
    for word in text.split_whitespace() {
        if word.starts_with("https://") || word.starts_with("http://") {
            if !plain.is_empty() {
                out.push(Part::Text(std::mem::take(&mut plain).join(" ")));
            }
            out.push(Part::Link(word.to_owned()));
        } else {
            plain.push(word);
        }
    }
    if !plain.is_empty() {
        out.push(Part::Text(plain.join(" ")));
    }
}

/// Os números dos emotes de uma mensagem.
pub fn emote_ids(s: &str) -> Vec<String> {
    let id = |p| if let Part::Emote { id, .. } = p { Some(id) } else { None };
    parse_parts(s).into_iter().filter_map(id).collect()
}

/// Separa `oi [emote:123:nome]` em texto e emotes.
fn parse_parts(mut s: &str) -> Vec<Part> {
    let mut out = Vec::new();
    let mut text = String::new();
    while let Some(start) = s.find("[emote:") {
        let rest = &s[start + 7..];
        let emote = rest.find(']').and_then(|end| {
            let (id, name) = rest[..end].split_once(':').unwrap_or((&rest[..end], ""));
            let ok = !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
            ok.then_some((id, name, end))
        });
        match emote {
            Some((id, name, end)) => {
                text.push_str(&s[..start]);
                push_text(&mut out, &text);
                text.clear();
                out.push(Part::Emote { id: id.to_owned(), name: name.to_owned() });
                s = &rest[end + 1..];
            }
            None => {
                text.push_str(&s[..start + 7]);
                s = rest;
            }
        }
    }
    text.push_str(s);
    push_text(&mut out, &text);
    out
}

/// Identificador aleatório de visitante (UUID v4), novo a cada conexão.
pub fn client_id() -> String {
    let rnd = || std::collections::hash_map::RandomState::new().build_hasher().finish();
    let (a, b) = (rnd(), rnd());
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        a >> 32, (a >> 16) & 0xffff, a & 0xfff, 0x8000 | (b >> 48) & 0x3fff, b & 0xffff_ffff_ffff,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(s: &str) -> Vec<String> {
        parse_parts(s)
            .into_iter()
            .map(|p| match p {
                Part::Text(t) => t,
                Part::Link(l) => format!("<{l}>"),
                Part::Emote { id, name } => format!("#{id}{name}"),
            })
            .collect()
    }

    #[test]
    fn parts() {
        assert_eq!(show("oi [emote:12:KEKW] tudo[emote:3:a]"), ["oi", "#12KEKW", "tudo", "#3a"]);
        assert_eq!(show("[emote:x:y] [emote:"), ["[emote:x:y] [emote:"]);
        assert_eq!(show("veja https://a.b/c agora"), ["veja", "<https://a.b/c>", "agora"]);
        assert!(show(" ").is_empty());
        assert_eq!(emote_ids("oi [emote:12:KEKW] e [emote:3:a]"), ["12", "3"]);
    }

    #[test]
    fn badges_and_replies() {
        let msg = json!({"id": "a", "content": "oi", "sender": {"id": 7, "username": "Z", "identity": {
            "badges": [{"type": "moderator", "sort_order": 12}, {"type": "subscriber", "count": 7, "sort_order": 9}],
            "badges_v2": [
                {"name": "level", "image_url": "https://ext.cdn.kick.com/5.png", "metadata": {"level": 5}, "sort_order": 1},
                {"name": "x", "image_url": "https://outro.site/x.png", "sort_order": 1}]}},
            "metadata": "{\"original_sender\":{\"username\":\"Y\"},\"original_message\":{\"content\":\"e ai [emote:1:LUL]\"}}"});
        let line = parse_line(&msg).unwrap();
        let titles: Vec<_> = line.badges.iter().map(Badge::title).collect();
        assert_eq!(titles, ["Nível 5", "Inscrito há 7 meses", "Moderador"]);
        assert_eq!(line.reply.unwrap(), ("Y".into(), "e ai LUL ".into()));
        let badge = |m, n: &str| json!({"months": m, "badge_image": {"src": format!("https://files.kick.com/{n}")}});
        let info = json!({"chatroom": {"id": 1, "slow_mode": true, "message_interval": 3, "followers_mode": true},
            "subscriber_badges": [badge(6, "b"), badge(1, "a")]});
        let room = Room::parse(&info).unwrap();
        assert_eq!(room.sub_badge(7), Some("https://files.kick.com/b"));
        assert_eq!(room.sub_badge(5), Some("https://files.kick.com/a"));
        assert_eq!(room.mode(), "Apenas seguidores  ·  Modo lento (3 s)");
    }

    #[test]
    fn events() {
        let msg = json!({"event": "App\\Events\\ChatMessageEvent", "data":
            r##"{"id":"a","content":"oi","sender":{"username":"Zé","identity":{"color":"#FF0000"}}}"##});
        let Some(Event::Line(l)) = parse_event(&msg) else { panic!() };
        assert_eq!((l.user.as_str(), l.color), ("Zé", Color32::from_rgb(255, 0, 0)));
        assert!(parse_event(&json!({"event": "App\\Events\\PollUpdateEvent", "data": "{}"})).is_none());
        assert!(parse_event(&Value::Null).is_none());
        assert_eq!(client_id().len(), 36);
    }
}

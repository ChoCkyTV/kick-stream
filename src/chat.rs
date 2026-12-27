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
    /// Trecho que a Twitch marcou; um bit para cada tipo de filtro.
    Flagged(u8, String),
}

pub enum Badge {
    Image { url: String, title: String },
    /// Inscrito há tantos meses; a imagem é a do canal.
    Subscriber(u64),
    Kind(String),
}

impl Badge {
    pub fn parse_old(b: &Value) -> Option<Self> {
        Some(match b["type"].as_str()? {
            "subscriber" => Self::Subscriber(b["count"].as_u64().unwrap_or(1)),
            kind => Self::Kind(kind.to_owned()),
        })
    }

    pub fn parse_new(b: &Value) -> Option<Self> {
        let title = match b["metadata"]["level"].as_u64() {
            Some(level) => format!("Nível {level}"),
            None => b["name"].as_str().unwrap_or_default().to_owned(),
        };
        Some(Self::Image { url: kick_image(&b["image_url"])?, title })
    }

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
#[derive(Default, Clone)]
pub struct Room {
    pub id: u64,
    pub channel: u64,
    sub_badges: Vec<(u64, String)>,
    pub followers: bool,
    pub subscribers: bool,
    pub emotes: bool,
    /// Segundos entre mensagens; 0 = sem modo lento.
    pub slow: u64,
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
            channel: info["id"].as_u64()?,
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
pub fn kick_image(v: &Value) -> Option<String> {
    let url = v.as_str()?;
    let host = url.strip_prefix("https://")?.split('/').next()?;
    host.ends_with(".kick.com").then(|| url.to_owned())
}

pub struct Line {
    pub id: String,
    pub user: String,
    pub user_id: u64,
    pub badges: Vec<Badge>,
    /// Hora local, `13:05`.
    pub time: String,
    /// Texto original, para citar numa resposta.
    pub content: String,
    /// Quem e o que esta mensagem responde.
    pub reply: Option<(String, String)>,
    pub color: Color32,
    pub parts: Vec<Part>,
    /// Altura já medida na tela; evita refazer as linhas fora da vista.
    pub height: Option<f32>,
}

/// Aviso da ilha de atividade: inscrição, presente ou host.
#[derive(Debug, PartialEq)]
pub struct Activity {
    pub user: String,
    pub text: String,
    /// Tempo na tela.
    pub seconds: f32,
}

pub enum Event {
    Room(Room),
    /// Conectou: traz as mensagens recentes, da mais antiga à mais nova.
    History(Vec<Line>),
    Line(Line),
    Activity(Activity),
    Deleted(String),
    Banned(String),
    BannedId(u64),
    /// Conectou, mas sem mensagens antigas para mostrar.
    Connected,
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
    /// Com o mouse no chat, as novas entram aos poucos por aqui.
    slow: VecDeque<Line>,
    reading: bool,
    released: Instant,
    pub activity: VecDeque<Activity>,
    /// Quando o primeiro aviso apareceu.
    pub activity_since: Option<Instant>,
    /// Letra, espaço, hora, largura, filtros e respostas com que as alturas foram medidas.
    pub measured: [f32; 6],
    pub connected: bool,
    stop: Arc<AtomicBool>,
}

impl Drop for Chat {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Chat {
    pub const SLOW_STEP: Duration = Duration::from_millis(250);

    pub fn open(slug: &str, twitch: Option<crate::twitch::Account>, agent: ureq::Agent, tx: Sender<Msg>, ctx: egui::Context) -> Self {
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
                let _ = match crate::twitch::login(&thread_slug) {
                    Some(login) => crate::twitch::run(&agent, twitch.as_deref(), login, &thread_stop, &send),
                    None => run(&agent, &thread_slug, &thread_stop, &send),
                };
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
            waiting: VecDeque::new(), slow: VecDeque::new(), reading: false, released: Instant::now(),
            activity: VecDeque::new(), activity_since: None, measured: [0.0; 6], connected: false, stop }
    }

    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Room(room) => self.room = room,
            Event::History(lines) => {
                self.connected = true;
                if self.paused || self.reading {
                    lines.into_iter().for_each(|l| self.add(l));
                } else {
                    self.lines = lines.into();
                }
            }
            Event::Line(line) => self.add(line),
            Event::Activity(a) => {
                if self.activity.len() < 20 {
                    self.activity.push_back(a);
                }
            }
            Event::Deleted(id) => self.retain(|l| l.id != id),
            Event::Banned(user) => self.retain(|l| l.user != user),
            Event::BannedId(id) => self.retain(|l| l.user_id != id),
            Event::Connected => self.connected = true,
            Event::Cleared => self.retain(|_| false),
            Event::Offline => self.connected = false,
        }
    }

    fn add(&mut self, line: Line) {
        let recent = self.waiting.iter().rev().chain(self.slow.iter().rev()).chain(self.lines.iter().rev());
        if recent.take(60).any(|l| l.id == line.id) {
            return;
        }
        let list = match (self.paused, self.reading) {
            (true, _) => &mut self.waiting,
            (_, true) => &mut self.slow,
            _ => &mut self.lines,
        };
        list.push_back(line);
        while list.len() > MAX_MESSAGES {
            list.pop_front();
        }
    }

    pub fn retain(&mut self, keep: impl Fn(&Line) -> bool) {
        self.lines.retain(&keep);
        self.waiting.retain(&keep);
        self.slow.retain(&keep);
    }

    /// Para de acompanhar: as novas esperam o `resume`.
    pub fn pause(&mut self) {
        self.paused = true;
        self.waiting.append(&mut self.slow);
    }

    /// Como no site: com o mouse em cima, entram no máximo quatro mensagens
    /// por segundo; ao sair, entra o que faltava. Com `hold`, como na Twitch,
    /// não entra nenhuma. Devolve quantas esperam.
    pub fn read_slowly(&mut self, reading: bool, hold: bool) -> usize {
        self.reading = reading;
        if self.paused {
            return 0;
        }
        if !reading {
            self.lines.append(&mut self.slow);
        } else if !hold && self.released.elapsed() >= Self::SLOW_STEP {
            if let Some(line) = self.slow.pop_front() {
                self.lines.push_back(line);
                self.released = Instant::now();
            }
        }
        let extra = self.lines.len().saturating_sub(MAX_MESSAGES);
        self.lines.drain(..extra);
        self.slow.len()
    }

    /// Volta a acompanhar, com o que chegou durante a pausa.
    pub fn resume(&mut self) {
        self.paused = false;
        self.lines.append(&mut self.waiting);
        let extra = self.lines.len().saturating_sub(MAX_MESSAGES);
        self.lines.drain(..extra);
    }
}

pub type Fail = Box<dyn std::error::Error>;

/// Conexão que acorda de tempos em tempos, para notar que o chat foi fechado.
pub fn connect(url: &str) -> Result<tungstenite::WebSocket<MaybeTlsStream<std::net::TcpStream>>, Fail> {
    let (ws, _) = tungstenite::connect(url)?;
    let tcp = match ws.get_ref() {
        MaybeTlsStream::NativeTls(s) => s.get_ref(),
        MaybeTlsStream::Plain(s) => s,
        _ => return Err("conexão inesperada".into()),
    };
    tcp.set_read_timeout(Some(Duration::from_secs(1)))?;
    Ok(ws)
}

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

    let mut ws = connect(url)?;
    let connect = json!({"id": 1, "connect": {"token": token, "name": "kick-stream"}});
    let subscribe = json!({"id": 2, "subscribe": {"channel": format!("chatrooms.{room}.v2")}});
    // Inscrições, presentes e hosts chegam por canais separados.
    let extras = [format!("chatroom_{room}"), format!("chatrooms.{room}"), format!("channel_{channel}")];
    let extras: String = extras.iter().zip(3..)
        .map(|(c, id)| format!("\n{}", json!({"id": id, "subscribe": {"channel": c}}))).collect();
    ws.send(Message::text(format!("{connect}\n{subscribe}{extras}")))?;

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
                // Sem os avisos o chat ainda funciona.
                if frame["id"].as_u64().is_none_or(|id| id <= 2) {
                    return Err("chat recusado".into());
                }
            } else {
                let data = &frame["push"]["pub"]["data"];
                parse_event(data).into_iter().chain(parse_activity(data)).for_each(send);
            }
        }
    }
    let _ = ws.close(None);
    Ok(())
}

/// O nome do evento e os dados, que podem vir como texto.
fn open_event(v: &Value) -> Option<(&str, Value)> {
    Some((v["event"].as_str()?.rsplit('\\').next()?, unpack(&v["data"])?))
}

fn unpack(v: &Value) -> Option<Value> {
    match v {
        Value::String(s) => serde_json::from_str(s).ok(),
        other => Some(other.clone()),
    }
}

/// Os mesmos avisos que o site mostra, com os mesmos tempos.
fn parse_activity(v: &Value) -> Option<Event> {
    let (name, d) = open_event(v)?;
    let (user, text, seconds) = match name {
        "ChatMessageEvent" if d["type"] == "celebration" => {
            let months = unpack(&d["metadata"])?["celebration"]["total_months"].as_u64()?;
            let s = if months == 1 { "mês" } else { "meses" };
            (&d["sender"]["username"], format!("renovou a inscrição: {months} {s}!"), 15)
        }
        "SubscriptionEvent" if d["months"].as_u64().unwrap_or(1) <= 1 => {
            (&d["username"], "se inscreveu no canal!".to_owned(), 15)
        }
        "GiftedSubscriptionsEvent" => {
            // Presentes grandes chegam em pedaços; o primeiro já traz o total.
            if d["chunk_details"]["chunk_index"].as_u64().unwrap_or(0) > 0 {
                return None;
            }
            let names = d["gifted_usernames"].as_array().map_or(0, Vec::len) as u64;
            let n = d["gifted_total"].as_u64().unwrap_or(names);
            let s = if n == 1 { "inscrição" } else { "inscrições" };
            (&d["gifter_username"], format!("presenteou {n} {s}!"), (15 + n).min(120))
        }
        "StreamHostedEvent" => {
            let n = d["message"]["numberOfViewers"].as_u64()?;
            let s = if n == 1 { "espectador" } else { "espectadores" };
            (&d["user"]["username"], format!("trouxe {n} {s}!"), if n < 100 { 15 } else if n < 500 { 30 } else { 60 })
        }
        "KicksGifted" => {
            let gift = &d["gift"];
            let text = match (gift["name"].as_str(), gift["amount"].as_u64()) {
                (Some(name), Some(n)) => format!("mandou {name} ({n} Kicks)!"),
                _ => "mandou Kicks!".to_owned(),
            };
            (&d["sender"]["username"], text, 15)
        }
        _ => return None,
    };
    Some(Event::Activity(Activity { user: user.as_str()?.to_owned(), text, seconds: seconds as f32 }))
}

fn parse_event(v: &Value) -> Option<Event> {
    let (name, data) = &open_event(v)?;
    match *name {
        "ChatMessageEvent" => parse_line(data).map(Event::Line),
        "MessageDeletedEvent" => Some(Event::Deleted(data["message"]["id"].as_str()?.into())),
        "UserBannedEvent" => Some(Event::Banned(data["user"]["username"].as_str()?.into())),
        "ChatroomClearEvent" => Some(Event::Cleared),
        _ => None,
    }
}

/// `13:05` de um horário UTC como `2026-12-27T16:05:00Z`.
fn clock(iso: &str, offset: i32) -> Option<String> {
    let (hour, minute) = iso.split('T').nth(1)?.get(..5)?.split_once(':')?;
    let total = (hour.parse::<i32>().ok()? * 60 + minute.parse::<i32>().ok()? + offset).rem_euclid(1440);
    Some(format!("{:02}:{:02}", total / 60, total % 60))
}

/// Minutos entre a hora do PC e a UTC.
pub fn utc_offset() -> i32 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetTimeZoneInformation(info: *mut i32) -> u32;
    }
    static OFFSET: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    *OFFSET.get_or_init(|| {
        // TIME_ZONE_INFORMATION: 172 bytes, com os ajustes nas posições 0, 21 e 42.
        let mut info = [0i32; 43];
        let summer = unsafe { GetTimeZoneInformation(info.as_mut_ptr()) } == 2;
        -(info[0] + if summer { info[42] } else { info[21] })
    })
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
        time: v["created_at"].as_str().and_then(|t| clock(t, utc_offset())).unwrap_or_default(),
        content: v["content"].as_str()?.to_owned(),
        height: None,
    })
}

fn parse_badges(identity: &Value) -> Vec<Badge> {
    let list = |key: &str| identity[key].as_array().into_iter().flatten();
    let old = list("badges").filter_map(|b| {
        Some((b["sort_order"].as_u64().unwrap_or(9), Badge::parse_old(b)?))
    });
    let new = list("badges_v2").filter(|b| b["selected"].as_bool() != Some(false)).filter_map(|b| {
        Some((b["sort_order"].as_u64().unwrap_or(4), Badge::parse_new(b)?))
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
        let (Part::Text(t) | Part::Link(t) | Part::Flagged(_, t) | Part::Emote { name: t, .. }) = part;
        text.push_str(&t);
        text.push(' ');
    }
    Some((user, text))
}

/// Texto corrido, com os endereços separados para virarem links.
pub fn push_text(out: &mut Vec<Part>, text: &str) {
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

/// Os números dos emotes de uma mensagem; os da Twitch começam com `t/`.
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
            let ok = match id.strip_prefix("t/") {
                Some(id) => crate::twitch::valid_emote(id),
                None => !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()),
            };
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
                Part::Text(t) | Part::Flagged(_, t) => t,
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
    fn activity() {
        let text = |event: &str, data: Value| match parse_activity(&json!({"event": event, "data": data.to_string()})) {
            Some(Event::Activity(a)) => Some((format!("{} {}", a.user, a.text), a.seconds)),
            _ => None,
        };
        let gift = json!({"gifter_username": "Ana", "gifted_usernames": ["a", "b"], "gifted_total": 5});
        assert_eq!(text("GiftedSubscriptionsEvent", gift), Some(("Ana presenteou 5 inscrições!".into(), 20.0)));
        let rest = json!({"gifter_username": "Ana", "gifted_usernames": ["c"], "chunk_details": {"chunk_index": 1}});
        assert_eq!(text("GiftedSubscriptionsEvent", rest), None);
        let host = json!({"user": {"username": "Bia"}, "message": {"numberOfViewers": 700}});
        assert_eq!(text("App\\Events\\StreamHostedEvent", host), Some(("Bia trouxe 700 espectadores!".into(), 60.0)));
        let new = json!({"username": "Caio", "months": 1});
        assert_eq!(text("App\\Events\\SubscriptionEvent", new), Some(("Caio se inscreveu no canal!".into(), 15.0)));
        assert_eq!(text("App\\Events\\SubscriptionEvent", json!({"username": "Caio", "months": 2})), None);
        let again = json!({"type": "celebration", "sender": {"username": "Dé"},
            "metadata": "{\"celebration\":{\"total_months\":7}}"});
        assert_eq!(text("App\\Events\\ChatMessageEvent", again).unwrap().0, "Dé renovou a inscrição: 7 meses!");
        assert_eq!(text("App\\Events\\ChatMessageEvent", json!({"type": "message"})), None);
    }

    #[test]
    fn local_clock() {
        assert_eq!(clock("2026-12-27T01:05:11+00:00", -180).as_deref(), Some("22:05"));
        assert_eq!(clock("2026-12-27T23:50:11Z", 90).as_deref(), Some("01:20"));
        assert_eq!(clock("ontem", 0), None);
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
        let info = json!({"id": 4, "chatroom": {"id": 1, "slow_mode": true, "message_interval": 3, "followers_mode": true},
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

//! Acesso à Kick e à Twitch em threads de fundo; os resultados voltam por canal.
use crate::app::Reply;
use crate::chat::EmoteInfo;
use crate::twitch;
use eframe::egui::{self, ColorImage};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

#[derive(Clone, Default)]
pub struct Live {
    pub title: String,
    pub category: String,
    pub viewers: u64,
    pub thumbnail: String,
    pub playback_url: String,
}

#[derive(Clone)]
pub struct Variant {
    pub name: String,
    pub height: u32,
    pub url: String,
}

/// Gravação da live em andamento, para voltar no tempo.
pub struct Dvr {
    pub variants: Vec<Variant>,
    /// Segundos gravados no instante `at`.
    pub length: f64,
    pub at: std::time::Instant,
}

pub struct Hit {
    pub slug: String,
    pub name: String,
    pub live: bool,
}

/// Canal seguido pela conta.
#[derive(Clone)]
pub struct Followed {
    pub slug: String,
    pub name: String,
    pub avatar: String,
    pub live: Option<Live>,
}

pub enum FollowError {
    /// A sessão não vale mais; é preciso entrar de novo.
    Expired,
    Other(String),
}

pub enum Msg {
    /// Uma página da lista inteira, para mostrar enquanto o resto vem.
    FollowedPage { token: String, list: Vec<Followed> },
    /// `full` = a lista inteira; senão, só até acabarem os ao vivo.
    Followed { token: String, full: bool, list: Result<Vec<Followed>, FollowError> },
    /// Canais seguidos na Twitch pela conta `id`.
    TwitchFollowed { id: String, full: bool, list: Result<Vec<Followed>, FollowError> },
    /// Página e código para autorizar o login da Twitch.
    TwitchCode { url: String, code: String },
    /// `None` = cancelado.
    TwitchLogin(Result<Option<crate::twitch::Account>, String>),
    TwitchColor(Result<String, String>),
    /// Nome e foto da conta da Kick.
    Me { token: String, name: String, avatar: String },
    Profile { slug: String, name: String, avatar: String },
    Live { slug: String, live: Result<Option<Live>, String> },
    /// `None` = canal offline.
    Play { generation: u64, result: Result<Option<(Live, Vec<Variant>)>, String> },
    /// Vídeo da mesma live na Kick; só chega se houver.
    Twin { slug: String, url: String },
    /// Só chega quando a live tem gravação.
    Dvr { generation: u64, dvr: Dvr },
    Search { query: String, twitch: bool, hits: Result<Vec<Hit>, String> },
    Chat { slug: String, event: crate::chat::Event },
    Image { key: String, image: ColorImage },
    /// Emote ou selo: quadros empilhados e quando cada um termina.
    Sticker { key: String, image: ColorImage, ends: Vec<f32> },
    Emotes { slug: String, sets: Vec<(String, Vec<EmoteInfo>)> },
    /// Há versão nova do programa.
    Release(crate::update::Release),
    /// O instalador dela, já baixado e conferido.
    Installer(Result<std::path::PathBuf, String>),
    Identity { channel: u64, result: Result<crate::profile::Identity, String> },
    IdentitySaved { channel: u64, result: Result<(), String> },
    /// Usuários mutados da conta.
    Muted { token: String, result: Result<crate::profile::Muted, String> },
    /// Resposta a um pedido de mutar (`on`) ou desmutar.
    MuteDone { user: u64, name: String, on: bool, result: Result<(), String> },
    /// Texto ditado no microfone.
    Voice { slug: String, result: Result<String, String> },
    /// `quick` = veio de um clique nos emotes recentes, não do campo de texto.
    Sent { slug: String, content: String, quick: bool, result: Result<(), String> },
}

type Job = Box<dyn FnOnce(&ureq::Agent) -> Option<Msg> + Send>;

/// Pedidos à espera; os de segundo plano (fotos) só andam quando não há outro.
#[derive(Default)]
struct Jobs {
    lanes: Mutex<[VecDeque<Job>; 2]>,
    ready: Condvar,
}

impl Jobs {
    fn push(&self, lane: usize, job: Job) {
        self.lanes.lock().unwrap()[lane].push_back(job);
        self.ready.notify_one();
    }

    fn next(&self) -> Job {
        let mut lanes = self.lanes.lock().unwrap();
        loop {
            if let Some(job) = lanes.iter_mut().find_map(VecDeque::pop_front) {
                return job;
            }
            lanes = self.ready.wait(lanes).unwrap();
        }
    }
}

pub struct Net {
    agent: ureq::Agent,
    jobs: Arc<Jobs>,
    tx: Sender<Msg>,
    pub rx: Receiver<Msg>,
    /// Sessão da conta; só é enviada para a API da kick.com.
    pub token: Option<String>,
    pub twitch: Option<crate::twitch::Account>,
    ctx: egui::Context,
}

impl Net {
    pub fn new(ctx: egui::Context) -> Self {
        let agent = crate::account::agent();
        let jobs = Arc::new(Jobs::default());
        let (tx, rx) = channel();
        for _ in 0..8 {
            let (jobs, agent, tx, ctx) = (jobs.clone(), agent.clone(), tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                loop {
                    if let Some(msg) = jobs.next()(&agent) {
                        let _ = tx.send(msg);
                        ctx.request_repaint();
                    }
                }
            });
        }
        Self { agent, jobs, tx, rx, token: None, twitch: None, ctx }
    }

    fn queue(&self, job: impl FnOnce(&ureq::Agent) -> Option<Msg> + Send + 'static) {
        self.jobs.push(0, Box::new(job));
    }

    fn queue_later(&self, job: impl FnOnce(&ureq::Agent) -> Option<Msg> + Send + 'static) {
        self.jobs.push(1, Box::new(job));
    }

    pub fn profile(&self, slug: &str) {
        let (slug, me) = (slug.to_owned(), self.twitch.clone());
        self.queue(move |a| {
            if let Some(login) = twitch::login(&slug) {
                let (name, avatar) = me?.profile(a, login)?;
                return Some(Msg::Profile { slug, name, avatar });
            }
            let v = get_json(a, &format!("https://kick.com/api/v2/channels/{slug}")).ok()?;
            Some(Msg::Profile {
                name: text(&v["user"]["username"]),
                avatar: text(&v["user"]["profile_pic"]),
                slug,
            })
        });
    }

    pub fn live(&self, slug: &str) {
        let (slug, token, me) = (slug.to_owned(), self.token.clone(), self.twitch.clone());
        self.queue(move |a| {
            let live = match twitch::login(&slug) {
                Some(login) => me.ok_or_else(|| NO_TWITCH.to_owned()).and_then(|me| me.live(a, login)),
                None => fetch_live(a, &slug, token.as_deref()),
            };
            Some(Msg::Live { slug, live })
        });
    }

    pub fn followed(&self, full: bool) {
        let Some(token) = self.token.clone() else { return };
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        self.queue(move |a| {
            let list = fetch_followed(a, &token, full, |page| {
                if full {
                    let _ = tx.send(Msg::FollowedPage { token: token.clone(), list: page.to_vec() });
                    ctx.request_repaint();
                }
            });
            Some(Msg::Followed { token, full, list })
        });
    }

    /// Fora da fila: abrir uma live nunca espera por miniaturas.
    pub fn play(&self, slug: &str, generation: u64) {
        let token = self.token.clone();
        let (slug, agent, tx, ctx) =
            (slug.to_owned(), self.agent.clone(), self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let result = fetch_live(&agent, &slug, token.as_deref()).and_then(|live| {
                let Some(live) = live else { return Ok(None) };
                let master = get_text(&agent, &live.playback_url)?;
                let variants = parse_master(&master);
                if variants.is_empty() {
                    return Err("a Kick não devolveu nenhuma qualidade de vídeo".into());
                }
                Ok(Some((live, variants)))
            });
            let live = matches!(result, Ok(Some(_)));
            let _ = tx.send(Msg::Play { generation, result });
            ctx.request_repaint();
            if let Some(dvr) = live.then(|| fetch_dvr(&agent, &slug, token.as_deref())).flatten() {
                let _ = tx.send(Msg::Dvr { generation, dvr });
                ctx.request_repaint();
            }
        });
    }

    /// Procura na Kick a live do mesmo streamer da Twitch.
    pub fn twin(&self, slug: &str, title: &str) {
        let (slug, title) = (slug.to_owned(), title.to_owned());
        self.queue(move |a| {
            let kick = twitch::on_kick(twitch::login(&slug)?);
            let live = fetch_live(a, &kick, None).ok()??;
            // Nome igual pode ser de outra pessoa: vale com o selo de verificado
            // da Kick ou com o mesmo título nos dois sites.
            if !same_title(&title, &live.title) {
                let v = get_json(a, &format!("https://kick.com/api/v2/channels/{kick}")).ok()?;
                verified(&v).then_some(())?;
            }
            let variants = parse_master(&get_text(a, &live.playback_url).ok()?);
            let url = variants[pick(&variants, 480)?].url.clone();
            Some(Msg::Twin { slug, url })
        });
    }

    /// Procura a gravação de uma live da Twitch, para voltar no tempo.
    pub fn twitch_recording(&self, slug: &str, generation: u64) {
        let (Some(me), Some(login)) = (self.twitch.clone(), twitch::login(slug)) else { return };
        let login = login.to_owned();
        self.queue(move |a| {
            let (id, length) = me.recording(a, &login)?;
            let variants = vec![Variant { name: String::new(), url: id, height: 0 }];
            Some(Msg::Dvr { generation, dvr: Dvr { variants, length, at: std::time::Instant::now() } })
        });
    }

    pub fn chat(&self, slug: &str) -> crate::chat::Chat {
        crate::chat::Chat::open(slug, self.twitch.clone(), self.agent.clone(), self.tx.clone(), self.ctx.clone())
    }

    pub fn search(&self, query: &str) {
        let query = query.to_owned();
        let (same, me) = (query.clone(), self.twitch.clone());
        self.queue(move |a| {
            let hits = me.ok_or_else(|| NO_TWITCH.to_owned()).and_then(|me| me.search(a, &same));
            Some(Msg::Search { query: same, twitch: true, hits })
        });
        self.queue(move |a| {
            let hits = a
                .get("https://kick.com/api/search")
                .query("searched_word", &query)
                .call()
                .and_then(|mut r| r.body_mut().read_to_string())
                .map_err(friendly)
                .and_then(|s| serde_json::from_str::<Value>(&s).map_err(|_| BAD.to_owned()))
                .map(|v| {
                    let list = v["channels"].as_array().cloned().unwrap_or_default();
                    list.iter()
                        .map(|c| Hit {
                            slug: text(&c["slug"]),
                            name: text(&c["user"]["username"]),
                            live: c["isLive"].as_bool().unwrap_or(false),
                        })
                        .filter(|h| crate::config::parse_slug(&h.slug).is_some())
                        .take(12)
                        .collect()
                });
            Some(Msg::Search { query, twitch: false, hits })
        });
    }

    /// Foto de canal: pode esperar as lives e as prévias.
    pub fn avatar(&self, key: String, url: String) {
        self.queue_later(move |a| fetch_image(a, key, &url, 72, 72));
    }

    pub fn image(&self, key: String, url: String, width: u32, height: u32) {
        self.queue(move |a| fetch_image(a, key, &url, width, height));
    }
}

fn fetch_image(a: &ureq::Agent, key: String, url: &str, width: u32, height: u32) -> Option<Msg> {
    let bytes = a.get(url).call().ok()?.body_mut().read_to_vec().ok()?;
    let img = image::load_from_memory(&bytes).ok()?;
    let img =
        img.resize_to_fill(width, height, image::imageops::FilterType::Triangle).to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let image = ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    Some(Msg::Image { key, image })
}

impl Net {
    pub fn sticker(&self, key: String, url: String) {
        self.queue(move |a| {
            let bytes = a.get(&url).call().ok()?.body_mut().read_to_vec().ok()?;
            let (image, ends) = decode_sticker(&bytes)?;
            Some(Msg::Sticker { key, image, ends })
        });
    }

    pub fn emotes(&self, slug: &str) {
        let (slug, token) = (slug.to_owned(), self.token.clone());
        if twitch::login(&slug).is_some() {
            // Sem a conta não há campo de mensagem, nem quais emotes mostrar.
            let Some(me) = self.twitch.clone() else { return };
            self.queue(move |a| {
                let sets = me.emotes(a, twitch::login(&slug)?).ok()?;
                Some(Msg::Emotes { slug, sets })
            });
            return;
        }
        self.queue(move |a| {
            let url = format!("https://kick.com/emotes/{slug}");
            // Com a conta vêm também os emotes dos canais em que se é inscrito.
            let v = match token.and_then(|t| get_auth(a, &url, &t).ok()).filter(Value::is_array) {
                Some(v) => v,
                None => get_json(a, &url).ok()?,
            };
            Some(Msg::Emotes { sets: parse_emotes(&v), slug })
        });
    }

    pub fn listen(&self, slug: &str) -> crate::voice::Voice {
        let (tx, to) = (self.tx.clone(), slug.to_owned());
        crate::voice::Voice::start(slug, self.ctx.clone(), move |result| {
            let _ = tx.send(Msg::Voice { slug: to, result });
        })
    }

    /// A conta do site desse canal está conectada?
    pub fn logged(&self, slug: &str) -> bool {
        if twitch::login(slug).is_some() { self.twitch.is_some() } else { self.token.is_some() }
    }

    /// Nome e foto da conta da Kick.
    pub fn me(&self) {
        let Some(token) = self.token.clone() else { return };
        self.queue(move |a| {
            let (name, avatar) = crate::profile::me(a, &token)?;
            Some(Msg::Me { token, name, avatar })
        });
    }

    pub fn twitch_followed(&self, full: bool) {
        let Some(me) = self.twitch.clone() else { return };
        self.queue(move |a| Some(Msg::TwitchFollowed { full, list: me.followed(a, full), id: me.id.clone() }));
    }

    /// Fora da fila, porque espera a pessoa. O sinal devolvido cancela.
    pub fn twitch_login(&self) -> Arc<AtomicBool> {
        let cancel = Arc::new(AtomicBool::new(false));
        let (stop, agent, tx, ctx) = (cancel.clone(), self.agent.clone(), self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let result = twitch::sign_in(&agent, &stop, |url, code| {
                let _ = tx.send(Msg::TwitchCode { url, code });
                ctx.request_repaint();
            });
            let _ = tx.send(Msg::TwitchLogin(result.map(|s| s.map(Arc::new))));
            ctx.request_repaint();
        });
        cancel
    }

    pub fn twitch_logout(&mut self) {
        let Some(me) = self.twitch.take() else { return };
        let key = me.close();
        self.queue(move |a| {
            twitch::revoke(a, &key);
            None
        });
    }

    /// Lê a cor do nome na Twitch, ou troca para `new`.
    pub fn twitch_color(&self, new: Option<&'static str>) {
        let Some(me) = self.twitch.clone() else { return };
        self.queue(move |a| {
            let saved = new.map_or(Ok(()), |c| me.set_color(a, c));
            Some(Msg::TwitchColor(saved.and_then(|()| me.color(a))))
        });
    }

    pub fn identity(&self, channel: u64) {
        let Some(token) = self.token.clone() else { return };
        self.queue(move |a| Some(Msg::Identity { channel, result: crate::profile::load(a, &token, channel) }));
    }

    pub fn save_identity(&self, changes: crate::profile::Changes) {
        let Some(token) = self.token.clone() else { return };
        let channel = changes.channel;
        self.queue(move |a| Some(Msg::IdentitySaved { channel, result: crate::profile::save(a, &token, changes) }));
    }

    pub fn muted(&self) {
        let Some(token) = self.token.clone() else { return };
        self.queue(move |a| Some(Msg::Muted { result: crate::profile::muted(a, &token), token }));
    }

    pub fn mute(&self, user: u64, name: String, on: bool) {
        let Some(token) = self.token.clone() else { return };
        self.queue(move |a| {
            let result = crate::profile::mute(a, &token, user, on);
            Some(Msg::MuteDone { user, name, on, result })
        });
    }

    pub fn check_update(&self, starting: bool) {
        if starting {
            std::thread::spawn(crate::update::clean);
        }
        self.queue_later(|a| crate::update::check(a).map(Msg::Release));
    }

    /// Fora da fila, porque demora.
    pub fn download_update(&self, release: crate::update::Release, progress: Arc<AtomicU32>) {
        let (agent, tx, ctx) = (self.agent.clone(), self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let result = crate::update::download(&agent, &release, |p| {
                progress.store(p, Ordering::Relaxed);
                ctx.request_repaint();
            });
            let _ = tx.send(Msg::Installer(result));
            ctx.request_repaint();
        });
    }

    /// Envia uma única vez: numa falha quem decide repetir é a pessoa.
    pub fn send_chat(&self, slug: &str, room: u64, content: String, reply: Option<Reply>, quick: bool) {
        if !self.logged(slug) {
            return;
        }
        let (token, me) = (self.token.clone().unwrap_or_default(), self.twitch.clone());
        let (slug, agent, tx, ctx) =
            (slug.to_owned(), self.agent.clone(), self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let result = match me.filter(|_| twitch::login(&slug).is_some()) {
                Some(me) => me.send(&agent, room, &content, reply.as_ref().map(|r| r.id.as_str())),
                None => post_chat(&agent, room, &token, &chat_body(content.clone(), reply)),
            };
            let _ = tx.send(Msg::Sent { slug, content, quick, result });
            ctx.request_repaint();
        });
    }
}

fn chat_body(content: String, reply: Option<Reply>) -> Value {
    let mut body = json!({
        "content": content, "type": "message", "message_ref": crate::chat::client_id(),
    });
    if let Some(r) = reply {
        body["type"] = "reply".into();
        body["metadata"] = json!({
            "original_message": {"id": r.id, "content": r.content},
            "original_sender": {"id": r.user_id, "username": r.user},
        });
    }
    body
}

fn post_chat(a: &ureq::Agent, room: u64, token: &str, body: &Value) -> Result<(), String> {
    #[allow(unused_mut)]
    let mut base = "https://kick.com/api/v2/messages/send".to_owned();
    #[cfg(feature = "ui-test")]
    if let Ok(test) = std::env::var("KICK_TEST_SEND") {
        base = test;
    }
    let mut response = a
        .post(format!("{base}/{room}"))
        .config()
        .http_status_as_error(false)
        .build()
        .header("Accept", "application/json")
        .header("Authorization", format!("Bearer {token}"))
        .content_type("application/json")
        .send(body.to_string())
        .map_err(|_| "Sem resposta da Kick. Veja se a mensagem apareceu antes de repetir.".to_owned())?;
    let status = response.status().as_u16();
    let text = response.body_mut().read_to_string().unwrap_or_default();
    send_result(status, &text)
}

/// A Kick às vezes recusa com status 200 e o erro dentro da resposta.
fn send_result(status: u16, text: &str) -> Result<(), String> {
    let v: Value = serde_json::from_str(text).unwrap_or_default();
    let refused = v["status"]["error"].as_bool().unwrap_or(false);
    if (200..300).contains(&status) && !refused {
        return Ok(());
    }
    let known = [
        ("SLOW_MODE", "Modo lento: espere um pouco para mandar outra"),
        ("RATE_LIMIT", "Muitas mensagens seguidas, espere um pouco"),
        ("FOLLOWERS_ONLY", "Só quem segue o canal pode falar aqui"),
        ("SUBSCRIBERS_ONLY_EMOTE", "Esse emote é só para inscritos"),
        ("SUBSCRIBERS_ONLY", "Só inscritos podem falar aqui"),
        ("EMOTES_ONLY", "Este chat só aceita emotes"),
        ("NO_LINKS", "Este chat não aceita links"),
        ("LENGTH", "Mensagem longa demais"),
        ("ORIGINAL_MESSAGE_NOT_FOUND", "A mensagem respondida foi apagada"),
        ("BANNED", "Você está banido ou silenciado neste chat"),
    ];
    let upper = text.to_uppercase();
    Err(match known.iter().find(|(code, _)| upper.contains(code)) {
        Some((_, message)) => (*message).into(),
        None if status == 401 => "A sessão expirou. Saia e entre de novo na conta.".into(),
        None if status == 429 => "Muitas mensagens seguidas, espere um pouco".into(),
        None => {
            let detail = v["status"]["message"].as_str().or(v["message"].as_str()).unwrap_or("");
            let detail: String = detail.chars().take(120).collect();
            format!("A Kick não aceitou a mensagem ({status}) {detail}").trim_end().into()
        }
    })
}

fn parse_emotes(v: &Value) -> Vec<(String, Vec<EmoteInfo>)> {
    let sets = v.as_array().into_iter().flatten().map(|set| {
        let title = set["slug"].as_str().or(set["name"].as_str()).unwrap_or_default().to_owned();
        let emotes = set["emotes"].as_array().into_iter().flatten().filter_map(|e| {
            Some(EmoteInfo {
                id: e["id"].as_u64()?.to_string(),
                name: e["name"].as_str()?.to_owned(),
                subs_only: e["subscribers_only"].as_bool().unwrap_or(false),
            })
        });
        (title, emotes.collect::<Vec<_>>())
    });
    sets.filter(|(_, emotes)| !emotes.is_empty()).collect()
}

/// Reduz a 60 px de altura e empilha os quadros numa imagem só.
fn decode_sticker(bytes: &[u8]) -> Option<(ColorImage, Vec<f32>)> {
    use image::{AnimationDecoder, Frame, ImageFormat, codecs};
    const HEIGHT: u32 = 60;
    const MAX_FRAMES: usize = 60;
    let still = || Some(vec![Frame::new(image::load_from_memory(bytes).ok()?.to_rgba8())]);
    let reader = std::io::Cursor::new(bytes);
    let frames = match image::guess_format(bytes).ok()? {
        ImageFormat::Gif => {
            codecs::gif::GifDecoder::new(reader).ok()?.into_frames().map_while(Result::ok).take(400).collect()
        }
        ImageFormat::WebP => {
            let webp = codecs::webp::WebPDecoder::new(reader).ok()?;
            if webp.has_animation() {
                webp.into_frames().map_while(Result::ok).take(400).collect()
            } else {
                still()?
            }
        }
        _ => still()?,
    };
    let (w, h) = frames.first()?.buffer().dimensions();
    let width = (w * HEIGHT).checked_div(h)?.clamp(8, HEIGHT * 4);
    // Animações longas perdem quadros, mas mantêm a duração.
    let step = frames.len().div_ceil(MAX_FRAMES);
    let (mut pixels, mut ends, mut time) = (Vec::new(), Vec::new(), 0.0);
    for group in frames.chunks(step) {
        for f in group {
            let (n, d) = f.delay().numer_denom_ms();
            let s = n as f32 / d.max(1) as f32 / 1000.0;
            time += if s < 0.02 { 0.1 } else { s };
        }
        let small = image::imageops::resize(
            group[0].buffer(), width, HEIGHT, image::imageops::FilterType::Triangle,
        );
        pixels.extend_from_slice(small.as_raw());
        ends.push(time);
    }
    let size = [width as usize, HEIGHT as usize * ends.len()];
    Some((ColorImage::from_rgba_unmultiplied(size, &pixels), ends))
}

/// A Twitch só responde a programas com uma conta conectada.
const NO_TWITCH: &str = "Entre na Twitch para ver os canais dela";
const BAD: &str = "resposta inesperada da Kick";

pub fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}

fn friendly(e: ureq::Error) -> String {
    match e {
        ureq::Error::StatusCode(404) => "canal não encontrado".into(),
        ureq::Error::StatusCode(c @ (403 | 429)) => format!("a Kick recusou o pedido ({c})"),
        ureq::Error::StatusCode(c) => format!("a Kick respondeu com erro {c}"),
        _ => "sem conexão com a Kick".into(),
    }
}

fn get_text(a: &ureq::Agent, url: &str) -> Result<String, String> {
    a.get(url).call().and_then(|mut r| r.body_mut().read_to_string()).map_err(friendly)
}

fn get_json(a: &ureq::Agent, url: &str) -> Result<Value, String> {
    serde_json::from_str(&get_text(a, url)?).map_err(|_| BAD.to_owned())
}

fn same_title(a: &str, b: &str) -> bool {
    let clean = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    !clean(a).is_empty() && clean(a) == clean(b)
}

fn verified(v: &Value) -> bool {
    !matches!(v["verified"], Value::Null | Value::Bool(false))
}

fn fetch_live(a: &ureq::Agent, slug: &str, token: Option<&str>) -> Result<Option<Live>, String> {
    let url = format!("https://kick.com/api/v2/channels/{slug}/livestream");
    // Com a conta, lives só para inscritos também abrem; se a sessão falhar,
    // segue como visitante.
    let logged = token.and_then(|t| get_auth(a, &url, t).ok());
    let v = match logged {
        Some(v) => v,
        None => get_json(a, &url)?,
    };
    let d = &v["data"];
    let playback_url = text(&d["playback_url"]);
    if playback_url.is_empty() {
        return Ok(None);
    }
    Ok(Some(Live {
        title: text(&d["session_title"]),
        category: text(&d["category"]["name"]),
        viewers: d["viewers"].as_u64().unwrap_or(0),
        thumbnail: text(&d["thumbnail"]["src"]).replace("height=720", "height=360"),
        playback_url,
    }))
}

/// A gravação que o site usa na barra de tempo; `None` se o canal não grava.
fn fetch_dvr(a: &ureq::Agent, slug: &str, token: Option<&str>) -> Option<Dvr> {
    let info = get_json(a, &format!("https://web.kick.com/api/v1/channels/{slug}/livestream")).ok()?;
    let id = info["data"]["livestream"]["id"].as_str()?;
    let ask = |token: Option<&str>| -> Option<String> {
        let mut r = a
            .post(format!("https://web.kick.com/api/v1/stream/{id}/playback"))
            .header("Accept", "application/json")
            .content_type("application/json");
        if let Some(t) = token {
            r = r.header("Authorization", format!("Bearer {t}"));
        }
        let body = json!({"video_player": {"player": {}}, "video_session": {}, "user_session": {}});
        let text = r.send(body.to_string()).ok()?.body_mut().read_to_string().ok()?;
        let v: Value = serde_json::from_str(&text).ok()?;
        v["playback_url"]["vod"].as_str().filter(|u| !u.is_empty()).map(str::to_owned)
    };
    let url = token.and_then(|t| ask(Some(t))).or_else(|| ask(None))?;
    let variants = parse_master(&get_text(a, &url).ok()?);
    let length = recorded(a, &variants.first()?.url)?;
    Some(Dvr { variants, length, at: std::time::Instant::now() })
}

/// Segundos já gravados, segundo o cabeçalho da lista de uma qualidade.
fn recorded(a: &ureq::Agent, url: &str) -> Option<f64> {
    use std::io::Read as _;
    // A lista de uma live longa é grande, e a duração vem logo no começo.
    let mut head = Vec::new();
    let list = a.get(url).call().ok()?;
    list.into_body().into_reader().take(1024).read_to_end(&mut head).ok()?;
    total_seconds(&String::from_utf8_lossy(&head))
}

fn total_seconds(m3u8: &str) -> Option<f64> {
    m3u8.lines().find_map(|l| l.strip_prefix("#EXT-X-TWITCH-TOTAL-SECS:"))?.trim().parse().ok()
}

pub fn get_auth(a: &ureq::Agent, url: &str, token: &str) -> Result<Value, ureq::Error> {
    let body = a
        .get(url)
        .header("Accept", "application/json")
        .header("Authorization", format!("Bearer {token}"))
        .call()?
        .body_mut()
        .read_to_string()?;
    Ok(serde_json::from_str(&body).unwrap_or_default())
}

fn fetch_followed(
    a: &ureq::Agent,
    token: &str,
    full: bool,
    on_page: impl Fn(&[Followed]),
) -> Result<Vec<Followed>, FollowError> {
    const MAX_PAGES: usize = 60;
    let base = crate::account::followed_url();
    let mut out = Vec::new();
    let mut url = base.clone();
    for _ in 0..MAX_PAGES {
        let page = get_auth(a, &url, token).map_err(|e| match e {
            ureq::Error::StatusCode(401) => FollowError::Expired,
            e => FollowError::Other(friendly(e)),
        })?;
        let Some((channels, next)) = parse_followed(&page) else {
            return Err(FollowError::Other(BAD.into()));
        };
        let any_live = channels.iter().any(|c| c.live.is_some());
        on_page(&channels);
        out.extend(channels);
        match next {
            Some(cursor) if full || any_live => url = format!("{base}?cursor={cursor}"),
            _ => break,
        }
    }
    Ok(out)
}

fn parse_followed(page: &Value) -> Option<(Vec<Followed>, Option<String>)> {
    let channels = page["channels"].as_array()?.iter().filter_map(|c| {
        Some(Followed {
            slug: crate::config::parse_slug(c["channel_slug"].as_str()?)?,
            name: text(&c["user_username"]),
            avatar: text(&c["profile_picture"]),
            live: c["is_live"].as_bool().unwrap_or(false).then(|| Live {
                title: text(&c["session_title"]),
                category: text(&c["category_name"]),
                viewers: c["viewer_count"].as_u64().unwrap_or(0),
                ..Default::default()
            }),
        })
    });
    let next = match &page["nextCursor"] {
        Value::Number(n) if n.as_i64() != Some(0) => Some(n.to_string()),
        Value::String(s) if s.chars().all(|c| c.is_ascii_alphanumeric() || "-_=".contains(c)) => {
            Some(s.clone()).filter(|s| !s.is_empty())
        }
        _ => None,
    };
    Some((channels.collect(), next))
}

/// Lê o playlist HLS principal; devolve as qualidades da maior para a menor.
fn parse_master(m3u8: &str) -> Vec<Variant> {
    let mut out: Vec<Variant> = Vec::new();
    let mut pending: Option<(u32, u32)> = None;
    for line in m3u8.lines().map(str::trim) {
        if let Some(attrs) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let value = |key: &str| {
                let rest = &attrs[attrs.find(key)? + key.len()..];
                rest.split(',').next()
            };
            let height = value("RESOLUTION=")
                .and_then(|r| r.split_once('x'))
                .and_then(|(_, h)| h.parse().ok())
                .unwrap_or(0);
            let fps = value("FRAME-RATE=").and_then(|f| f.parse::<f32>().ok()).unwrap_or(0.0);
            pending = Some((height, fps.round() as u32));
        } else if !line.is_empty() && !line.starts_with('#') {
            if let Some((height, fps)) = pending.take() {
                let name = match (height, fps) {
                    (0, _) => "Só áudio".to_owned(),
                    (h, f) if f > 30 => format!("{h}p{f}"),
                    (h, _) => format!("{h}p"),
                };
                out.push(Variant { name, height, url: line.to_owned() });
            }
        }
    }
    out.sort_by_key(|v| std::cmp::Reverse(v.height));
    out
}

/// Melhor qualidade que cabe em `max_height` (0 = sem limite).
pub fn pick(variants: &[Variant], max_height: u32) -> Option<usize> {
    if max_height == 0 {
        return (!variants.is_empty()).then_some(0);
    }
    variants
        .iter()
        .position(|v| v.height <= max_height)
        .or_else(|| variants.len().checked_sub(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MASTER: &str = "#EXTM3U\n\
        #EXT-X-STREAM-INF:BANDWIDTH=1,RESOLUTION=852x480,CODECS=\"avc1,mp4a\",FRAME-RATE=30.000\nhttps://x/480\n\
        #EXT-X-STREAM-INF:BANDWIDTH=9,RESOLUTION=1920x1080,CODECS=\"avc1,mp4a\",FRAME-RATE=60.000\nhttps://x/1080\n\
        #EXT-X-MEDIA:TYPE=SUBTITLES,URI=\"https://x/sub\"\n";

    #[test]
    fn twin_needs_proof() {
        assert!(same_title("Rolê  no centro !pix ", "rolê no centro !PIX"));
        assert!(!same_title("", ""));
        assert!(!same_title("ranked", "outra live"));
        assert!(verified(&json!({"verified": {"id": 1}})) && verified(&json!({"verified": true})));
        assert!(!verified(&json!({"verified": null})) && !verified(&json!({"verified": false})) && !verified(&json!({})));
    }

    #[test]
    fn chat_send() {
        assert!(send_result(200, r#"{"status":{"error":false,"code":200}}"#).is_ok());
        let slow = send_result(200, r#"{"status":{"error":true,"message":"SLOW_MODE_ERROR"}}"#);
        assert!(slow.unwrap_err().contains("Modo lento"));
        let emote = send_result(400, r#"{"message":"SUBSCRIBERS_ONLY_EMOTE_ERROR"}"#);
        assert!(emote.unwrap_err().contains("emote"));
        assert!(send_result(403, "<html>").unwrap_err().contains("403"));
        let r = Reply { id: "x".into(), user: "Y".into(), user_id: 9, content: "oi".into() };
        let body = chat_body("e ai".into(), Some(r));
        assert_eq!((&body["type"], &body["metadata"]["original_sender"]["id"]), (&json!("reply"), &json!(9)));
    }

    #[test]
    fn animated_sticker() {
        let mut gif = Vec::new();
        {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut gif);
            for c in [0, 255] {
                let img = image::RgbaImage::from_pixel(20, 10, image::Rgba([c, 0, 0, 255]));
                let delay = image::Delay::from_numer_denom_ms(200, 1);
                enc.encode_frame(image::Frame::from_parts(img, 0, 0, delay)).unwrap();
            }
        }
        let (image, ends) = decode_sticker(&gif).unwrap();
        assert_eq!((image.resolution(), ends.len()), ([120, 120], 2));
        assert!((ends[1] - 0.4).abs() < 0.01);
        assert!(decode_sticker(b"nada").is_none());
    }

    #[test]
    fn followed_page() {
        let page = serde_json::json!({"nextCursor": 5, "channels": [
            {"is_live": true, "channel_slug": "gaules", "user_username": "Gaules",
             "viewer_count": 10, "category_name": "CS", "profile_picture": null},
            {"is_live": false, "channel_slug": "xqc", "user_username": "xQc"},
        ]});
        let (list, next) = parse_followed(&page).unwrap();
        assert_eq!(next.as_deref(), Some("5"));
        assert_eq!(list[0].live.as_ref().unwrap().viewers, 10);
        assert!(list[1].live.is_none());
        assert!(parse_followed(&serde_json::json!({"message": "x"})).is_none());
        assert!(parse_followed(&serde_json::json!({"channels": [], "nextCursor": null})).unwrap().1.is_none());
    }

    #[test]
    fn recording_length() {
        assert_eq!(total_seconds("#EXTM3U\n#EXT-X-TWITCH-TOTAL-SECS:3605.100\n#EXTINF:1,"), Some(3605.1));
        assert_eq!(total_seconds("#EXTM3U"), None);
    }

    #[test]
    fn master_and_pick() {
        let v = parse_master(MASTER);
        let names: Vec<_> = v.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["1080p60", "480p"]);
        assert_eq!(v[1].url, "https://x/480");
        assert_eq!(pick(&v, 0), Some(0));
        assert_eq!(pick(&v, 720), Some(1));
        assert_eq!(pick(&v, 160), Some(1));
        assert_eq!(pick(&[], 0), None);
    }
}

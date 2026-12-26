//! Ditado: grava o microfone padrão e transforma em texto neste PC mesmo, com
//! o Whisper da pasta `voz`. O som fica só na memória e não sai daqui.
use eframe::egui;
use std::io::Write as _;
use std::os::windows::process::CommandExt as _;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::Duration;

const RATE: usize = 16_000;
/// 50 ms de som.
const CHUNK: usize = RATE / 20;
const CHUNKS_PER_SECOND: usize = RATE / CHUNK;
/// O Whisper entende blocos de até 30 s.
const MAX_SECONDS: usize = 28;

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    cancel: AtomicBool,
    thinking: AtomicBool,
    level: AtomicU32,
}

/// Um ditado em andamento; descartar desliga o microfone.
pub struct Voice {
    pub slug: String,
    shared: Arc<Shared>,
}

impl Voice {
    /// `done` recebe o texto, a menos que o ditado seja descartado antes.
    pub fn start(
        slug: &str, ctx: egui::Context, done: impl FnOnce(Result<String, String>) + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        std::thread::spawn(move || {
            let result = record(&s).and_then(|sound| {
                s.thinking.store(true, Relaxed);
                ctx.request_repaint();
                if s.cancel.load(Relaxed) { Ok(String::new()) } else { transcribe(&sound) }
            });
            if !s.cancel.load(Relaxed) {
                done(result);
                ctx.request_repaint();
            }
        });
        Self { slug: slug.to_owned(), shared }
    }

    pub fn finish(&self) {
        self.shared.stop.store(true, Relaxed);
    }

    /// Já desligou o microfone e está escrevendo.
    pub fn thinking(&self) -> bool {
        self.shared.thinking.load(Relaxed)
    }

    /// Volume da fala, de 0 a 1.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.shared.level.load(Relaxed))
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        self.shared.cancel.store(true, Relaxed);
    }
}

/// Junta o som e percebe quando a pessoa terminou de falar.
struct Listener {
    sound: Vec<i16>,
    /// Ruído de fundo: o volume mais baixo ouvido até aqui.
    floor: f32,
    spoke: usize,
    quiet: usize,
}

impl Listener {
    fn new() -> Self {
        Self { sound: Vec::new(), floor: f32::MAX, spoke: 0, quiet: 0 }
    }

    /// Volume do pedaço, e se já pode parar de ouvir.
    fn hear(&mut self, chunk: &[i16]) -> (f32, bool) {
        let sum: f32 = chunk.iter().map(|s| f32::from(*s).powi(2)).sum();
        let volume = (sum / chunk.len().max(1) as f32).sqrt();
        self.floor = self.floor.min(volume);
        self.sound.extend_from_slice(chunk);
        if volume > (self.floor * 3.0).clamp(150.0, 1500.0) {
            self.spoke += 1;
            self.quiet = 0;
        } else {
            self.quiet += 1;
        }
        let wait = if self.heard() { CHUNKS_PER_SECOND * 2 } else { CHUNKS_PER_SECOND * 7 };
        let full = self.sound.len() >= RATE * MAX_SECONDS;
        ((volume / 5000.0).sqrt().min(1.0), self.quiet >= wait || full)
    }

    /// Ouviu mais que um estalo?
    fn heard(&self) -> bool {
        self.spoke >= 3
    }
}

fn record(shared: &Shared) -> Result<Vec<i16>, String> {
    let mut listener = Listener::new();
    let mut hear = |chunk: &[i16]| {
        let (level, done) = listener.hear(chunk);
        shared.level.store(level.to_bits(), Relaxed);
        done || shared.stop.load(Relaxed) || shared.cancel.load(Relaxed)
    };
    // O teste automático ouve um arquivo, nunca o microfone.
    #[cfg(feature = "ui-test")]
    {
        let file = std::env::var("KICK_TEST_MIC").map_err(|_| "Sem microfone de teste".to_owned())?;
        let bytes = std::fs::read(file).unwrap();
        let sound: Vec<i16> =
            bytes[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let silence = [0; CHUNK];
        let mut chunks = sound.chunks(CHUNK);
        while !hear(chunks.next().unwrap_or(&silence)) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    #[cfg(not(feature = "ui-test"))]
    microphone::listen(&mut hear)?;
    if listener.heard() {
        Ok(listener.sound)
    } else {
        Err("Não ouvi nada. Veja se o microfone certo é o padrão do Windows.".into())
    }
}

fn wav(sound: &[i16]) -> Vec<u8> {
    let bytes = sound.len() as u32 * 2;
    let rate = RATE as u32;
    let mut out = Vec::with_capacity(44 + bytes as usize);
    out.extend(b"RIFF");
    out.extend((36 + bytes).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    // PCM, um canal.
    out.extend([1, 0, 1, 0]);
    out.extend(rate.to_le_bytes());
    out.extend((rate * 2).to_le_bytes());
    out.extend([2, 0, 16, 0]);
    out.extend(b"data");
    out.extend(bytes.to_le_bytes());
    out.extend(sound.iter().flat_map(|s| s.to_le_bytes()));
    out
}

fn transcribe(sound: &[i16]) -> Result<String, String> {
    const NO_WINDOW: u32 = 0x0800_0000;
    const BELOW_NORMAL: u32 = 0x0000_4000;
    let dir = std::env::current_exe().unwrap_or_default().with_file_name("voz");
    let missing = "Não achei a pasta voz, que faz o ditado, ao lado do programa";
    if !dir.join("modelo.bin").exists() {
        return Err(missing.into());
    }
    // Olhar só o trecho gravado (50 passos por segundo) corta a espera pela metade.
    let context = (sound.len() * 50 / RATE + 100).clamp(768, 1500).to_string();
    let mut child = Command::new(dir.join("whisper-cli.exe"))
        // Sem o `-of`, o `-f -` tira o texto da saída.
        // Nomes relativos: o Whisper não abre caminhos com acento.
        .current_dir(&dir)
        .args(["-m", "modelo.bin", "-f", "-", "-of", "x", "-l", "pt", "-t", "4", "-bs", "1", "-bo", "1"])
        .args(["-nt", "-np", "-sns", "-ac", &context])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(NO_WINDOW | BELOW_NORMAL)
        .spawn()
        .map_err(|_| missing.to_owned())?;
    // Fechar a entrada avisa que o som acabou.
    let _ = child.stdin.take().unwrap().write_all(&wav(sound));
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("O ditado não funcionou neste PC".into());
    }
    let text = clean(&String::from_utf8_lossy(&out.stdout));
    if text.is_empty() { Err("Não entendi, fale de novo".into()) } else { Ok(text) }
}

/// Tira as anotações de som, como `[Música]` e `(risos)`.
fn clean(s: &str) -> String {
    let mut depth = 0u32;
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            '♪' => {}
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(not(feature = "ui-test"))]
mod microphone {
    use super::{CHUNK, Duration, RATE};
    use std::ptr::null_mut;

    #[repr(C)]
    struct Format {
        tag: u16,
        channels: u16,
        rate: u32,
        bytes_per_second: u32,
        block: u16,
        bits: u16,
        extra: u16,
    }

    #[repr(C)]
    struct Header {
        data: *mut i16,
        size: u32,
        recorded: u32,
        user: usize,
        flags: u32,
        loops: u32,
        next: *mut Header,
        reserved: usize,
    }

    type Handle = *mut std::ffi::c_void;

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn waveInOpen(h: *mut Handle, id: u32, f: *const Format, call: usize, user: usize, flags: u32) -> u32;
        fn waveInPrepareHeader(h: Handle, header: *mut Header, size: u32) -> u32;
        fn waveInUnprepareHeader(h: Handle, header: *mut Header, size: u32) -> u32;
        fn waveInAddBuffer(h: Handle, header: *mut Header, size: u32) -> u32;
        fn waveInStart(h: Handle) -> u32;
        fn waveInReset(h: Handle) -> u32;
        fn waveInClose(h: Handle) -> u32;
    }

    /// Entrega o som do microfone padrão até `hear` dizer que chega.
    pub fn listen(hear: &mut dyn FnMut(&[i16]) -> bool) -> Result<(), String> {
        const DEFAULT: u32 = u32::MAX;
        const DONE: u32 = 1;
        const SIZE: u32 = size_of::<Header>() as u32;
        const BUFFERS: usize = 8;
        let rate = RATE as u32;
        let format = Format {
            tag: 1, channels: 1, rate, bytes_per_second: rate * 2, block: 2, bits: 16, extra: 0,
        };
        let mut h: Handle = null_mut();
        if unsafe { waveInOpen(&mut h, DEFAULT, &format, 0, 0, 0) } != 0 {
            return Err("Não consegui abrir o microfone. Veja a permissão nas configurações do Windows.".into());
        }
        let mut sound = vec![0i16; CHUNK * BUFFERS];
        let data = sound.as_mut_ptr();
        let mut headers: Vec<Header> = (0..BUFFERS)
            .map(|i| Header {
                data: unsafe { data.add(i * CHUNK) },
                size: CHUNK as u32 * 2,
                recorded: 0, user: 0, flags: 0, loops: 0, next: null_mut(), reserved: 0,
            })
            .collect();
        // Daqui até o fechamento o Windows escreve nestes blocos: só por ponteiro.
        let first = headers.as_mut_ptr();
        let mut working = true;
        unsafe {
            for i in 0..BUFFERS {
                working &= waveInPrepareHeader(h, first.add(i), SIZE) == 0;
                working &= waveInAddBuffer(h, first.add(i), SIZE) == 0;
            }
            working &= waveInStart(h) == 0;
            let (mut i, mut idle) = (0, 0);
            while working {
                let header = first.add(i);
                if (&raw const (*header).flags).read_volatile() & DONE == 0 {
                    // Microfone desconectado no meio da fala para de entregar som.
                    idle += 1;
                    working = idle < 200;
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                idle = 0;
                let n = (*header).recorded as usize / 2;
                if hear(std::slice::from_raw_parts((*header).data, n)) {
                    break;
                }
                working = waveInAddBuffer(h, header, SIZE) == 0;
                i = (i + 1) % BUFFERS;
            }
            waveInReset(h);
            for i in 0..BUFFERS {
                waveInUnprepareHeader(h, first.add(i), SIZE);
            }
            waveInClose(h);
        }
        if working { Ok(()) } else { Err("O microfone parou de responder".into()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stops_after_speech() {
        let (loud, noise) = ([4000i16; CHUNK], [40i16; CHUNK]);
        let mut l = Listener::new();
        for chunk in [&noise; 20].into_iter().chain([&loud; 20]).chain([&noise; 39]) {
            assert!(!l.hear(chunk).1);
        }
        assert!(l.hear(&noise).1 && l.heard());
        let mut l = Listener::new();
        let chunks = (0..).take_while(|_| !l.hear(&noise).1).count();
        assert!(chunks == CHUNKS_PER_SECOND * 7 - 1 && !l.heard());
        let mut l = Listener::new();
        l.hear(&noise);
        while !l.hear(&loud).1 {}
        assert_eq!(l.sound.len(), RATE * MAX_SECONDS);
    }

    #[test]
    fn cleans_text() {
        assert_eq!(clean("\n [Música] E aí (risos)\n galera ♪\n"), "E aí galera");
        assert_eq!(clean(" [MÚSICA DE FUNDO]"), "");
        assert_eq!(wav(&[1, 2]).len(), 48);
    }
}

//! Sessão da Kick: guardada em `conta.bin`, criptografada pelo Windows
//! (DPAPI), legível só pelo mesmo usuário neste PC.
#![allow(dead_code)] // compartilhado entre o app e a janela de login
use std::ffi::c_void;
use std::path::PathBuf;
use std::time::Duration;

pub const USER_AGENT: &str = concat!("KickStream/", env!("CARGO_PKG_VERSION"));

pub fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .user_agent(USER_AGENT)
        // Reaproveitar conexões poupa um aperto de mão TLS por pedido.
        .max_idle_connections(20)
        .max_idle_connections_per_host(8)
        .tls_config(tls)
        .build()
        .into()
}

pub fn followed_url() -> String {
    #[cfg(feature = "ui-test")]
    if let Ok(url) = std::env::var("KICK_TEST_FOLLOWED") {
        return url;
    }
    "https://kick.com/api/v2/channels/followed".into()
}

pub const PROFILE_PREFIX: &str = "KickStream-login-";

/// Apaga perfis de login que sobraram (janela cancelada ou encerrada à força).
/// `false` se algum ainda está em uso.
pub fn sweep_profiles() -> bool {
    let mut clean = true;
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else { return true };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_prefix(PROFILE_PREFIX) else { continue };
        if !id.trim_end_matches('x').bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        // O Windows não renomeia uma pasta em uso: assim um login em andamento
        // nunca perde os arquivos.
        let trash = entry.path().with_file_name(format!("{name}x"));
        clean &= std::fs::rename(entry.path(), &trash).is_ok()
            && std::fs::remove_dir_all(&trash).is_ok();
    }
    clean
}

/// O navegador embutido leva um instante para soltar os arquivos.
pub fn sweep_profiles_wait(limit: std::time::Duration) {
    let start = std::time::Instant::now();
    while !sweep_profiles() && start.elapsed() < limit {
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

/// A Kick confirma que a sessão é de uma conta conectada?
pub fn valid(agent: &ureq::Agent, token: &str) -> bool {
    // Nada que não caiba num cabeçalho HTTP chega à rede.
    token.bytes().all(|b| b.is_ascii_graphic())
        && agent
            .get(followed_url())
            .header("Accept", "application/json")
            .header("Authorization", format!("Bearer {token}"))
            .call()
            .is_ok()
}

const FILE: &str = "conta.bin";

fn path(file: &str) -> PathBuf {
    std::env::current_exe().unwrap_or_default().with_file_name(file)
}

pub fn save(token: &str) -> bool {
    write(FILE, token)
}

pub fn load() -> Option<String> {
    read(FILE)
}

pub fn clear() {
    remove(FILE);
}

/// Guarda um texto criptografado ao lado do programa.
pub fn write(file: &str, text: &str) -> bool {
    crypt(text.as_bytes(), true).is_some_and(|b| std::fs::write(path(file), b).is_ok())
}

/// Igual, mas uma queda no meio não perde o que já estava guardado.
pub fn write_safe(file: &str, text: &str) -> bool {
    let temp = format!("{file}.tmp");
    write(&temp, text) && std::fs::rename(path(&temp), path(file)).is_ok()
}

pub fn read(file: &str) -> Option<String> {
    String::from_utf8(crypt(&std::fs::read(path(file)).ok()?, false)?).ok()
}

pub fn remove(file: &str) {
    let _ = std::fs::remove_file(path(file));
}

#[repr(C)]
struct Blob {
    len: u32,
    data: *mut u8,
}

type CryptFn = unsafe extern "system" fn(
    *const Blob, *const c_void, *const c_void, *const c_void, *const c_void, u32, *mut Blob,
) -> i32;

#[link(name = "crypt32")]
unsafe extern "system" {
    fn CryptProtectData(
        input: *const Blob, name: *const c_void, entropy: *const c_void, reserved: *const c_void,
        prompt: *const c_void, flags: u32, output: *mut Blob,
    ) -> i32;
    fn CryptUnprotectData(
        input: *const Blob, name: *const c_void, entropy: *const c_void, reserved: *const c_void,
        prompt: *const c_void, flags: u32, output: *mut Blob,
    ) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LocalFree(p: *mut c_void) -> *mut c_void;
}

fn crypt(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    const UI_FORBIDDEN: u32 = 1;
    let f: CryptFn = if protect { CryptProtectData } else { CryptUnprotectData };
    let input = Blob { len: data.len() as u32, data: data.as_ptr() as *mut u8 };
    let mut out = Blob { len: 0, data: std::ptr::null_mut() };
    let null = std::ptr::null();
    unsafe {
        if f(&input, null, null, null, null, UI_FORBIDDEN, &mut out) == 0 {
            return None;
        }
        let bytes = std::slice::from_raw_parts(out.data, out.len as usize).to_vec();
        LocalFree(out.data as *mut c_void);
        Some(bytes)
    }
}

/// O cookie vem codificado para URL (`123%7Cabc`).
pub fn encode_cookie(v: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.~".contains(&b);
    v.bytes().map(|b| if plain(b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

pub fn decode_cookie(v: &str) -> String {
    let b = v.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| v.get(i + 1..i + 3)).flatten();
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(c) => {
                out.push(c);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protects_session() {
        let secret = b"1|sessao-de-teste";
        let enc = crypt(secret, true).unwrap();
        assert!(!enc.windows(secret.len()).any(|w| w == secret));
        assert_eq!(crypt(&enc, false).unwrap(), secret);
        assert!(crypt(b"lixo", false).is_none());
    }

    #[test]
    fn cookies() {
        assert_eq!(decode_cookie("12%7CabC"), "12|abC");
        assert_eq!(decode_cookie("a%"), "a%");
        assert_eq!(encode_cookie("12|abC"), "12%7CabC");
    }
}

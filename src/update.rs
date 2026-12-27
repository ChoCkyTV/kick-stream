//! Versão nova publicada no GitHub: descobrir, baixar e instalar por cima.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const FILE: &str = "KickStream-Setup.exe";
const REPO: &str = "ChoCkyTV/kick-stream";
const FAILED: &str = "Não consegui baixar a atualização. Tente de novo.";

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    url: String,
    size: u64,
    sha256: String,
}

fn folder() -> PathBuf {
    std::env::temp_dir().join("KickStream-atualizacao")
}

/// Só quem usou o instalador pode instalar por cima.
fn installed() -> bool {
    cfg!(feature = "ui-test")
        || std::env::current_exe().is_ok_and(|e| e.with_file_name("unins000.exe").exists())
}

/// A versão publicada, se for mais nova que esta.
pub fn check(a: &ureq::Agent) -> Option<Release> {
    if !installed() {
        return None;
    }
    #[allow(unused_mut)]
    let mut url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    #[cfg(feature = "ui-test")]
    {
        url = std::env::var("KICK_TEST_UPDATE").ok()?;
    }
    let text = a.get(&url).call().ok()?.body_mut().read_to_string().ok()?;
    parse(&serde_json::from_str(&text).ok()?, env!("CARGO_PKG_VERSION"))
}

fn parse(v: &Value, current: &str) -> Option<Release> {
    let version = v["tag_name"].as_str()?.strip_prefix('v')?;
    if numbers(version)? <= numbers(current)? {
        return None;
    }
    let file = v["assets"].as_array()?.iter().find(|f| f["name"] == FILE)?;
    let url = file["browser_download_url"].as_str()?;
    let ours = url.starts_with(&format!("https://github.com/{REPO}/releases/download/"));
    if !ours && !cfg!(feature = "ui-test") {
        return None;
    }
    let sha256 = file["digest"].as_str()?.strip_prefix("sha256:")?.to_lowercase();
    Some(Release { version: version.into(), url: url.into(), size: file["size"].as_u64()?, sha256 })
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let list: Result<Vec<u32>, _> = version.split('.').map(str::parse).collect();
    list.ok()?.try_into().ok()
}

/// Baixa e confere o instalador; `progress` recebe de 0 a 100.
pub fn download(a: &ureq::Agent, r: &Release, progress: impl Fn(u32)) -> Result<PathBuf, String> {
    let dir = folder();
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|_| FAILED)?;
    let path = dir.join(FILE);
    let result = fetch(a, r, &path, progress);
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    result.map(|()| path)
}

fn fetch(a: &ureq::Agent, r: &Release, path: &Path, progress: impl Fn(u32)) -> Result<(), String> {
    let response = a
        .get(&r.url)
        .config()
        .timeout_global(Some(Duration::from_secs(3600)))
        .timeout_connect(Some(Duration::from_secs(15)))
        .build()
        .call()
        .map_err(|_| FAILED)?;
    let mut body = response.into_body().into_reader().take(r.size + 1);
    let mut file = std::fs::File::create(path).map_err(|_| FAILED)?;
    let (mut hash, mut done, mut shown) = (Sha256::new(), 0, 0);
    let mut buffer = vec![0; 256 * 1024];
    loop {
        let n = body.read(&mut buffer).map_err(|_| FAILED)?;
        if n == 0 {
            break;
        }
        file.write_all(&buffer[..n]).map_err(|_| "Não há espaço no disco para a atualização")?;
        hash.update(&buffer[..n]);
        done += n as u64;
        let percent = (done * 100 / r.size.max(1)) as u32;
        if percent > shown {
            shown = percent;
            progress(percent.min(100));
        }
    }
    let sum: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if done != r.size || sum != r.sha256 {
        return Err("A atualização veio com defeito. Tente de novo.".into());
    }
    Ok(())
}

/// Instala por cima, mostrando só o andamento, e reabre o programa no fim.
pub fn install(path: &Path) -> bool {
    std::process::Command::new(path)
        .args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/ABRIR=1"])
        .spawn()
        .is_ok()
}

/// Apaga o instalador que a última atualização deixou. Ele ainda está
/// terminando quando reabre o programa.
pub fn clean() {
    for _ in 0..20 {
        let _ = std::fs::remove_dir_all(folder());
        if !folder().exists() {
            return;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(tag: &str, url: &str) -> Value {
        json!({"tag_name": tag, "assets": [
            {"name": "outro.zip"},
            {"name": FILE, "size": 9, "digest": "sha256:AB", "browser_download_url": url},
        ]})
    }

    #[test]
    fn only_newer_versions_from_our_page() {
        let url = "https://github.com/ChoCkyTV/kick-stream/releases/download/v1.10.0/KickStream-Setup.exe";
        let found = parse(&release("v1.10.0", url), "1.9.3").unwrap();
        assert_eq!((found.version.as_str(), found.sha256.as_str(), found.size), ("1.10.0", "ab", 9));
        assert!(parse(&release("v1.10.0", url), "1.10.0").is_none());
        assert!(parse(&release("v1.10.0", url), "2.0.0").is_none());
        assert!(parse(&release("teste", url), "1.0.0").is_none());
        if !cfg!(feature = "ui-test") {
            assert!(parse(&release("v1.10.0", "https://exemplo.com/x.exe"), "1.0.0").is_none());
        }
        assert!(parse(&json!({"message": "Not Found"}), "1.0.0").is_none());
    }

    #[test]
    fn download_is_checked() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut s in server.incoming().flatten() {
                let _ = s.read(&mut [0; 4096]);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc");
            }
        });
        let good = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let mut r = Release { version: "9.0.0".into(), url, size: 3, sha256: good.into() };
        let path = std::env::temp_dir().join(format!("kick-teste-{}", std::process::id()));
        let agent = crate::account::agent();
        assert_eq!(fetch(&agent, &r, &path, |_| ()), Ok(()));
        assert_eq!(std::fs::read(&path).unwrap(), b"abc");
        r.sha256.replace_range(0..1, "c");
        assert!(fetch(&agent, &r, &path, |_| ()).is_err());
        (r.size, r.sha256) = (2, good.into());
        assert!(fetch(&agent, &r, &path, |_| ()).is_err());
        let _ = std::fs::remove_file(path);
    }
}

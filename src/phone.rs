//! Envoyer des fichiers au téléphone : un tout petit serveur sur le Wi-Fi, qui ne montre que ces
//! fichiers-là, à une adresse tirée au hasard, et qui s'arrête dès que la carte se ferme.

use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Arc;
use std::time::Duration;

pub struct Share {
    pub url: String,
    pub files: Vec<PathBuf>,
    /// le téléphone a pris au moins un fichier en entier
    pub received: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl Drop for Share {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
    }
}

/// L'adresse du PC sur le réseau de la maison (rien n'est envoyé pour la trouver).
pub fn local_ip() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

/// `bind` : 0.0.0.0 pour le téléphone, 127.0.0.1 pour les essais.
pub fn share(files: Vec<PathBuf>, bind: Ipv4Addr, show: Ipv4Addr) -> std::io::Result<Share> {
    let listener = TcpListener::bind((bind, 0))?;
    listener.set_nonblocking(true)?;
    // Un identifiant de Windows : 122 bits tirés au hasard.
    let token = format!("{:032x}", unsafe { windows::Win32::System::Com::CoCreateGuid() }.map_err(std::io::Error::other)?.to_u128());
    let url = format!("http://{show}:{}/{token}", listener.local_addr()?.port());
    let (stop, received) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let (halt, got, list) = (stop.clone(), received.clone(), Arc::new(files.clone()));
    std::thread::spawn(move || {
        while !halt.load(SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let (token, list, got) = (token.clone(), list.clone(), got.clone());
                    std::thread::spawn(move || {
                        let _ = answer(stream, &token, &list, &got);
                    });
                }
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    });
    Ok(Share { url, files, received, stop })
}

pub fn name(path: &std::path::Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "fichier".into())
}

fn size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} Go", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} Mo", b as f64 / (1u64 << 20) as f64),
        b => format!("{} Ko", (b / 1024).max(1)),
    }
}

fn mime(path: &std::path::Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

/// Le nom du fichier tel que l'en-tête HTTP l'accepte, accents compris.
fn encoded(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn page(token: &str, files: &[PathBuf]) -> String {
    let mut body = String::from("<!doctype html><html lang=fr><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'><title>Depuis le PC</title><style>body{margin:0;padding:24px 18px;background:#0e1016;color:#f4f5f7;font:16px -apple-system,system-ui,sans-serif}h1{font-size:22px;margin:0 0 18px}div{background:#191c25;border-radius:18px;padding:14px;margin:0 0 14px}img,video{width:100%;border-radius:12px;margin:0 0 12px;display:block}p{margin:0 0 12px;word-break:break-word}small{color:#9aa0ac}a{display:block;text-align:center;background:#3b82f6;color:#fff;text-decoration:none;border-radius:12px;padding:14px;font-weight:600}</style><h1>Depuis le PC</h1>");
    for (i, file) in files.iter().enumerate() {
        let bytes = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
        let kind = mime(file);
        body.push_str("<div>");
        if kind.starts_with("image/") {
            body.push_str(&format!("<img src='/{token}/{i}?voir' alt=''>"));
        } else if kind.starts_with("video/") {
            body.push_str(&format!("<video src='/{token}/{i}?voir' controls playsinline></video>"));
        }
        body.push_str(&format!("<p>{}<br><small>{}</small></p><a href='/{token}/{i}' download>Télécharger</a></div>", escaped(&name(file)), size(bytes)));
    }
    body
}

/// « bytes=100-199 », « bytes=100- », « bytes=-50 » dans un fichier de `len` octets.
fn range(value: &str, len: u64) -> Option<(u64, u64)> {
    let (a, b) = value.strip_prefix("bytes=")?.split_once('-')?;
    let last = len.checked_sub(1)?;
    let (from, to) = match (a.parse::<u64>().ok(), b.parse::<u64>().ok()) {
        (Some(a), Some(b)) => (a, b.min(last)),
        (Some(a), None) => (a, last),
        (None, Some(n)) if n > 0 => (len.saturating_sub(n), last),
        _ => return None,
    };
    (from <= to).then_some((from, to))
}

fn answer(mut stream: TcpStream, token: &str, files: &[PathBuf], received: &AtomicBool) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(60)))?;
    let mut request = Vec::new();
    let mut chunk = [0u8; 1024];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut chunk)?;
        if n == 0 || request.len() > 16_384 {
            return Ok(());
        }
        request.extend_from_slice(&chunk[..n]);
    }
    let request = String::from_utf8_lossy(&request);
    let mut lines = request.lines();
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, target) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    let wanted = lines.find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("range")).map(|(_, v)| v.trim().to_string()));
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let rest = path.strip_prefix('/').and_then(|p| p.strip_prefix(token));
    let get = method == "GET" || method == "HEAD";
    let missing = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    match rest {
        Some("") | Some("/") if get => {
            let body = page(token, files);
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len())?;
            if method == "GET" {
                stream.write_all(body.as_bytes())?;
            }
        }
        Some(rest) if get => {
            let Some(file) = rest.strip_prefix('/').and_then(|n| n.parse::<usize>().ok()).and_then(|i| files.get(i)) else { return stream.write_all(missing.as_bytes()) };
            let mut source = std::fs::File::open(file)?;
            let len = source.metadata()?.len();
            let part = wanted.and_then(|v| range(&v, len));
            let (from, to) = part.unwrap_or((0, len.saturating_sub(1)));
            let count = if len == 0 { 0 } else { to - from + 1 };
            let status = if part.is_some() { format!("206 Partial Content\r\nContent-Range: bytes {from}-{to}/{len}") } else { "200 OK".into() };
            let how = if query == "voir" { "inline" } else { "attachment" };
            write!(stream, "HTTP/1.1 {status}\r\nContent-Type: {}\r\nContent-Length: {count}\r\nContent-Disposition: {how}; filename*=UTF-8''{}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n", mime(file), encoded(&name(file)))?;
            if method == "GET" {
                source.seek(SeekFrom::Start(from))?;
                let sent = std::io::copy(&mut source.take(count), &mut stream)?;
                if sent == count && to + 1 >= len && how == "attachment" {
                    received.store(true, SeqCst);
                }
            }
        }
        _ => stream.write_all(missing.as_bytes())?,
    }
    stream.flush()
}

#[cfg(test)]
mod essais {
    use super::*;

    fn ask(url: &str, path: &str, extra: &str) -> String {
        let (host, _) = url.strip_prefix("http://").unwrap().split_once('/').unwrap();
        let mut s = TcpStream::connect(host).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: {host}\r\n{extra}\r\n").unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).unwrap();
        String::from_utf8_lossy(&out).into_owned()
    }

    #[test]
    fn le_telephone_recoit_le_fichier_et_rien_d_autre() {
        let file = std::env::temp_dir().join(format!("été {}.txt", std::process::id()));
        std::fs::write(&file, "0123456789").unwrap();
        let share = share(vec![file.clone()], Ipv4Addr::LOCALHOST, Ipv4Addr::LOCALHOST).unwrap();
        let token = share.url.rsplit('/').next().unwrap().to_string();
        assert_eq!(token.len(), 32);
        assert!(ask(&share.url, &format!("/{token}"), "").contains("Télécharger"));
        assert!(!share.received.load(SeqCst));
        let part = ask(&share.url, &format!("/{token}/0"), "Range: bytes=2-4\r\n");
        assert!(part.starts_with("HTTP/1.1 206") && part.ends_with("\r\n\r\n234"), "{part}");
        let whole = ask(&share.url, &format!("/{token}/0"), "");
        assert!(whole.contains("filename*=UTF-8''%C3%A9t%C3%A9") && whole.ends_with("0123456789"), "{whole}");
        std::thread::sleep(Duration::from_millis(100));
        assert!(share.received.load(SeqCst));
        for path in ["/", "/abc", &format!("/{token}/1"), &format!("/{token}/../0"), &format!("/{token}x")] {
            assert!(ask(&share.url, path, "").starts_with("HTTP/1.1 404"), "{path}");
        }
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn morceaux() {
        assert_eq!(range("bytes=0-", 10), Some((0, 9)));
        assert_eq!(range("bytes=-3", 10), Some((7, 9)));
        assert_eq!(range("bytes=4-99", 10), Some((4, 9)));
        assert_eq!(range("bytes=20-", 10), None);
        assert_eq!(range("bytes=0-1", 0), None);
    }
}

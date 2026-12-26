//! Téléchargement d'un lien avec yt-dlp, sans fenêtre noire.
use std::io::{BufRead, BufReader, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Job {
    pub label: String,
    pub percent: f32,
    pub done: bool,
    pub error: Option<String>,
}

pub type Jobs = Arc<Mutex<Vec<Job>>>;

pub fn folder() -> PathBuf {
    let p = Path::new(&std::env::var("USERPROFILE").unwrap_or_default()).join("Downloads").join("Etagere");
    let _ = std::fs::create_dir_all(&p);
    p
}

pub fn is_link(s: &str) -> bool {
    (s.starts_with("https://") || s.starts_with("http://")) && !s.contains(char::is_whitespace) && s.len() < 2000
}

fn ytdlp() -> PathBuf {
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let scoop = Path::new(&home).join("scoop").join("shims").join("yt-dlp.exe");
    if scoop.exists() { scoop } else { PathBuf::from("yt-dlp.exe") }
}

pub fn start(url: String, audio: bool, jobs: Jobs) -> std::thread::JoinHandle<()> {
    let index = {
        let mut j = jobs.lock().unwrap();
        let label = url.split("//").nth(1).unwrap_or(&url).chars().take(34).collect();
        j.push(Job { label, percent: 0.0, done: false, error: None });
        j.len() - 1
    };
    std::thread::spawn(move || {
        let mut c = Command::new(ytdlp());
        c.args(["--newline", "--progress", "--no-playlist", "--no-mtime", "--js-runtimes", "node", "--encoding", "utf-8"])
            .arg("-P").arg(folder())
            .args(["-o", "%(title).80B.%(ext)s"]);
        if audio {
            c.args(["-x", "--audio-format", "mp3", "--audio-quality", "0"]);
        } else {
            c.args(["-S", "res:1080,vcodec:h264,acodec:aac", "--merge-output-format", "mp4"]);
        }
        c.arg("--").arg(&url).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(0x0800_0000);
        let fail = |msg: String| {
            let mut j = jobs.lock().unwrap();
            j[index].error = Some(msg);
            j[index].done = true;
        };
        let mut child = match c.spawn() {
            Ok(ch) => ch,
            Err(_) => return fail("yt-dlp introuvable".into()),
        };
        let mut err = child.stderr.take().unwrap();
        let errors = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = err.read_to_string(&mut s);
            s
        });
        for line in BufReader::new(child.stdout.take().unwrap()).split(b'\n').map_while(Result::ok) {
            let line = String::from_utf8_lossy(&line);
            if let Some(rest) = line.strip_prefix("[download]") {
                let rest = rest.trim();
                if let Some(p) = rest.split('%').next().and_then(|v| v.parse::<f32>().ok()) {
                    jobs.lock().unwrap()[index].percent = p;
                } else if let Some(name) = rest.strip_prefix("Destination:") {
                    if let Some(n) = Path::new(name.trim()).file_name() {
                        jobs.lock().unwrap()[index].label = n.to_string_lossy().into_owned();
                    }
                }
            }
        }
        let ok = child.wait().map(|s| s.success()).unwrap_or(false);
        let log = errors.join().unwrap_or_default();
        if ok {
            let mut j = jobs.lock().unwrap();
            j[index].percent = 100.0;
            j[index].done = true;
        } else {
            let last = log.lines().rev().find(|l| l.starts_with("ERROR")).unwrap_or("Lien non pris en charge");
            fail(last.chars().take(120).collect());
        }
    })
}

/// Les fichiers de l'étagère, du plus récent au plus ancien.
pub fn recent(n: usize) -> Vec<PathBuf> {
    let mut v: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(folder())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_file())
        .filter(|e| {
            let name = e.file_name().to_string_lossy().to_lowercase();
            !(name.ends_with(".part") || name.ends_with(".ytdl") || name.contains(".temp."))
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().take(n).map(|x| x.1).collect()
}

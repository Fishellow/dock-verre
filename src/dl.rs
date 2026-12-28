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
    /// arrêté par l'utilisateur : la ligne disparaît et les morceaux sont effacés
    pub cancelled: bool,
    /// processus qui travaille pour cette ligne (0 : aucun)
    pid: u32,
}

pub type Jobs = Arc<Mutex<Vec<Job>>>;

/// La croix d'une ligne : arrête le travail en cours, ou retire une erreur.
pub fn cancel(jobs: &Jobs, index: usize) {
    let pid = {
        let mut j = jobs.lock().unwrap();
        let Some(job) = j.get_mut(index) else { return };
        job.cancelled = true;
        job.error = None;
        job.pid
    };
    kill(pid);
}

/// Arrête le processus et ceux qu'il a lancés (yt-dlp fait travailler ffmpeg).
fn kill(pid: u32) {
    if pid != 0 {
        let _ = Command::new("taskkill.exe").args(["/T", "/F", "/PID", &pid.to_string()]).creation_flags(0x0800_0000).status();
    }
}

/// Note le processus d'une ligne ; s'il a été annulé entre-temps, on l'arrête tout de suite.
fn running(jobs: &Jobs, index: usize, pid: u32) {
    let cancelled = {
        let mut j = jobs.lock().unwrap();
        j[index].pid = pid;
        j[index].cancelled
    };
    if cancelled {
        kill(pid);
    }
}

/// Après une annulation : attend la fin du processus, marque la ligne finie.
fn stopped(jobs: &Jobs, index: usize) -> bool {
    let mut j = jobs.lock().unwrap();
    j[index].pid = 0;
    if j[index].cancelled {
        j[index].done = true;
    }
    j[index].cancelled
}

/// Efface les morceaux d'un téléchargement annulé, et rien d'autre.
fn remove_partial(files: &[PathBuf]) {
    for file in files {
        let (Some(name), Some(stem)) = (file.file_name().and_then(|n| n.to_str()), file.file_stem().and_then(|n| n.to_str())) else { continue };
        let (part, temp) = (format!("{name}.part"), format!("{stem}.temp."));
        for e in std::fs::read_dir(folder()).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n == name || n.starts_with(&part) || n.starts_with(&temp) || n == format!("{name}.ytdl") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

pub fn folder() -> PathBuf {
    let p = Path::new(&std::env::var("USERPROFILE").unwrap_or_default()).join("Downloads").join("Etagere");
    let _ = std::fs::create_dir_all(&p);
    p
}

pub fn is_link(s: &str) -> bool {
    (s.starts_with("https://") || s.starts_with("http://")) && !s.contains(char::is_whitespace) && s.len() < 2000
}

fn ytdlp() -> PathBuf {
    crate::tools::find("yt-dlp.exe").unwrap_or_else(|| PathBuf::from("yt-dlp.exe"))
}

pub fn start(url: String, format: &'static str, jobs: Jobs) -> std::thread::JoinHandle<()> {
    let index = {
        let mut j = jobs.lock().unwrap();
        let label = url.split("//").nth(1).unwrap_or(&url).chars().take(34).collect();
        j.push(Job { label, percent: 0.0, done: false, error: None, cancelled: false, pid: 0 });
        j.len() - 1
    };
    std::thread::spawn(move || {
        let mut c = Command::new(ytdlp());
        c.args(["--newline", "--progress", "--no-playlist", "--no-mtime", "--js-runtimes", "node", "--encoding", "utf-8"])
            .arg("-P").arg(folder())
            .args(["-o", "%(title).80B.%(ext)s"]);
        if format != "mp4" {
            c.args(["-x", "--audio-format", format, "--audio-quality", "0"]);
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
        running(&jobs, index, child.id());
        let mut files = Vec::new();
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
                    files.push(PathBuf::from(name.trim()));
                    if let Some(n) = Path::new(name.trim()).file_name() {
                        jobs.lock().unwrap()[index].label = n.to_string_lossy().into_owned();
                    }
                }
            }
        }
        let ok = child.wait().map(|s| s.success()).unwrap_or(false);
        let log = errors.join().unwrap_or_default();
        if stopped(&jobs, index) {
            remove_partial(&files);
        } else if ok {
            let mut j = jobs.lock().unwrap();
            j[index].percent = 100.0;
            j[index].done = true;
        } else {
            let last = log.lines().rev().find(|l| l.starts_with("ERROR")).unwrap_or("Lien non pris en charge");
            fail(last.chars().take(120).collect());
        }
    })
}

fn job(label: String, jobs: &Jobs) -> usize {
    let mut j = jobs.lock().unwrap();
    j.push(Job { label, percent: 0.0, done: false, error: None, cancelled: false, pid: 0 });
    j.len() - 1
}

/// Un nom libre dans l'étagère : on n'écrase jamais un fichier.
fn free(stem: &str, ext: &str) -> PathBuf {
    let mut p = folder().join(format!("{stem}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = folder().join(format!("{stem} ({n}).{ext}"));
        n += 1;
    }
    p
}

fn finish(jobs: &Jobs, index: usize, error: Option<String>) {
    let mut j = jobs.lock().unwrap();
    j[index].percent = 100.0;
    j[index].error = error;
    j[index].done = true;
}

fn seconds(t: &str) -> Option<f32> {
    let mut v = t.trim().split(':').map(|x| x.parse::<f32>().ok());
    Some(v.next()?? * 3600.0 + v.next()?? * 60.0 + v.next()??)
}

/// Convertit un fichier déposé avec ffmpeg ; le résultat arrive dans l'étagère.
pub fn convert(source: PathBuf, format: &'static str, jobs: Jobs) {
    let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = source.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let index = job(format!("{name} → {}", format.to_uppercase()), &jobs);
    std::thread::spawn(move || {
        let out = free(&stem, format);
        let mut c = Command::new("ffmpeg.exe");
        c.args(["-hide_banner", "-nostdin", "-n", "-progress", "pipe:2", "-i"]).arg(&source);
        c.args(match format {
            "mp3" => &["-vn", "-q:a", "0"][..],
            "wav" => &["-vn"],
            "mp4" => &["-c:v", "libx264", "-crf", "20", "-pix_fmt", "yuv420p", "-vf", "scale=trunc(iw/2)*2:trunc(ih/2)*2", "-c:a", "aac"],
            "gif" => &["-vf", "fps=15,scale='min(640,iw)':-1:flags=lanczos"],
            _ => &["-frames:v", "1", "-update", "1"],
        });
        c.arg(&out).stdout(Stdio::null()).stderr(Stdio::piped()).creation_flags(0x0800_0000);
        let Ok(mut child) = c.spawn() else { return finish(&jobs, index, Some("ffmpeg introuvable".into())) };
        running(&jobs, index, child.id());
        let mut total = 0.0;
        for line in BufReader::new(child.stderr.take().unwrap()).split(b'\n').map_while(Result::ok) {
            let line = String::from_utf8_lossy(&line);
            if let Some(d) = line.trim().strip_prefix("Duration:") {
                total = d.split(',').next().and_then(seconds).unwrap_or(0.0);
            } else if let Some(at) = line.strip_prefix("out_time=").and_then(seconds) {
                if total > 0.0 {
                    jobs.lock().unwrap()[index].percent = (at / total * 100.0).min(99.0);
                }
            }
        }
        let ok = child.wait().is_ok_and(|s| s.success()) && out.exists();
        if stopped(&jobs, index) {
            let _ = std::fs::remove_file(&out); // nom libre choisi au départ : c'est bien le nôtre
            return;
        }
        finish(&jobs, index, (!ok).then(|| "Conversion impossible pour ce fichier".to_string()));
    });
}

/// La limite d'envoi de Discord sans abonnement.
const DISCORD: u64 = 10 * 1024 * 1024;

/// Débit d'image (kbit/s) et hauteur maximale pour tenir sous la limite ; rien si c'est trop long.
fn budget(seconds: f32) -> Option<(u32, u32)> {
    let video = (DISCORD as f32 * 0.93 * 8.0 / 1000.0 / seconds.max(1.0) - 96.0).min(12_000.0) as u32;
    let height = match video {
        0..=59 => return None,
        60..=599 => 480,
        600..=1999 => 720,
        _ => 1080,
    };
    Some((video, height))
}

/// Réduit une vidéo jusqu'à ce que Discord l'accepte.
pub fn shrink(source: PathBuf, jobs: Jobs) {
    let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = source.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let index = job(format!("{name} → Discord"), &jobs);
    std::thread::spawn(move || {
        if std::fs::metadata(&source).is_ok_and(|m| m.len() <= DISCORD) {
            return finish(&jobs, index, Some("Elle passe déjà sur Discord (moins de 10 Mo)".into()));
        }
        let ffmpeg = || {
            let mut c = Command::new(crate::tools::find("ffmpeg.exe").unwrap_or_else(|| "ffmpeg.exe".into()));
            c.args(["-hide_banner", "-nostdin"]).stdout(Stdio::null()).stderr(Stdio::piped()).creation_flags(0x0800_0000);
            c
        };
        let Ok(probe) = ffmpeg().arg("-i").arg(&source).output() else { return finish(&jobs, index, Some("ffmpeg introuvable".into())) };
        let total = String::from_utf8_lossy(&probe.stderr).lines().find_map(|l| l.trim().strip_prefix("Duration:").and_then(|d| d.split(',').next()).and_then(seconds)).unwrap_or(0.0);
        let Some((mut rate, height)) = budget(total).filter(|_| total > 0.0) else { return finish(&jobs, index, Some("Vidéo illisible ou trop longue pour tenir en 10 Mo".into())) };
        let out = free(&format!("{stem} Discord"), "mp4");
        // Deux essais : l'encodeur dépasse parfois un peu la cible.
        for _ in 0..2 {
            let mut c = ffmpeg();
            c.args(["-y", "-progress", "pipe:2", "-i"]).arg(&source);
            c.args(["-c:v", "libx264", "-preset", "fast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "96k", "-movflags", "+faststart"]);
            c.args(["-b:v", &format!("{rate}k"), "-maxrate", &format!("{rate}k"), "-bufsize", &format!("{}k", rate * 2)]);
            c.args(["-vf", &format!("scale=-2:'min({height},trunc(ih/2)*2)'")]).arg(&out);
            let Ok(mut child) = c.spawn() else { return finish(&jobs, index, Some("ffmpeg introuvable".into())) };
            running(&jobs, index, child.id());
            for line in BufReader::new(child.stderr.take().unwrap()).split(b'\n').map_while(Result::ok) {
                if let Some(at) = String::from_utf8_lossy(&line).strip_prefix("out_time=").and_then(seconds) {
                    jobs.lock().unwrap()[index].percent = (at / total * 100.0).min(99.0);
                }
            }
            let ok = child.wait().is_ok_and(|s| s.success());
            if stopped(&jobs, index) {
                let _ = std::fs::remove_file(&out);
                return;
            }
            match std::fs::metadata(&out) {
                Ok(m) if ok && m.len() <= DISCORD => return finish(&jobs, index, None),
                Ok(_) if ok => rate = rate * 8 / 10,
                _ => break,
            }
        }
        let _ = std::fs::remove_file(&out);
        finish(&jobs, index, Some("Impossible de la réduire assez".into()));
    });
}

#[cfg(test)]
mod essais {
    use super::*;

    #[test]
    fn budget_discord() {
        assert_eq!(budget(10.0).map(|b| b.1), Some(1080));
        assert_eq!(budget(60.0).map(|b| b.1), Some(720));
        assert_eq!(budget(300.0).map(|b| b.1), Some(480));
        assert_eq!(budget(3600.0), None);
    }

    /// Une vraie vidéo de plus de 10 Mo : `VIDEO=… cargo test … vraie_video -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn vraie_video() {
        let jobs: Jobs = Default::default();
        shrink(std::env::var("VIDEO").unwrap().into(), jobs.clone());
        while !jobs.lock().unwrap()[0].done {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        assert_eq!(jobs.lock().unwrap()[0].error, None);
        for file in recent(1) {
            println!("{} : {} octets", file.display(), std::fs::metadata(&file).unwrap().len());
        }
    }
}

/// Enlève le fond d'une image (sansfond.py à côté du programme, tout reste sur le PC).
/// Charge le modèle de détourage d'avance : la première image passe plus vite.
pub fn warm() {
    let script = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("sansfond.py"))).unwrap_or_default();
    let _ = Command::new("python.exe").arg(script).arg("--prechauffe").creation_flags(0x0800_0000).spawn();
}

pub fn cut_out(source: PathBuf, jobs: Jobs) {
    let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = source.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let index = job(format!("{name} : sans fond"), &jobs);
    std::thread::spawn(move || {
        // Une image à la fois : le modèle prend beaucoup de mémoire.
        static ONE: Mutex<()> = Mutex::new(());
        let _turn = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let script = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("sansfond.py"))).unwrap_or_default();
        let out = free(&format!("{stem} sans fond"), "png");
        if stopped(&jobs, index) {
            return; // annulé pendant qu'il attendait son tour
        }
        let run = Command::new("python.exe").arg(script).arg(&source).arg(&out).creation_flags(0x0800_0000).spawn().and_then(|mut child| {
            running(&jobs, index, child.id());
            child.wait()
        });
        if stopped(&jobs, index) {
            let _ = std::fs::remove_file(&out);
            return;
        }
        let error = match run {
            Ok(s) if s.success() => None,
            Ok(s) if s.code() == Some(3) => Some("Le détourage n'est pas encore installé".into()),
            Ok(_) => Some("Impossible de détourer cette image".into()),
            Err(_) => Some("Python introuvable".into()),
        };
        finish(&jobs, index, error);
    });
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

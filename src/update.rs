//! Mise à jour automatique. Rien ne se passe tant qu'il n'y a pas, à côté du programme,
//! un fichier update.txt qui contient l'adresse https du fichier de version.
//! Ce fichier de version tient en une ligne : numéro;adresse https de l'exe;empreinte SHA-256.
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

const HIDDEN: u32 = 0x0800_0000;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Vrai quand une nouvelle version vient d'être mise en place : il faut redémarrer.
pub static READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn newer(remote: &str) -> bool {
    let parts = |v: &str| v.split('.').map(|n| n.trim().parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
    parts(remote) > parts(VERSION)
}

fn curl(args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("curl.exe").args(["-fsSL", "--proto", "=https", "--max-time", "120"]).args(args).creation_flags(HIDDEN).output().ok()?;
    out.status.success().then_some(out.stdout)
}

fn sha256(file: &Path) -> Option<String> {
    let out = Command::new("certutil.exe").arg("-hashfile").arg(file).arg("SHA256").creation_flags(HIDDEN).output().ok()?;
    String::from_utf8_lossy(&out.stdout).lines().map(|l| l.replace(' ', "")).find(|l| l.len() == 64 && l.chars().all(|c| c.is_ascii_hexdigit()))
}

fn check(exe: &Path) -> Option<()> {
    let dir = exe.parent()?;
    let source = std::fs::read_to_string(dir.join("update.txt")).ok()?;
    let manifest = String::from_utf8(curl(&["--url", source.trim()])?).ok()?;
    let mut fields = manifest.trim().split(';');
    let (version, url, hash) = (fields.next()?, fields.next()?, fields.next()?);
    // Une adresse qui n'est pas en https pourrait être lue par curl comme une option.
    if !newer(version) || !url.starts_with("https://") {
        return None;
    }
    let fresh = exe.with_extension("new");
    curl(&["-o", fresh.to_str()?, "--url", url])?;
    if !sha256(&fresh)?.eq_ignore_ascii_case(hash.trim()) {
        let _ = std::fs::remove_file(&fresh);
        return None;
    }
    let old = exe.with_extension("old");
    let _ = std::fs::remove_file(&old);
    // Windows laisse renommer un programme en cours : on le pousse de côté.
    std::fs::rename(exe, &old).ok()?;
    if std::fs::rename(&fresh, exe).is_err() {
        let _ = std::fs::rename(&old, exe);
        return None;
    }
    READY.store(true, std::sync::atomic::Ordering::SeqCst);
    Some(())
}

/// Vérifie au lancement puis toutes les six heures.
pub fn watch() {
    let Ok(exe) = std::env::current_exe() else { return };
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(20));
        if check(&exe).is_some() {
            return;
        }
        std::thread::sleep(Duration::from_secs(6 * 3600));
    });
}

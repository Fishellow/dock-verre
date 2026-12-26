//! Mise à jour automatique depuis les « releases » du dépôt GitHub.
//! Le fichier de version tient en une ligne : numéro;adresse https de l'exe;empreinte SHA-256;signature.
//! La signature (Ed25519) porte sur les trois premiers champs ; sans elle rien n'est installé.
//! Pour couper les mises à jour : un fichier update.txt contenant « non » à côté du programme.
use ed25519_dalek::{Signature, VerifyingKey};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

const HIDDEN: u32 = 0x0800_0000;
const SOURCE: &str = "https://github.com/Fishellow/dock-verre/releases/latest/download/installateur.txt";
/// Partie publique de la clé de signature.
const KEY: &str = "2febcab28726f4043e3255513ca4e8953884854ad2f3ce8bf9a105a322ca20b1";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Vrai quand une nouvelle version vient d'être mise en place : il faut redémarrer.
pub static READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn newer(remote: &str) -> bool {
    let parts = |v: &str| v.split('.').map(|n| n.trim().parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
    parts(remote) > parts(VERSION)
}

fn bytes<const N: usize>(hex: &str) -> Option<[u8; N]> {
    if hex.len() != N * 2 || !hex.is_ascii() {
        return None;
    }
    let mut out = [0u8; N];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// Rend (version, adresse, empreinte) seulement si la signature est la bonne.
fn verified<'a>(manifest: &'a str, key: &str) -> Option<(&'a str, &'a str, &'a str)> {
    let (body, signature) = manifest.trim().rsplit_once(';')?;
    let key = VerifyingKey::from_bytes(&bytes::<32>(key)?).ok()?;
    key.verify_strict(body.as_bytes(), &Signature::from_bytes(&bytes::<64>(signature)?)).ok()?;
    let mut fields = body.split(';');
    Some((fields.next()?, fields.next()?, fields.next()?))
}

fn curl(args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("curl.exe").args(["-fsSL", "--proto", "=https", "--max-time", "120"]).args(args).creation_flags(HIDDEN).output().ok()?;
    out.status.success().then_some(out.stdout)
}

fn sha256(file: &Path) -> Option<String> {
    let out = Command::new("certutil.exe").arg("-hashfile").arg(file).arg("SHA256").creation_flags(HIDDEN).output().ok()?;
    String::from_utf8_lossy(&out.stdout).lines().map(|l| l.replace(' ', "")).find(|l| l.len() == 64 && l.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Seule la version installée se met à jour (pas une copie compilée à la main).
fn installed(dir: &Path) -> bool {
    std::env::var("LOCALAPPDATA").is_ok_and(|l| dir == Path::new(&l).join("Programs\\dock-verre"))
}

/// Télécharge le nouvel installateur signé et le lance sans questions : tous les programmes suivent.
fn check(exe: &Path) -> Option<()> {
    let dir = exe.parent()?;
    if !installed(dir) || std::fs::read_to_string(dir.join("update.txt")).is_ok_and(|s| s.trim() == "non") {
        return None;
    }
    let manifest = String::from_utf8(curl(&["--url", SOURCE])?).ok()?;
    let (version, url, hash) = verified(&manifest, KEY)?;
    // Une adresse qui n'est pas en https pourrait être lue par curl comme une option.
    if !newer(version) || !url.starts_with("https://") {
        return None;
    }
    let fresh = dir.join("mise-a-jour.exe");
    curl(&["-o", fresh.to_str()?, "--url", url])?;
    if !sha256(&fresh)?.eq_ignore_ascii_case(hash.trim()) {
        let _ = std::fs::remove_file(&fresh);
        return None;
    }
    Command::new(fresh).arg("--maj").creation_flags(HIDDEN).spawn().ok()?;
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

#[cfg(test)]
mod tests {
    use super::verified;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn seule_une_version_signee_passe() {
        let secret = SigningKey::from_bytes(&[7; 32]);
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let key = hex(secret.verifying_key().as_bytes());
        let body = "0.2.0;https://exemple.test/dock-verre.exe;abc";
        let good = format!("{body};{}", hex(&secret.sign(body.as_bytes()).to_bytes()));
        assert_eq!(verified(&good, &key), Some(("0.2.0", "https://exemple.test/dock-verre.exe", "abc")));
        assert_eq!(verified(&good.replace("exemple", "voleur"), &key), None);
        assert_eq!(verified(&good.replace("0.2.0", "9.0.0"), &key), None);
        assert_eq!(verified(body, &key), None);
        assert_eq!(verified(&good, super::KEY), None);
    }
}

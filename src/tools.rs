//! Les outils dont la barre a besoin : sont-ils là, et comment les installer (depuis leur source officielle).
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

fn var(v: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(v).unwrap_or_default())
}

/// Un programme à côté de la barre, là où winget et scoop le rangent, ou dans le PATH.
pub fn find(exe: &str) -> Option<PathBuf> {
    let near = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(exe)));
    let known = [var("LOCALAPPDATA").join("Microsoft\\WinGet\\Links").join(exe), var("USERPROFILE").join("scoop\\shims").join(exe)];
    let path = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).map(|d| d.join(exe)).collect::<Vec<_>>()).unwrap_or_default();
    near.into_iter().chain(known).chain(path).find(|p| p.is_file())
}

fn mpv() -> bool {
    find("mpv.exe").is_some()
        || [var("ProgramFiles").join("MPV Player\\mpv.exe"), var("ProgramFiles").join("mpv\\mpv.exe"), var("LOCALAPPDATA").join("Programs\\mpv\\mpv.exe"), var("USERPROFILE").join("Desktop\\claude code\\mpv\\app\\mpv.exe")]
            .iter()
            .any(|p| p.is_file())
}

fn everything() -> bool {
    [var("ProgramFiles"), var("ProgramFiles(x86)")].iter().any(|d| d.join("Everything\\Everything.exe").is_file())
}

fn rustyfiles() -> bool {
    [var("LOCALAPPDATA").join("Programs\\rustyfiles"), var("LOCALAPPDATA").join("rustyfiles"), var("USERPROFILE").join("Desktop\\claude code\\rustyfiles\\app")]
        .iter()
        .any(|d| d.join("rustyfiles.exe").is_file() || d.join("current\\rustyfiles.exe").is_file())
}

/// Le détourage : la bibliothèque rembg dans un Python installé.
fn cut_out() -> bool {
    [var("LOCALAPPDATA").join("Programs\\Python"), var("LOCALAPPDATA").join("Python"), var("APPDATA").join("Python")]
        .iter()
        .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten())
        .any(|v| v.path().join("Lib\\site-packages\\rembg").is_dir() || v.path().join("site-packages\\rembg").is_dir())
}

/// (nom, à quoi il sert)
pub const LIST: [(&str, &str); 6] = [
    ("Rusty Files", "L'explorateur de fichiers (bouton loupe)"),
    ("mpv", "Le fond d'écran animé"),
    ("Everything", "La recherche du menu Démarrer"),
    ("yt-dlp", "Télécharger un lien"),
    ("FFmpeg", "Convertir les vidéos et les sons"),
    ("Détourage", "« Sans fond » (Python, environ 1 Go)"),
];

pub fn installed(n: usize) -> bool {
    match n {
        0 => rustyfiles(),
        1 => mpv(),
        2 => everything() && find("es.exe").is_some(),
        3 => find("yt-dlp.exe").is_some(),
        4 => find("ffmpeg.exe").is_some(),
        _ => cut_out(),
    }
}

fn winget(id: &str) -> String {
    format!("winget install -e --id {id} --accept-source-agreements --accept-package-agreements")
}

/// Rusty Files en version portable, d'une version précise : le fichier n'est gardé que si son empreinte est la bonne.
/// (Jamais le « Setup.exe » : l'antivirus de Windows l'a signalé.)
const RUSTYFILES: &str = r#"$ErrorActionPreference='Stop'
$url='https://github.com/gelenmedya/rustyfiles/releases/download/v1.3.4/rustyfiles-win-Portable.zip'
$zip=Join-Path $env:TEMP 'rustyfiles-portable.zip'
$dest=Join-Path $env:LOCALAPPDATA 'Programs\rustyfiles'
Write-Host 'Telechargement de Rusty Files (43 Mo)...'
Invoke-WebRequest -UseBasicParsing $url -OutFile $zip
if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne 'DF9E23EC6139BCE9F3D00A5C3EC3BB52BEB0B404459F56F264F1D1EA6EA5076E') { Remove-Item $zip; throw 'Fichier different de celui attendu : rien n''a ete installe.' }
Expand-Archive $zip $dest -Force
Remove-Item $zip
$l=(New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\rustyfiles.lnk'))
$l.TargetPath=Join-Path $dest 'rustyfiles.exe'
$l.Save()
Start-Process (Join-Path $dest 'rustyfiles.exe')
Write-Host 'Rusty Files est installe.'"#;

/// La commande PowerShell qui installe l'outil n.
fn script(n: usize) -> String {
    match n {
        0 => RUSTYFILES.to_string(),
        1 => winget("shinchiro.mpv"),
        2 => format!("{}; {}", winget("voidtools.Everything"), winget("voidtools.Everything.Cli")),
        3 => winget("yt-dlp.yt-dlp"),
        4 => winget("Gyan.FFmpeg"),
        _ => format!("{}; & \"$env:LOCALAPPDATA\\Programs\\Python\\Python312\\python.exe\" -m pip install \"rembg[cpu]\"", winget("Python.Python.3.12")),
    }
}

/// Ouvre une fenêtre où l'on voit l'installation avancer.
pub fn install(n: usize) {
    let all = format!(
        "try {{ {} }} catch {{ Write-Host $_ -ForegroundColor Red }}; Write-Host ''; Read-Host 'Termine. Appuie sur Entree pour fermer (puis relance la barre si besoin)'",
        script(n)
    );
    // script passé encodé : pas de souci de guillemets
    let utf16: Vec<u8> = all.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
    let _ = Command::new("powershell.exe").args(["-NoProfile", "-EncodedCommand", &base64(&utf16)]).creation_flags(0x0000_0010).spawn();
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

const RUN: &str = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run";

/// Lancement à l'ouverture de session : la clé « Run » de l'utilisateur.
pub fn starts(name: &str) -> bool {
    Command::new("reg.exe").args(["query", RUN, "/v", name]).creation_flags(0x0800_0000).output().is_ok_and(|o| o.status.success())
}

pub fn set_starts(name: &str, exe: &str, on: bool) {
    let path = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| format!("\"{}\"", d.join(exe).display()))).unwrap_or_default();
    let mut c = Command::new("reg.exe");
    if on {
        c.args(["add", RUN, "/v", name, "/t", "REG_SZ", "/d", &path, "/f"]);
    } else {
        c.args(["delete", RUN, "/v", name, "/f"]);
    }
    let _ = c.creation_flags(0x0800_0000).status();
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_des_exemples_connus() {
        assert_eq!(super::base64(b"Man"), "TWFu");
        assert_eq!(super::base64(b"Ma"), "TWE=");
        assert_eq!(super::base64(b"M"), "TQ==");
    }
}

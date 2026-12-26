#![windows_subsystem = "windows"]
//! Installateur en un double-clic : range les programmes, cache la barre Windows, et sait tout remettre.
//! --maj : mise à jour sans questions. --desinstaller. --dossier=X : essai, copie les fichiers et rien d'autre.
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{WaitForSingleObject, INFINITE};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::*;

const FICHIERS: &[(&str, &[u8])] = &[
    ("dock-verre.exe", include_bytes!("../../publication/dock-verre.exe")),
    ("widgets.exe", include_bytes!("../../publication/widgets.exe")),
    ("fond.exe", include_bytes!("../../publication/fond.exe")),
    ("courrier.exe", include_bytes!("../../publication/courrier.exe")),
    ("sansfond.py", include_bytes!("../../sansfond.py")),
    ("LICENCES-TIERCES.txt", include_bytes!("../../LICENCES-TIERCES.txt")),
];
const CACHE: u32 = 0x0800_0000;
const DESINSTALLER: &str = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\dock-verre";
const RUN: &str = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn dire(texte: &str, boutons: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe { MessageBoxW(HWND::default(), PCWSTR(wide(texte).as_ptr()), w!("dock-verre"), boutons | MB_SETFOREGROUND) }
}

fn lancer(programme: &str, args: &[&str]) -> bool {
    Command::new(programme).args(args).creation_flags(CACHE).status().is_ok_and(|s| s.success())
}

/// Lance PowerShell en administrateur (Windows demande l'accord) et attend la fin.
fn admin(script: &str) {
    let params = wide(&format!("-NoProfile -WindowStyle Hidden -Command \"{script}\""));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: w!("powershell.exe"),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        if ShellExecuteExW(&mut info).is_ok() && !info.hProcess.is_invalid() {
            WaitForSingleObject(info.hProcess, INFINITE);
            let _ = CloseHandle(info.hProcess);
        }
    }
}

fn simple(s: &str) -> String {
    s.replace('\'', "''")
}

/// Ferme les programmes lancés depuis ce dossier, et seulement ceux-là.
fn arreter(dossier: &Path) {
    unsafe {
        if let Ok(barre) = FindWindowW(w!("DockVerre"), w!("Dock")) {
            let _ = PostMessageW(barre, WM_CLOSE, WPARAM(0), LPARAM(0));
            std::thread::sleep(Duration::from_secs(2));
        }
    }
    let moi = std::process::id();
    let script = format!("Get-Process | Where-Object {{ $_.Id -ne {moi} -and $_.Path -like '{}\\*' }} | Stop-Process -Force", simple(&dossier.display().to_string()));
    lancer("powershell.exe", &["-NoProfile", "-Command", &script]);
    std::thread::sleep(Duration::from_secs(1));
}

fn copier(dossier: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dossier)?;
    for (nom, contenu) in FICHIERS {
        let chemin = dossier.join(nom);
        let mut essais = 0;
        while let Err(e) = std::fs::write(&chemin, contenu) {
            essais += 1;
            if essais > 20 {
                return Err(e);
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }
    let ici = std::env::current_exe()?;
    let copie = dossier.join("desinstaller.exe");
    if ici != copie {
        std::fs::copy(ici, copie)?;
    }
    Ok(())
}

fn raccourci() -> PathBuf {
    PathBuf::from(std::env::var("APPDATA").unwrap_or_default()).join("Microsoft\\Windows\\Start Menu\\Programs\\dock-verre.lnk")
}

fn inscrire(dossier: &Path) {
    let dock = dossier.join("dock-verre.exe").display().to_string();
    let widgets = dossier.join("widgets.exe").display().to_string();
    let retirer = format!("\"{}\" --desinstaller", dossier.join("desinstaller.exe").display());
    let taille = (FICHIERS.iter().map(|f| f.1.len()).sum::<usize>() * 2 / 1024).to_string();
    for (nom, valeur) in [
        ("DisplayName", "dock-verre"), ("DisplayVersion", env!("CARGO_PKG_VERSION")), ("Publisher", "Fishellow"),
        ("DisplayIcon", &dock), ("InstallLocation", &dossier.display().to_string()), ("UninstallString", &retirer),
    ] {
        lancer("reg.exe", &["add", DESINSTALLER, "/v", nom, "/t", "REG_SZ", "/d", valeur, "/f"]);
    }
    for (nom, valeur) in [("NoModify", "1"), ("NoRepair", "1"), ("EstimatedSize", taille.as_str())] {
        lancer("reg.exe", &["add", DESINSTALLER, "/v", nom, "/t", "REG_DWORD", "/d", valeur, "/f"]);
    }
    lancer("reg.exe", &["add", RUN, "/v", "DockVerre", "/t", "REG_SZ", "/d", &format!("\"{dock}\""), "/f"]);
    lancer("reg.exe", &["add", RUN, "/v", "WidgetsVerre", "/t", "REG_SZ", "/d", &format!("\"{widgets}\""), "/f"]);
    let script = format!("$l=(New-Object -ComObject WScript.Shell).CreateShortcut('{}'); $l.TargetPath='{}'; $l.Save()", simple(&raccourci().display().to_string()), simple(&dock));
    lancer("powershell.exe", &["-NoProfile", "-Command", &script]);
}

/// La tâche d'ouverture de session démarre la barre avant les autres programmes (accord administrateur, une fois).
fn tache(dossier: &Path) {
    let qui = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").unwrap_or_default());
    let exe = simple(&dossier.join("dock-verre.exe").display().to_string());
    let qui = simple(&qui);
    admin(&format!(
        "Register-ScheduledTask -TaskName 'dock-verre' -Force -Action (New-ScheduledTaskAction -Execute '{exe}' -Argument '--tache') \
         -Trigger (New-ScheduledTaskTrigger -AtLogOn -User '{qui}') -Principal (New-ScheduledTaskPrincipal -UserId '{qui}' -LogonType Interactive -RunLevel Limited) \
         -Settings (New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit 0 -Priority 4)"
    ));
}

fn outils() {
    let oui = dire(
        "Installer aussi les outils gratuits pour le fond animé, les téléchargements et le convertisseur ?\n\n(mpv, yt-dlp et FFmpeg, avec l'installateur de Windows)",
        MB_YESNO | MB_ICONQUESTION,
    );
    if oui == IDYES {
        // fenêtre visible : on voit la progression
        let _ = Command::new("cmd.exe")
            .args(["/c", "for %p in (shinchiro.mpv yt-dlp.yt-dlp Gyan.FFmpeg) do winget install -e --id %p --accept-source-agreements --accept-package-agreements"])
            .status();
    }
}

fn installer(dossier: &Path, maj: bool) {
    if !maj
        && dire(
            "Installer dock-verre ?\n\n• La barre Windows est remplacée par la barre en verre.\n• Des widgets apparaissent sur le bureau ; les icônes sont rangées dans le widget Bureau (clic droit sur un widget pour les remettre).\n• Windows demandera une autorisation administrateur pour démarrer plus vite.\n\nTout se retire dans Paramètres > Applications.",
            MB_OKCANCEL | MB_ICONINFORMATION,
        ) != IDOK
    {
        return;
    }
    arreter(dossier);
    if let Err(e) = copier(dossier) {
        dire(&format!("L'installation a échoué : {e}"), MB_OK | MB_ICONERROR);
        return;
    }
    inscrire(dossier);
    if !maj {
        tache(dossier);
        outils();
    }
    let _ = Command::new(dossier.join("dock-verre.exe")).current_dir(dossier).spawn();
    let _ = Command::new(dossier.join("widgets.exe")).current_dir(dossier).spawn();
    if dossier.join("fond.txt").exists() {
        let _ = Command::new(dossier.join("fond.exe")).current_dir(dossier).spawn();
    }
    if !maj {
        dire("C'est installé.\n\nRéglages : clic droit sur la barre.", MB_OK | MB_ICONINFORMATION);
    }
}

fn desinstaller(dossier: &Path) {
    if dire("Désinstaller dock-verre ?\n\nLa barre Windows revient. Les réglages et les notes des widgets sont supprimés.", MB_OKCANCEL | MB_ICONQUESTION) != IDOK {
        return;
    }
    arreter(dossier);
    let _ = Command::new(dossier.join("dock-verre.exe")).arg("--restore").creation_flags(CACHE).status();
    let _ = Command::new(dossier.join("widgets.exe")).arg("--retirer").creation_flags(CACHE).status();
    for nom in ["DockVerre", "WidgetsVerre", "FondVerre"] {
        lancer("reg.exe", &["delete", RUN, "/v", nom, "/f"]);
    }
    if lancer("schtasks.exe", &["/query", "/tn", "dock-verre"]) {
        admin("Unregister-ScheduledTask -TaskName 'dock-verre' -Confirm:$false");
    }
    lancer("reg.exe", &["delete", DESINSTALLER, "/f"]);
    let _ = std::fs::remove_file(raccourci());
    dire("dock-verre est désinstallé.", MB_OK | MB_ICONINFORMATION);
    // le dossier contient ce programme : il est effacé juste après sa fermeture
    let _ = Command::new("cmd.exe")
        .raw_arg(format!("/c ping -n 3 127.0.0.1 >nul & rmdir /s /q \"{}\"", dossier.display()))
        .current_dir(std::env::temp_dir())
        .creation_flags(CACHE)
        .spawn();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(essai) = args.iter().find_map(|a| a.strip_prefix("--dossier=")) {
        std::process::exit(i32::from(copier(Path::new(essai)).is_err()));
    }
    let Ok(local) = std::env::var("LOCALAPPDATA") else { return };
    let dossier = Path::new(&local).join("Programs\\dock-verre");
    if args.iter().any(|a| a == "--desinstaller") {
        desinstaller(&dossier);
    } else {
        installer(&dossier, args.iter().any(|a| a == "--maj"));
    }
}

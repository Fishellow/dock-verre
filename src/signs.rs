//! Ce que la barre signale : une appli qui t'appelle, le micro ou la caméra en service,
//! une capture d'écran toute fraîche.

use crate::gfx::wide;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::Mutex;
use std::time::SystemTime;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::{FOLDERID_Screenshots, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Les fenêtres qui clignotent (ce que l'ancienne barre montrait en orange).
static FLASHING: Mutex<Vec<isize>> = Mutex::new(Vec::new());
/// Une fenêtre vient de se mettre à clignoter.
pub static CALLED: AtomicBool = AtomicBool::new(false);
static HOOK: AtomicU32 = AtomicU32::new(0);

/// Demande à Windows de prévenir cette fenêtre.
pub unsafe fn listen(hwnd: HWND) {
    let name = wide("SHELLHOOK");
    HOOK.store(RegisterWindowMessageW(PCWSTR(name.as_ptr())), SeqCst);
    let _ = RegisterShellHookWindow(hwnd);
}

/// Vrai si ce message venait de l'écoute.
pub fn message(msg: u32, what: usize, window: isize) -> bool {
    if msg == 0 || msg != HOOK.load(SeqCst) {
        return false;
    }
    let mut list = FLASHING.lock().unwrap();
    match what {
        // clignote
        0x8006 => {
            if !list.contains(&window) {
                list.push(window);
                CALLED.store(true, SeqCst);
            }
        }
        // fermée, ou passée devant : on a répondu
        2 | 4 | 0x8004 => list.retain(|&w| w != window),
        _ => {}
    }
    true
}

pub unsafe fn calling() -> Vec<HWND> {
    let front = GetForegroundWindow();
    let mut list = FLASHING.lock().unwrap();
    list.retain(|&w| w != front.0 as isize && IsWindow(HWND(w as *mut _)).as_bool());
    list.iter().map(|&w| HWND(w as *mut _)).collect()
}

#[derive(Default, Clone, PartialEq)]
pub struct Watched {
    pub mic: Option<String>,
    pub camera: Option<String>,
}

/// Windows note pour chaque appli quand elle a commencé et fini d'utiliser le micro ou la caméra :
/// une fin à zéro, c'est « en train de ».
unsafe fn in_use(path: &str) -> Option<String> {
    let mut key = HKEY::default();
    let at = wide(path);
    if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(at.as_ptr()), 0, KEY_READ, &mut key).is_err() {
        return None;
    }
    let mut found = None;
    for i in 0.. {
        let mut name = [0u16; 520];
        let mut len = name.len() as u32;
        if RegEnumKeyExW(key, i, PWSTR(name.as_mut_ptr()), &mut len, None, PWSTR::null(), None, None).is_err() {
            break;
        }
        let name = String::from_utf16_lossy(&name[..len as usize]);
        if name == "NonPackaged" {
            found = in_use(&format!("{path}\\{name}"));
        } else {
            let (sub, value) = (wide(&name), wide("LastUsedTimeStop"));
            let mut stop = 1u64;
            let mut size = 8u32;
            if RegGetValueW(key, PCWSTR(sub.as_ptr()), PCWSTR(value.as_ptr()), RRF_RT_REG_QWORD, None, Some(&mut stop as *mut u64 as *mut _), Some(&mut size)).is_ok() && stop == 0 {
                found = Some(short(&name));
            }
        }
        if found.is_some() {
            break;
        }
    }
    let _ = RegCloseKey(key);
    found
}

/// « C:#Program Files#Discord#Discord.exe » ou « Microsoft.WindowsCamera_8wekyb3d8bbwe » → un nom lisible.
fn short(key: &str) -> String {
    let last = key.rsplit('#').next().unwrap_or(key);
    let last = last.split('_').next().unwrap_or(last);
    let cut = if last.to_lowercase().ends_with(".exe") { &last[..last.len() - 4] } else { last.rsplit('.').next().unwrap_or(last) };
    cut.to_string()
}

pub unsafe fn watched() -> Watched {
    const STORE: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore";
    Watched { mic: in_use(&format!("{STORE}\\microphone")), camera: in_use(&format!("{STORE}\\webcam")) }
}

/// Guette le dossier des captures d'écran de Windows.
pub struct Shots {
    folder: PathBuf,
    changed: SystemTime,
    since: SystemTime,
}

impl Shots {
    pub unsafe fn new() -> Shots {
        let folder = SHGetKnownFolderPath(&FOLDERID_Screenshots, KF_FLAG_DEFAULT, None)
            .map(|p| {
                let s = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as *const _));
                PathBuf::from(s)
            })
            .unwrap_or_default();
        Shots { folder, changed: SystemTime::now(), since: SystemTime::now() }
    }

    /// La capture arrivée depuis la dernière fois, s'il y en a une.
    pub fn fresh(&mut self) -> Option<PathBuf> {
        let changed = std::fs::metadata(&self.folder).and_then(|m| m.modified()).ok()?;
        if changed == self.changed {
            return None;
        }
        let newest = std::fs::read_dir(&self.folder)
            .ok()?
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("png") || x.eq_ignore_ascii_case("jpg")))
            .filter_map(|e| {
                let m = e.metadata().ok()?;
                // Une image encore vide est en train de s'écrire : on repassera.
                (m.len() > 0).then_some((m.created().ok()?, e.path()))
            })
            .max();
        match newest {
            Some((made, path)) if made > self.since => {
                self.since = made;
                self.changed = changed;
                Some(path)
            }
            _ => {
                // Rien de neuf (ou pas encore fini) : on ne retient le changement qu'après un instant.
                if changed.elapsed().is_ok_and(|d| d.as_secs() > 5) {
                    self.changed = changed;
                }
                None
            }
        }
    }
}

#[cfg(test)]
mod essais {
    use super::*;

    #[test]
    fn une_capture_neuve_est_reperee_une_seule_fois() {
        let folder = std::env::temp_dir().join(format!("dock-verre-captures-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("vieille.png"), b"x").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let mut shots = Shots { folder: folder.clone(), changed: SystemTime::UNIX_EPOCH, since: SystemTime::now() };
        assert_eq!(shots.fresh(), None);
        std::thread::sleep(std::time::Duration::from_millis(50));
        // d'abord vide (en train de s'écrire), puis complète
        std::fs::write(folder.join("neuve.png"), b"").unwrap();
        assert_eq!(shots.fresh(), None);
        std::fs::write(folder.join("neuve.png"), b"image").unwrap();
        assert_eq!(shots.fresh(), Some(folder.join("neuve.png")));
        assert_eq!(shots.fresh(), None);
        let _ = std::fs::remove_dir_all(folder);
    }

    /// Windows prévient-il vraiment ? Ouvre deux fenêtres hors de l'écran et en fait clignoter une :
    /// `cargo test --release --bin dock-verre clignote -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn une_fenetre_qui_clignote_est_reperee() {
        use windows::core::w;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            if message(m, w.0, l.0) {
                return LRESULT(0);
            }
            DefWindowProcW(h, m, w, l)
        }
        unsafe fn pump() {
            let start = std::time::Instant::now();
            let mut msg = MSG::default();
            while start.elapsed().as_millis() < 1500 {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        unsafe {
            let instance = GetModuleHandleW(None).unwrap();
            let class = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: instance.into(), lpszClassName: w!("EssaiClignote"), ..Default::default() };
            RegisterClassW(&class);
            let make = |title| CreateWindowExW(WINDOW_EX_STYLE(0), w!("EssaiClignote"), title, WS_OVERLAPPEDWINDOW, -3000, -3000, 200, 120, None, None, instance, None).unwrap();
            let (ear, caller) = (make(w!("oreille")), make(w!("appel")));
            listen(ear);
            let _ = ShowWindow(caller, SW_SHOWNOACTIVATE);
            pump();
            let flash = FLASHWINFO { cbSize: std::mem::size_of::<FLASHWINFO>() as u32, hwnd: caller, dwFlags: FLASHW_ALL, uCount: 3, dwTimeout: 0 };
            let _ = FlashWindowEx(&flash);
            pump();
            let seen = calling().contains(&caller);
            let _ = DestroyWindow(caller);
            let _ = DestroyWindow(ear);
            println!("clignotement repere : {seen}");
            assert!(seen);
        }
    }

    #[test]
    fn noms_lisibles() {
        assert_eq!(short("C:#Users#a#AppData#Local#Discord#Discord.exe"), "Discord");
        assert_eq!(short("Microsoft.WindowsCamera_8wekyb3d8bbwe"), "WindowsCamera");
    }

    /// Sur ce PC : `cargo test --release --bin dock-verre qui_ecoute -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn qui_ecoute() {
        let start = std::time::Instant::now();
        let w = unsafe { watched() };
        println!("micro {:?} camera {:?} en {:?}, captures dans {:?}", w.mic, w.camera, start.elapsed(), unsafe { Shots::new() }.folder);
    }
}

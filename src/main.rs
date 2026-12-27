#![windows_subsystem = "windows"]
//! Barre en verre liquide (dock au centre, infos à droite) sur chaque écran, avec l'étagère de téléchargement.
mod dl;
mod tools;
mod drag;
mod anim;
mod gfx;
mod winkey;
mod popup;
mod mixer;
mod preview;
mod glass;
mod settings;
mod wconf;
mod start;
mod tray;
mod update;

use gfx::{color, rect, wide, Gfx, Pane};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::HashSet;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Dwm::{DwmFlush, DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Controls::Dialogs::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const PANEL_W: f32 = 330.0;
const ROW: f32 = 52.0;
const ROWS: usize = 4;
const TABS_H: f32 = 36.0;
const PANEL_H: f32 = 118.0 + TABS_H + ROW * ROWS as f32;
const TAB_NAMES: [&str; 3] = ["Télécharger", "Convertir", "Sans fond"];
const FORMATS: [&str; 7] = ["mp4", "mp3", "wav", "gif", "png", "jpg", "webp"];
/// Espace entre la barre et le bas de l'écran.
const GAP: f32 = 6.0;
/// Largeurs des cases de droite : icônes cachées, souris, casque, langue, réseau, son, heure, réglages.
const STATUS: [f32; 8] = [28.0, 58.0, 58.0, 36.0, 30.0, 30.0, 82.0, 32.0];

#[derive(Serialize, Deserialize, Clone)]
struct App {
    name: String,
    path: String,
    #[serde(default)]
    exe: String,
}

#[derive(Serialize, Deserialize, Clone)]
struct Config {
    apps: Vec<App>,
    /// 0 petite, 1 moyenne, 2 grande
    #[serde(default)]
    size: usize,
    #[serde(default)]
    reserve: bool,
    #[serde(default = "yes")]
    startup: bool,
    #[serde(default)]
    autohide: bool,
    /// 0 tout de suite, 1 après 1 s, 2 après 3 s
    #[serde(default = "one")]
    delay: usize,
    #[serde(default)]
    shadow: bool,
    #[serde(default = "yes")]
    anim: bool,
    #[serde(default = "yes")]
    second: bool,
    #[serde(default = "yes")]
    clock: bool,
    #[serde(default = "yes")]
    lang: bool,
    #[serde(default = "yes")]
    tray: bool,
    #[serde(default = "yes")]
    follow: bool,
    /// Visible sur Discord et les captures (verre plus simple). Activé d'office.
    #[serde(rename = "visible", default = "yes")]
    discord: bool,
    /// Curseurs 0-100 : attente avant d'apparaître (x10 ms), avant de disparaître (x0,1 s), durée du trajet (x5 ms).
    #[serde(default)]
    appear: f32,
    #[serde(default = "fifteen")]
    hide_after: f32,
    #[serde(default = "forty")]
    speed: f32,
    #[serde(default = "half")]
    frost: f32,
    #[serde(default = "half")]
    tint: f32,
    #[serde(default = "half")]
    refraction: f32,
    #[serde(default = "half")]
    saturation: f32,
}

fn one() -> usize {
    1
}

fn half() -> f32 {
    55.0
}

fn look_of(c: &Config) -> glass::Look {
    let mut look = if c.follow {
        rustyfiles_look()
    } else {
        glass::Look::from_settings(&format!(
            "hg_frost = {}\nhg_tint = {}\nhg_refraction = {}\nhg_saturation = {}",
            c.frost, c.tint, c.refraction, c.saturation
        ))
    };
    look.shadow = if c.shadow { 0.22 } else { 0.0 };
    look
}

/// Largeurs des cases de droite, nulles quand l'élément est masqué.
fn status_widths(c: &Config) -> [f32; 8] {
    let mut w = STATUS;
    if !c.tray {
        w[0] = 0.0;
    }
    if tray::BATTERY.lock().unwrap().is_empty() {
        w[1] = 0.0;
    }
    if tray::HEADSET.lock().unwrap().is_empty() {
        w[2] = 0.0;
    }
    if !c.lang {
        w[3] = 0.0;
    }
    if !c.clock {
        w[6] = 0.0;
    }
    w
}

fn fifteen() -> f32 {
    15.0
}

fn forty() -> f32 {
    40.0
}

fn yes() -> bool {
    true
}

/// (icône, pas, hauteur de la barre)
fn metrics(size: usize) -> (f32, f32, f32) {
    [(30.0, 40.0, 44.0), (36.0, 46.0, 52.0), (44.0, 56.0, 64.0)][size.min(2)]
}

/// Réduction des icônes pour que la barre (`count` applis) tienne à gauche des infos, sur un
/// écran large de `width` points dont les infos prennent `status`.
fn fit(count: usize, step: f32, width: f32, status: f32) -> f32 {
    let needed = (count + 3) as f32 * step;
    // 26 de marges dans la barre, 20 autour d'elle
    ((width - status - 46.0) / needed).clamp(0.5, 1.0)
}

enum Event {
    Move(f32, f32),
    Leave,
    Down(f32, f32),
    Up(f32, f32),
    Right(f32, f32),
    Wheel(f32, f32, i16),
    Drop(f32, f32, Vec<String>),
    Quit,
    Reveal,
    Char(char),
    Key(u16),
    Unfocus,
}

thread_local!(static EVENTS: RefCell<Vec<(isize, Event)>> = RefCell::new(Vec::new()));

fn push(h: HWND, e: Event) {
    EVENTS.with(|q| q.borrow_mut().push((h.0 as isize, e)));
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // L'échelle de l'écran est rangée dans la fenêtre, en millièmes.
    let s = (GetWindowLongPtrW(h, GWLP_USERDATA).max(1)) as f32 / 1000.0;
    let mut px = (l.0 & 0xffff) as i16 as i32;
    let mut py = ((l.0 >> 16) & 0xffff) as i16 as i32;
    if msg == WM_MOUSEWHEEL {
        let mut p = POINT { x: px, y: py };
        let _ = ScreenToClient(h, &mut p);
        (px, py) = (p.x, p.y);
    }
    let (x, y) = (px as f32 / s, py as f32 / s);
    match msg {
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            let _ = TrackMouseEvent(&mut t);
            push(h, Event::Move(x, y));
        }
        WM_MOUSELEAVE => push(h, Event::Leave),
        WM_MOUSEWHEEL => push(h, Event::Wheel(x, y, (w.0 >> 16) as i16)),
        WM_LBUTTONDOWN => {
            SetCapture(h);
            push(h, Event::Down(x, y));
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            push(h, Event::Up(x, y));
        }
        WM_RBUTTONUP => push(h, Event::Right(x, y)),
        WM_CHAR => push(h, Event::Char(char::from_u32(w.0 as u32).unwrap_or('\0'))),
        WM_KEYDOWN => push(h, Event::Key(w.0 as u16)),
        WM_ACTIVATE if w.0 & 0xffff == 0 => push(h, Event::Unfocus),
        WM_MOUSEACTIVATE if GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_NOACTIVATE.0 != 0 => return LRESULT(MA_NOACTIVATE as isize),
        WM_DROPFILES => {
            let drop = HDROP(w.0 as *mut _);
            let n = DragQueryFileW(drop, u32::MAX, None);
            let files = (0..n)
                .map(|i| {
                    let mut buf = [0u16; 1024];
                    let len = DragQueryFileW(drop, i, Some(&mut buf));
                    String::from_utf16_lossy(&buf[..len as usize])
                })
                .collect();
            let mut at = POINT::default();
            let _ = DragQueryPoint(drop, &mut at);
            DragFinish(drop);
            push(h, Event::Drop(at.x as f32 / s, at.y as f32 / s, files));
        }
        WM_CLOSE | WM_ENDSESSION => push(h, Event::Quit),
        m if m == WM_APP + 2 => push(h, Event::Reveal),
        _ => return DefWindowProcW(h, msg, w, l),
    }
    LRESULT(0)
}

fn home() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default()
}

fn default_apps() -> Vec<App> {
    let roaming = std::env::var("APPDATA").unwrap_or_default();
    let menu = format!("{roaming}\\Microsoft\\Windows\\Start Menu\\Programs");
    let a = |name: &str, path: String, exe: &str| App { name: name.into(), path, exe: exe.into() };
    [
        a("rustyfiles", format!("{}\\Desktop\\claude code\\rustyfiles\\app\\current\\rustyfiles.exe", std::env::var("USERPROFILE").unwrap_or_default()), "rustyfiles.exe"),
        a("Helium", format!("{menu}\\Helium.lnk"), "chrome.exe"),
        a("Discord", format!("{menu}\\Discord Inc\\Discord.lnk"), "Discord.exe"),
        a("Spotify", format!("{menu}\\Spotify.lnk"), "Spotify.exe"),
        a("FL Studio", format!("{menu}\\Image-Line\\FL Studio 2026.lnk"), "FL64.exe"),
        a("Roblox Studio", format!("{menu}\\Roblox\\Roblox Studio.lnk"), "RobloxStudioBeta.exe"),
        a("Claude", "shell:AppsFolder\\Claude_pzs8sxrjxfjjc!Claude".into(), "Claude.exe"),
    ]
    .into_iter()
    .filter(|x| match x.path.strip_prefix("shell:AppsFolder\\").and_then(|id| id.split_once('!')) {
        // Appli du Store : présente si Windows lui a créé son dossier.
        Some((family, _)) => Path::new(&std::env::var("LOCALAPPDATA").unwrap_or_default()).join("Packages").join(family).exists(),
        None => Path::new(&x.path).exists(),
    })
    .collect()
}

fn load() -> Config {
    std::fs::read_to_string(home().join("dock.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| {
            let mut c: Config = serde_json::from_str("{\"apps\":[]}").unwrap();
            c.apps = default_apps();
            c
        })
}

fn save(c: &Config) {
    if let Ok(s) = serde_json::to_string_pretty(c) {
        let _ = std::fs::write(home().join("dock.json"), s);
    }
}

/// Lancement à l'ouverture de session.
fn set_startup(on: bool) {
    let key = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    let exe = std::env::current_exe().map(|p| format!("\"{}\"", p.display())).unwrap_or_default();
    let mut c = std::process::Command::new("reg.exe");
    if on {
        c.args(["add", key, "/v", "DockVerre", "/t", "REG_SZ", "/d", &exe, "/f"]);
    } else {
        c.args(["delete", key, "/v", "DockVerre", "/f"]);
    }
    let _ = c.creation_flags(0x0800_0000).status();
}

fn rustyfiles_look() -> glass::Look {
    let user = std::env::var("USERPROFILE").unwrap_or_default();
    let file = format!("{user}\\Desktop\\claude code\\rustyfiles\\app\\data\\settings.toml");
    glass::Look::from_settings(&std::fs::read_to_string(file).unwrap_or_default())
}

/// Fenêtres visibles : (fenêtre, nom du programme).
unsafe fn windows_by_exe() -> Vec<(HWND, String, String)> {
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        let out = &mut *(l.0 as *mut Vec<(HWND, String, String)>);
        let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        if !IsWindowVisible(h).as_bool() || ex & WS_EX_TOOLWINDOW.0 != 0 || GetWindowTextLengthW(h) == 0 {
            return true.into();
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
        let owned = GetWindow(h, GW_OWNER).is_ok_and(|o| !o.0.is_null());
        if cloaked != 0 || (owned && ex & WS_EX_APPWINDOW.0 == 0) {
            return true.into();
        }
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == GetCurrentProcessId() {
            return true.into();
        }
        if let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let mut buf = [0u16; 600];
            let mut len = buf.len() as u32;
            if QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok() {
                let full = String::from_utf16_lossy(&buf[..len as usize]);
                out.push((h, full.rsplit('\\').next().unwrap_or("").to_lowercase(), full));
            }
            let _ = CloseHandle(p);
        }
        true.into()
    }
    let mut v: Vec<(HWND, String, String)> = Vec::new();
    let _ = EnumWindows(Some(each), LPARAM(&mut v as *mut _ as isize));
    v
}

unsafe fn open(path: &str) {
    ShellExecuteW(None, PCWSTR(wide("open").as_ptr()), PCWSTR(wide(path).as_ptr()), None, None, SW_SHOWNORMAL);
}

/// Cette fenêtre est-elle à cette appli ? (Helium et Chrome ont le même nom de programme.)
fn belongs(app: &App, exe: &str, full: &str) -> bool {
    app.exe.to_lowercase() == exe && (exe != "chrome.exe" || full.to_lowercase().contains(&app.name.to_lowercase()))
}

unsafe fn activate(app: &App) {
    let mine: Vec<HWND> = windows_by_exe().into_iter().filter(|w| belongs(app, &w.1, &w.2)).map(|w| w.0).collect();
    if mine.is_empty() {
        open(&app.path);
        return;
    }
    let front = GetForegroundWindow();
    let target = match mine.iter().position(|&h| h == front) {
        Some(_) if mine.len() == 1 => {
            let _ = ShowWindow(front, SW_MINIMIZE);
            return;
        }
        // Plusieurs fenêtres : la plus ancienne passe devant.
        Some(_) => mine[mine.len() - 1],
        None => mine[0],
    };
    if IsIconic(target).as_bool() {
        let _ = ShowWindow(target, SW_RESTORE);
    }
    let _ = SetForegroundWindow(target);
}

/// Le nom que l'appli se donne (dans les propriétés de son fichier).
fn friendly(path: &str) -> Option<String> {
    unsafe {
        let p = wide(path);
        let size = GetFileVersionInfoSizeW(PCWSTR(p.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(p.as_ptr()), 0, size, data.as_mut_ptr() as *mut _).ok()?;
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        let key = wide("\\VarFileInfo\\Translation");
        if !VerQueryValueW(data.as_ptr() as *const _, PCWSTR(key.as_ptr()), &mut ptr, &mut len).as_bool() || len < 4 {
            return None;
        }
        let (lang, page) = (*(ptr as *const u16), *(ptr as *const u16).add(1));
        let key = wide(&format!("\\StringFileInfo\\{lang:04x}{page:04x}\\FileDescription"));
        if !VerQueryValueW(data.as_ptr() as *const _, PCWSTR(key.as_ptr()), &mut ptr, &mut len).as_bool() || len < 2 {
            return None;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr as *const u16, len as usize - 1));
        let text = text.trim().to_string();
        (!text.is_empty()).then_some(text)
    }
}

/// Les applis de la barre : les épinglées, puis celles qui sont ouvertes.
fn items(pinned: &[App], old: &[App], open: &[(HWND, String, String)]) -> Vec<App> {
    let mut list = pinned.to_vec();
    let alive = |a: &App| open.iter().any(|w| belongs(a, &w.1, &w.2)) && !pinned.iter().any(|p| p.exe.eq_ignore_ascii_case(&a.exe) && a.exe != "chrome.exe");
    // Celles déjà là gardent leur place.
    for a in old.iter().skip_while(|a| pinned.iter().any(|p| p.path == a.path)) {
        if alive(a) && !list.iter().any(|x| x.path == a.path) {
            list.push(a.clone());
        }
    }
    for (_, exe, full) in open {
        if list.len() >= 24 || list.iter().any(|a| belongs(a, exe, full)) {
            continue;
        }
        let file = full.rsplit('\\').next().unwrap_or(exe);
        let name = friendly(full).unwrap_or_else(|| file.trim_end_matches(".exe").to_string());
        list.push(App { name, path: full.clone(), exe: file.to_string() });
    }
    list
}

/// Raccourci clavier envoyé quand tu cliques un bouton de la barre.
unsafe fn keys(list: &[VIRTUAL_KEY]) {
    let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: vk, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, ..Default::default() },
        },
    };
    let mut inputs: Vec<INPUT> = list.iter().map(|&k| key(k, false)).collect();
    inputs.extend(list.iter().rev().map(|&k| key(k, true)));
    SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
}

unsafe fn clipboard() -> String {
    let mut out = String::new();
    if OpenClipboard(None).is_ok() {
        if let Ok(h) = GetClipboardData(13) {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if !p.is_null() {
                let len = (0..4000).take_while(|&i| *p.add(i) != 0).count();
                out = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
                let _ = GlobalUnlock(g);
            }
        }
        let _ = CloseClipboard();
    }
    out.trim().to_string()
}

unsafe fn pick_app() -> Option<String> {
    pick("Applications\0*.exe;*.lnk\0", "")
}

/// Plusieurs images à la fois, avec la fenêtre de Windows (rustyfiles ne sait pas renvoyer un choix).
unsafe fn pick_images() -> Vec<PathBuf> {
    let mut buf = vec![0u16; 32_768];
    let filter = wide("Images\0*.png;*.jpg;*.jpeg;*.webp;*.bmp\0");
    let mut o = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_ALLOWMULTISELECT | OFN_EXPLORER,
        ..Default::default()
    };
    if !GetOpenFileNameW(&mut o).as_bool() {
        return Vec::new();
    }
    // Un seul choix : le chemin. Plusieurs : le dossier puis les noms.
    let parts: Vec<String> = buf.split(|&c| c == 0).take_while(|p| !p.is_empty()).map(String::from_utf16_lossy).collect();
    match parts.len() {
        0 => Vec::new(),
        1 => vec![PathBuf::from(&parts[0])],
        _ => parts[1..].iter().map(|n| PathBuf::from(&parts[0]).join(n)).collect(),
    }
}

/// Choisit le fond animé (ou l'arrête) : le programme `fond` relit ce fichier tout seul.
unsafe fn wallpaper(choose: bool) {
    let path = if choose {
        let user = std::env::var("USERPROFILE").unwrap_or_default();
        let Some(p) = pick("Vidéos et images\0*.mp4;*.webm;*.mkv;*.mov;*.gif;*.jpg;*.png\0", &format!("{user}\\Videos\\Fonds animés")) else { return };
        p
    } else {
        String::new()
    };
    let _ = std::fs::write(home().join("fond.txt"), path);
    if choose {
        open(&home().join("fond.exe").to_string_lossy());
    }
}

unsafe fn pick(kinds: &str, folder: &str) -> Option<String> {
    let mut buf = [0u16; 1024];
    let filter = wide(kinds);
    let folder = wide(folder);
    let mut o = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_NODEREFERENCELINKS,
        lpstrInitialDir: PCWSTR(folder.as_ptr()),
        ..Default::default()
    };
    if !GetOpenFileNameW(&mut o).as_bool() {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
    Some(String::from_utf16_lossy(&buf[..len]))
}

/// Menu : (numéro, texte, coché). Un numéro 0 fait un trait de séparation.
unsafe fn menu(hwnd: HWND, items: &[(usize, String, bool)]) -> usize {
    let Ok(m) = CreatePopupMenu() else { return 0 };
    for (id, text, checked) in items {
        if *id == 0 {
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        } else {
            let flags = if *checked { MF_STRING | MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(m, flags, *id, PCWSTR(wide(text).as_ptr()));
        }
    }
    let mut p = POINT::default();
    let _ = GetCursorPos(&mut p);
    let _ = SetForegroundWindow(hwnd);
    let r = TrackPopupMenu(m, TPM_RETURNCMD | TPM_BOTTOMALIGN, p.x, p.y, 0, hwnd, None);
    let _ = DestroyMenu(m);
    r.0 as usize
}


/// Les barres Windows (écran principal et les autres).
unsafe fn taskbars() -> Vec<HWND> {
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        let mut class = [0u16; 64];
        let n = GetClassNameW(h, &mut class) as usize;
        if matches!(String::from_utf16_lossy(&class[..n]).as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            (*(l.0 as *mut Vec<HWND>)).push(h);
        }
        true.into()
    }
    let mut v: Vec<HWND> = Vec::new();
    let _ = EnumWindows(Some(each), LPARAM(&mut v as *mut _ as isize));
    v
}

unsafe fn autohide_state() -> u32 {
    let mut d = APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, ..Default::default() };
    SHAppBarMessage(ABM_GETSTATE, &mut d) as u32
}

/// Cache la barre Windows (ou la remet).
unsafe fn old_bar(show: bool) {
    let mut d = APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, ..Default::default() };
    d.lParam = LPARAM(if show { 0 } else { ABS_AUTOHIDE as isize });
    SHAppBarMessage(ABM_SETSTATE, &mut d);
    for h in taskbars() {
        let _ = ShowWindow(h, if show { SW_SHOW } else { SW_HIDE });
    }
}

/// Vrai pendant qu'une capture d'écran se prépare (Impr. écran, Windows + Maj + S, outil Capture).
unsafe fn capturing(check_window: bool) -> bool {
    let down = |vk: VIRTUAL_KEY| GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000 != 0;
    if GetAsyncKeyState(VK_SNAPSHOT.0 as i32) != 0 || ((down(VK_LWIN) || down(VK_RWIN)) && down(VK_SHIFT)) {
        return true;
    }
    check_window
        && windows_by_exe()
            .iter()
            .any(|w| w.0 == GetForegroundWindow() && matches!(w.1.as_str(), "snippingtool.exe" | "screenclippinghost.exe" | "screensketch.exe"))
}

/// Garde la place de la barre en bas de l'écran, pour que les fenêtres agrandies s'arrêtent au-dessus.
unsafe fn reserve(hwnd: HWND, monitor: RECT, height: i32, on: bool) {
    let mut d = APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, hWnd: hwnd, ..Default::default() };
    SHAppBarMessage(ABM_REMOVE, &mut d);
    if on {
        d.uCallbackMessage = WM_APP + 1;
        SHAppBarMessage(ABM_NEW, &mut d);
        d.uEdge = ABE_BOTTOM;
        d.rc = RECT { left: monitor.left, top: monitor.bottom - height, right: monitor.right, bottom: monitor.bottom };
        SHAppBarMessage(ABM_QUERYPOS, &mut d);
        d.rc.top = d.rc.bottom - height;
        SHAppBarMessage(ABM_SETPOS, &mut d);
    }
}

unsafe fn fullscreen(monitor: HMONITOR) -> bool {
    let f = GetForegroundWindow();
    if f.0.is_null() || f == GetShellWindow() || MonitorFromWindow(f, MONITOR_DEFAULTTONEAREST) != monitor {
        return false;
    }
    let mut class = [0u16; 64];
    let n = GetClassNameW(f, &mut class) as usize;
    if matches!(String::from_utf16_lossy(&class[..n]).as_str(), "WorkerW" | "Progman" | "DockVerre") {
        return false;
    }
    // Une fenêtre agrandie avec sa barre de titre n'est pas du plein écran.
    let style = GetWindowLongW(f, GWL_STYLE) as u32;
    if IsZoomed(f).as_bool() && (style & WS_CAPTION.0 == WS_CAPTION.0 || style & WS_THICKFRAME.0 != 0) {
        return false;
    }
    let mut r = RECT::default();
    let mut m = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if GetWindowRect(f, &mut r).is_err() || !GetMonitorInfoW(monitor, &mut m).as_bool() {
        return false;
    }
    r.left <= m.rcMonitor.left && r.top <= m.rcMonitor.top && r.right >= m.rcMonitor.right && r.bottom >= m.rcMonitor.bottom
}

fn inside(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

unsafe fn clock() -> (String, String) {
    let t = GetLocalTime();
    (format!("{:02}:{:02}", t.wHour, t.wMinute), format!("{:02}/{:02}/{}", t.wDay, t.wMonth, t.wYear))
}

unsafe fn language() -> &'static str {
    let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
    match GetKeyboardLayout(thread).0 as usize & 0x3ff {
        0x09 => "ENG",
        0x0c => "FRA",
        0x07 => "DEU",
        0x0a => "ESP",
        _ => "···",
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Zone {
    Start,
    Search,
    App(usize),
    Shelf,
    /// 0 icônes cachées, 1 souris, 2 casque, 3 langue, 4 réseau, 5 son, 6 heure, 7 réglages
    Status(usize),
    Paste,
    Kind,
    Folder,
    /// la croix d'une ligne en cours (numéro du travail)
    Cancel(usize),
    File(usize),
    Tab(usize),
    Nothing,
}

/// La barre d'un écran.
struct Dock {
    hwnd: HWND,
    monitor: HMONITOR,
    area: RECT,
    scale: f32,
    size: (f32, f32),
    dock: Pane,
    status: Pane,
    panel: Pane,
    g: Gfx,
    icons: Vec<Option<ID2D1Bitmap1>>,
    hover: Vec<f32>,
    over: Zone,
    glow: f32,
    open: f32,
    shelf_open: bool,
    /// onglet « Sans fond » : la case prend toute la largeur
    wide: bool,
    mouse: Option<(f32, f32)>,
    down: Option<(f32, f32, Zone)>,
    edge: Option<Instant>,
    files: Vec<(PathBuf, Option<ID2D1Bitmap1>)>,
    hidden: bool,
    dirty: bool,
    animating: bool,
    shaped: bool,
    /// 0 visible, 1 partie sous l'écran
    hide: f32,
    /// Avancement de la montée ou descente, et son but.
    slide: f32,
    target: f32,
    used: Instant,
    widths: [f32; 8],
    count: usize,
    /// 1 = taille normale, moins quand la barre ne tient pas sur l'écran
    fit: f32,
    note: String,
}

/// Ce que toutes les barres partagent.
struct Shared {
    config: Config,
    running: HashSet<String>,
    front: String,
    items: Vec<App>,
    jobs: dl::Jobs,
    audio: bool,
    /// onglet du volet : télécharger, convertir, sans fond
    mode: usize,
    format: usize,
    time: (String, String),
    lang: &'static str,
}

fn active_jobs(sh: &Shared) -> Vec<(usize, dl::Job)> {
    let j = sh.jobs.lock().unwrap();
    j.iter().enumerate().rev().filter(|(_, j)| !j.cancelled && (!j.done || j.error.is_some())).take(2).map(|(n, j)| (n, j.clone())).collect()
}

impl Dock {
    fn layout(&mut self, c: &Config, count: usize) {
        let (_, step, h) = metrics(c.size);
        let (w, height) = self.size;
        self.count = count;
        let top = height - h - GAP + self.hide * (h + GAP + 2.0);
        self.widths = status_widths(c);
        let sw = self.widths.iter().sum::<f32>() + 14.0;
        self.status = Pane { r: rect(w - sw - 8.0, top, sw, h), radius: h * 0.36 };
        // Petit écran ou beaucoup d'applis : icônes plus petites plutôt que coupées.
        self.fit = fit(count, step, w, sw);
        let dw = (count + 3) as f32 * step * self.fit + 26.0;
        // Centré, mais sans jamais passer sous les infos de droite.
        let x = ((w - dw) / 2.0).min(w - sw - 16.0 - dw).max(4.0);
        self.dock = Pane { r: rect(x, top, dw, h), radius: h * 0.36 };
        let shelf = self.dock.r.right - 8.0 - step / 2.0;
        let px = (shelf - PANEL_W / 2.0).min(w - PANEL_W - 8.0);
        self.panel = Pane { r: rect(px, top - PANEL_H - 10.0, PANEL_W, PANEL_H), radius: 22.0 };
    }

    unsafe fn set_items(&mut self, c: &Config, list: &[App]) {
        self.icons = list.iter().map(|a| self.g.thumbnail(&a.path, 128, true)).collect();
        self.hover = vec![0.0; list.len()];
        self.layout(c, list.len());
        self.shape();
        self.dirty = true;
    }

    unsafe fn reload(&mut self, c: &Config, list: &[App]) {
        self.set_items(c, list);
        self.g.look = look_of(c);
        self.used = Instant::now();
        let (_, _, h) = metrics(c.size);
        reserve(self.hwnd, self.area, ((h + GAP + 4.0) * self.scale) as i32, c.reserve && !c.autohide);
        self.dirty = true;
    }

    /// Point de l'écran juste au-dessus de la barre, centré sur une case.
    unsafe fn above(&self, r: D2D_RECT_F, size: usize) -> POINT {
        let top = self.size.1 - (metrics(size).2 + GAP + 8.0);
        let mut p = POINT { x: ((r.left + r.right) / 2.0 * self.scale) as i32, y: (top * self.scale) as i32 };
        let _ = ClientToScreen(self.hwnd, &mut p);
        p
    }

    /// Case i du dock : 0 Windows, 1 recherche, puis les applis, puis l'étagère.
    fn slot(&self, c: &Config, i: usize) -> D2D_RECT_F {
        let (icon, step, h) = metrics(c.size);
        let (icon, step) = (icon * self.fit, step * self.fit);
        let extra = if i >= 2 { 4.0 } else { 0.0 } + if i == self.count + 2 { 8.0 } else { 0.0 };
        let x = self.dock.r.left + 7.0 + i as f32 * step + (step - icon) / 2.0 + extra;
        rect(x, self.dock.r.top + (h - icon) / 2.0, icon, icon)
    }

    fn slot_zone(&self, i: usize) -> Zone {
        match i {
            0 => Zone::Start,
            1 => Zone::Search,
            i if i == self.count + 2 => Zone::Shelf,
            i => Zone::App(i - 2),
        }
    }

    fn cell(&self, i: usize) -> D2D_RECT_F {
        let x = self.status.r.left + 7.0 + self.widths[..i].iter().sum::<f32>();
        rect(x, self.status.r.top + 5.0, self.widths[i], self.status.r.bottom - self.status.r.top - 10.0)
    }

    fn paste_rect(&self) -> D2D_RECT_F {
        rect(self.panel.r.left + 14.0, self.panel.r.top + 14.0 + TABS_H, if self.wide { PANEL_W - 28.0 } else { PANEL_W - 110.0 }, 40.0)
    }

    fn kind_rect(&self) -> D2D_RECT_F {
        rect(self.panel.r.right - 88.0, self.panel.r.top + 14.0 + TABS_H, 74.0, 40.0)
    }

    fn tab_rect(&self, i: usize) -> D2D_RECT_F {
        let w = (PANEL_W - 28.0) / 3.0;
        rect(self.panel.r.left + 14.0 + i as f32 * w, self.panel.r.top + 10.0, w, 28.0)
    }

    fn cancel_rect(&self, i: usize) -> D2D_RECT_F {
        let r = self.row_rect(i);
        rect(r.right - 30.0, r.top + 4.0, 24.0, 22.0)
    }

    fn row_rect(&self, i: usize) -> D2D_RECT_F {
        rect(self.panel.r.left + 10.0, self.panel.r.top + 66.0 + TABS_H + i as f32 * ROW, PANEL_W - 20.0, ROW - 4.0)
    }

    fn folder_rect(&self) -> D2D_RECT_F {
        rect(self.panel.r.left + 14.0, self.panel.r.bottom - 42.0, PANEL_W - 28.0, 30.0)
    }

    fn zone(&self, sh: &Shared, x: f32, y: f32) -> Zone {
        let c = &sh.config;
        if inside(self.dock.r, x, y) {
            for i in 0..self.count + 3 {
                let r = self.slot(c, i);
                if x >= r.left - 4.0 && x < r.right + 4.0 {
                    return self.slot_zone(i);
                }
            }
            return Zone::Nothing;
        }
        if inside(self.status.r, x, y) {
            let mid = (self.status.r.top + self.status.r.bottom) / 2.0;
            return (0..STATUS.len()).find(|&i| inside(self.cell(i), x, mid)).map(Zone::Status).unwrap_or(Zone::Nothing);
        }
        if self.shelf_open && inside(self.panel.r, x, y) {
            if let Some(i) = (0..3).find(|&i| inside(self.tab_rect(i), x, y)) {
                return Zone::Tab(i);
            }
            if inside(self.paste_rect(), x, y) {
                return Zone::Paste;
            }
            if inside(self.kind_rect(), x, y) {
                return Zone::Kind;
            }
            if inside(self.folder_rect(), x, y) {
                return Zone::Folder;
            }
            let jobs = active_jobs(sh);
            let used = jobs.len();
            for (i, (n, _)) in jobs.iter().enumerate() {
                if inside(self.cancel_rect(i), x, y) {
                    return Zone::Cancel(*n);
                }
            }
            for i in 0..self.files.len() {
                if i + used < ROWS && inside(self.row_rect(i + used), x, y) {
                    return Zone::File(i);
                }
            }
        }
        Zone::Nothing
    }

    unsafe fn reload_files(&mut self) {
        let list = dl::recent(ROWS);
        if list.iter().ne(self.files.iter().map(|f| &f.0)) {
            self.files = list
                .into_iter()
                .map(|p| {
                    let t = self.g.thumbnail(&p.to_string_lossy(), 96, false);
                    (p, t)
                })
                .collect();
        }
    }

    /// Fait avancer les animations. Vrai tant que quelque chose bouge.
    fn step(&mut self, sh: &Shared, dt: f32, held: bool) -> bool {
        let k = 1.0 - (-dt * 22.0).exp();
        let over = self.mouse.map(|(x, y)| self.zone(sh, x, y)).unwrap_or(Zone::Nothing);
        let mut moving = false;
        if over != self.over {
            self.over = over;
            self.glow = 0.0;
            moving = true;
            unsafe { self.shape() };
        }
        let glow_to = if over == Zone::Nothing { 0.0 } else { 1.0 };
        let open_to = if self.shelf_open { 1.0 } else { 0.0 };
        let mut go = |v: &mut f32, to: f32| {
            if (to - *v).abs() > 0.004 {
                *v += (to - *v) * k;
                moving = true;
            } else if *v != to {
                *v = to;
                moving = true;
            }
        };
        go(&mut self.glow, glow_to);
        go(&mut self.open, open_to);
        for (i, h) in self.hover.iter_mut().enumerate() {
            go(h, if over == Zone::App(i) && sh.config.anim { 1.0 } else { 0.0 });
        }
        // Disparition pour protéger l'écran : la barre revient dès que la souris touche le bas,
        // n'importe où sur la largeur, et reste là tant que le menu Démarrer est ouvert.
        let mut p = POINT::default();
        let _ = unsafe { GetCursorPos(&mut p) };
        let (_, _, bar) = metrics(sh.config.size);
        // Repliée : le bord du bas la rappelle. Visible : elle ne reste que si la souris est sur elle
        // (ou dessous) ; au-dessus, elle s'efface pour laisser cliquer ce qui est derrière.
        let s = self.scale;
        let on = |r: D2D_RECT_F| {
            p.x >= self.area.left + ((r.left - 8.0) * s) as i32
                && p.x < self.area.left + ((r.right + 8.0) * s) as i32
                && p.y >= self.area.bottom - ((bar + GAP + 6.0) * s) as i32
        };
        let mut bottom = p.x >= self.area.left && p.x < self.area.right && p.y >= self.area.bottom - 3;
        // Repliée : la souris doit rester en bas le temps choisi.
        if bottom && self.slide >= 0.5 {
            let since = *self.edge.get_or_insert_with(Instant::now);
            bottom = since.elapsed().as_secs_f32() * 1000.0 >= sh.config.appear * 10.0;
        } else {
            self.edge = None;
        }
        let near = p.y <= self.area.bottom && p.x >= self.area.left && p.x < self.area.right
            && (bottom || (self.slide < 0.5 && (on(self.dock.r) || on(self.status.r))));
        if held || near || self.shelf_open || !sh.config.autohide {
            self.used = Instant::now();
        }
        let delay = (sh.config.hide_after / 10.0).max(0.2);
        let target = if sh.config.autohide && self.used.elapsed().as_secs_f32() > delay { 1.0 } else { 0.0 };
        if target != self.target {
            self.target = target;
            // La zone de la fenêtre est ouverte en entier une fois pour tout le trajet.
            self.hide = 0.0;
            self.layout(&sh.config, sh.items.len());
            unsafe { self.shape() };
            self.hide = self.slide * self.slide * (3.0 - 2.0 * self.slide);
            self.layout(&sh.config, sh.items.len());
        }
        if self.slide != target {
            // Durée fixe de 0,18 s ; la première image après un repos n'avance que d'une image.
            let step = dt.min(1.0 / 60.0) / (sh.config.speed * 0.005).max(0.06);
            self.slide = if target > self.slide { (self.slide + step).min(1.0) } else { (self.slide - step).max(0.0) };
            self.hide = self.slide * self.slide * (3.0 - 2.0 * self.slide);
            self.layout(&sh.config, sh.items.len());
            if self.slide == 1.0 {
                unsafe { self.shape() };
            }
            moving = true;
        }
        moving
    }

    /// Petite animation : la case se soulève d'un rien, et s'enfonce quand on clique.
    fn tile(&self, r: D2D_RECT_F, h: f32, z: Zone) -> D2D_RECT_F {
        let pressed = self.down.map(|d| d.2 == z).unwrap_or(false);
        let grow = 0.9 * h - if pressed { 2.0 } else { 0.0 };
        let lift = 1.3 * h;
        rect(r.left - grow, r.top - grow - lift, r.right - r.left + 2.0 * grow, r.bottom - r.top + 2.0 * grow)
    }

    unsafe fn draw(&self, sh: &Shared) {
        let g = &self.g;
        let c = &sh.config;
        let white = |a: f32| color(1.0, 1.0, 1.0, a);
        let amount = |z: Zone| if self.over == z { self.glow } else { 0.0 };
        if c.discord {
            for p in [&self.dock, &self.status] {
                g.fill(p.r, p.radius, color(0.085, 0.09, 0.115, 0.95));
                g.stroke(p.r, p.radius, white(0.13), 1.0);
            }
        }
        let icon = metrics(c.size).0 * self.fit;
        let u = icon / 30.0;
        for i in 0..self.count + 3 {
            let r = self.slot(c, i);
            let z = self.slot_zone(i);
            let h = match z {
                Zone::App(n) => self.hover[n],
                _ => amount(z),
            };
            let h = if c.anim { h } else { amount(z) * 0.0 };
            if amount(z) > 0.0 {
                g.fill(rect(r.left - 4.0, r.top - 4.0, icon + 8.0, icon + 8.0), 10.0, white(0.16 * amount(z)));
            }
            let t = self.tile(r, h, z);
            let (cx, cy) = ((t.left + t.right) / 2.0, (t.top + t.bottom) / 2.0);
            match z {
                Zone::Start => {
                    let side = 8.2 * u;
                    for (dx, dy) in [(-1.0, -1.0), (0.0, -1.0), (-1.0, 0.0), (0.0, 0.0)] {
                        let x = cx + dx * side + if dx < 0.0 { -0.8 } else { 0.8 };
                        let y = cy + dy * side + if dy < 0.0 { -0.8 } else { 0.8 };
                        g.fill(rect(x, y, side, side), 1.2, color(0.36, 0.72, 1.0, 1.0));
                    }
                }
                Zone::Search => g.glyph("\u{E721}", t, 19.0 * u, white(0.95)),
                Zone::Shelf => {
                    g.line(r.left - 9.0, r.top + 4.0, r.left - 9.0, r.bottom - 4.0, white(0.2), 1.0);
                    g.fill(t, 9.0 * u, color(0.18, 0.48, 0.92, 0.84 + 0.14 * h));
                    g.glyph("\u{E896}", t, 17.0 * u, white(1.0));
                }
                Zone::App(n) => {
                    match &self.icons[n] {
                        Some(b) => g.image(b, t),
                        None => g.text(&sh.items[n].name.chars().take(2).collect::<String>(), t, 13.0, true, true, white(0.95)),
                    }
                    if h > 0.0 {
                        g.fill(t, 9.0, white(0.07 * h));
                    }
                    if sh.running.contains(&sh.items[n].exe.to_lowercase()) {
                        let x = (r.left + r.right) / 2.0;
                        let on = sh.front.eq_ignore_ascii_case(&sh.items[n].exe);
                        let half = if on { 7.0 } else { 3.0 } + 2.0 * h;
                        let tint = if on { color(0.36, 0.72, 1.0, 1.0) } else { white(0.75) };
                        g.fill(rect(x - half, self.dock.r.bottom - 4.5, 2.0 * half, 2.6), 1.3, tint);
                    }
                }
                _ => {}
            }
        }

        if sh.items.len() > c.apps.len() {
            let r = self.slot(c, c.apps.len() + 2);
            g.line(r.left - 6.0, r.top + 4.0, r.left - 6.0, r.bottom - 4.0, white(0.2), 1.0);
        }

        // Infos à droite
        for i in 0..STATUS.len() {
            if self.widths[i] == 0.0 {
                continue;
            }
            let r = self.cell(i);
            let h = amount(Zone::Status(i));
            if h > 0.0 {
                g.fill(r, 8.0, white(0.15 * h));
            }
            match i {
                0 => g.glyph("\u{E70E}", r, 11.0, white(0.9)),
                // Batterie de la souris (ou autre périphérique), puis du casque
                1 | 2 => {
                    let (glyph, level) = if i == 1 { ("\u{E962}", &tray::BATTERY) } else { ("\u{E7F6}", &tray::HEADSET) };
                    g.glyph(glyph, rect(r.left + 3.0, r.top, 16.0, r.bottom - r.top), 12.0, white(0.92));
                    g.text(&level.lock().unwrap(), rect(r.left + 19.0, r.top, 38.0, r.bottom - r.top), 11.0, false, true, white(0.92));
                }
                3 => g.text(sh.lang, r, 11.5, false, true, white(0.92)),
                4 => g.glyph("\u{E701}", r, 14.0, white(0.92)),
                5 => g.glyph("\u{E767}", r, 14.0, white(0.92)),
                6 => {
                    let mid = (r.top + r.bottom) / 2.0;
                    g.text(&sh.time.0, rect(r.left, mid - 15.0, STATUS[6], 16.0), 12.0, false, true, white(0.96));
                    g.text(&sh.time.1, rect(r.left, mid - 1.0, STATUS[6], 16.0), 11.0, false, true, white(0.8));
                }
                _ => g.glyph("\u{E713}", r, 14.0, white(0.92)),
            }
        }

        // Nom de ce qui est survolé
        let label: Option<(&str, D2D_RECT_F)> = match self.over {
            Zone::Start => Some(("Menu Démarrer", self.slot(c, 0))),
            Zone::Search => Some(("Rechercher", self.slot(c, 1))),
            Zone::App(i) => sh.items.get(i).map(|a| (a.name.as_str(), self.slot(c, i + 2))),
            Zone::Shelf => Some(("Télécharger un lien", self.slot(c, self.count + 2))),
            Zone::Status(i) => Some((
                ["Icônes cachées", "Batterie de la souris", "Batterie du casque", "Clavier", "Réseau", "Volume", "Calendrier et notifications", "Réglages"][i],
                self.cell(i),
            )),
            _ => None,
        };
        if let Some((name, r)) = label {
            if self.open < 0.05 {
                let w = name.chars().count() as f32 * 7.0 + 22.0;
                let pane = if inside(self.status.r, r.left + 1.0, r.top + 1.0) { &self.status } else { &self.dock };
                let x = ((r.left + r.right - w) / 2.0).min(pane.r.right + 8.0 - w).max(pane.r.left - 8.0);
                let lab = rect(x, self.dock.r.top - 30.0 + 6.0 * (1.0 - self.glow), w, 24.0);
                g.fill(lab, 8.0, color(0.08, 0.09, 0.12, 0.86 * self.glow));
                g.stroke(lab, 8.0, white(0.14 * self.glow), 1.0);
                g.text(name, lab, 12.0, false, true, white(0.96 * self.glow));
            }
        }
        if self.open > 0.01 {
            self.draw_panel(sh);
        }
    }

    unsafe fn draw_panel(&self, sh: &Shared) {
        let g = &self.g;
        let a = self.open;
        let over = self.over;
        let white = |v: f32| color(1.0, 1.0, 1.0, v * a);
        for (i, name) in TAB_NAMES.iter().enumerate() {
            let t = self.tab_rect(i);
            if sh.mode == i || over == Zone::Tab(i) {
                g.fill(t, 9.0, white(if sh.mode == i { 0.18 } else { 0.08 }));
            }
            g.text(name, t, 12.0, sh.mode == i, true, white(0.95));
        }
        let p = self.paste_rect();
        if sh.mode == 2 {
            g.fill(p, 12.0, white(0.07));
            g.stroke(p, 12.0, white(0.3 * a), 1.0);
            g.text("Glisse ou choisis des images", p, 13.0, true, true, white(1.0));
        } else {
            g.fill(p, 12.0, color(0.18, 0.48, 0.92, if over == Zone::Paste { 0.98 * a } else { 0.82 * a }));
            let label = if sh.mode == 0 { "Coller le lien et télécharger" } else { "Coller un lien à convertir" };
            g.text(label, p, 13.0, true, true, white(1.0));
            let k = self.kind_rect();
            g.fill(k, 12.0, white(if over == Zone::Kind { 0.2 } else { 0.11 }));
            let kind = if sh.mode == 1 { FORMATS[sh.format].to_uppercase() } else if sh.audio { "MP3".into() } else { "MP4".into() };
            g.text(&kind, k, 13.0, true, true, white(0.96));
        }

        let jobs = active_jobs(sh);
        for (i, (n, j)) in jobs.iter().enumerate() {
            let r = self.row_rect(i);
            g.fill(r, 12.0, white(0.09));
            let x = r.left + 12.0;
            g.text(&j.label, rect(x, r.top + 3.0, r.right - x - 36.0, 20.0), 12.5, false, false, white(0.95));
            let c = self.cancel_rect(i);
            if over == Zone::Cancel(*n) {
                g.fill(c, 8.0, color(0.9, 0.25, 0.3, 0.85 * a));
            }
            g.text("✕", c, 12.5, true, true, white(0.9));
            match &j.error {
                Some(e) => g.text(e, rect(x, r.top + 23.0, r.right - x - 10.0, 18.0), 11.0, false, false, color(1.0, 0.6, 0.63, a)),
                None => {
                    let w = r.right - r.left - 24.0;
                    g.fill(rect(x, r.top + 31.0, w, 4.0), 2.0, white(0.13));
                    g.fill(rect(x, r.top + 31.0, w * (j.percent / 100.0).clamp(0.0, 1.0), 4.0), 2.0, color(0.36, 0.66, 0.9, a));
                }
            }
        }
        for (i, (path, thumb)) in self.files.iter().enumerate().take(ROWS.saturating_sub(jobs.len())) {
            let r = self.row_rect(i + jobs.len());
            if over == Zone::File(i) {
                g.fill(r, 12.0, white(0.13));
            }
            let img = rect(r.left + 8.0, r.top + 6.0, 44.0, 36.0);
            if let (Some(b), true) = (thumb, a > 0.6) {
                g.image(b, img);
            }
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            g.text(&name, rect(r.left + 62.0, r.top + 4.0, r.right - r.left - 70.0, 22.0), 12.5, false, false, white(0.96));
            g.text("Glisse-le où tu veux", rect(r.left + 62.0, r.top + 24.0, 220.0, 18.0), 11.0, false, false, white(0.55));
        }
        if jobs.is_empty() && self.files.is_empty() {
            let r = rect(self.panel.r.left, self.panel.r.top + 120.0 + TABS_H, PANEL_W, 40.0);
            let hint = ["Copie un lien, puis clique sur le bouton bleu.", "Glisse un fichier ici, ou colle un lien.", "Le résultat apparaît ici."][sh.mode];
            g.text(hint, r, 12.5, false, true, white(0.65));
        }
        let f = self.folder_rect();
        if over == Zone::Folder {
            g.fill(f, 10.0, white(0.11));
        }
        let label = if self.note.is_empty() { "Ouvrir le dossier" } else { &self.note };
        g.text(label, f, 12.0, false, true, white(0.7));
    }

    /// La fenêtre ne prend les clics que là où il y a du verre.
    unsafe fn shape(&self) {
        let s = self.scale;
        let px = |r: D2D_RECT_F, m: f32, top: f32| {
            CreateRoundRectRgn(((r.left - m) * s) as i32, ((r.top - top) * s) as i32, ((r.right + m) * s) as i32, ((r.bottom + m) * s) as i32, (40.0 * s) as i32, (40.0 * s) as i32)
        };
        // Partie : il ne reste qu'un trait invisible tout en bas pour la rappeler.
        let gone = self.slide >= 1.0 && self.target >= 1.0;
        let rest = |r: D2D_RECT_F| {
            let lift = self.hide * (r.bottom - r.top + GAP + 2.0);
            D2D_RECT_F { left: r.left, right: r.right, top: r.top - lift, bottom: r.bottom - lift }
        };
        let strip = |r: D2D_RECT_F| {
            let bottom = (self.size.1 * s) as i32;
            CreateRectRgn((r.left * s) as i32, bottom - 3, (r.right * s) as i32, bottom)
        };
        let region = if gone { strip(self.dock.r) } else { px(rest(self.dock.r), 8.0, 8.0) };
        let mut add = vec![if gone { strip(self.status.r) } else { px(rest(self.status.r), 8.0, 8.0) }];
        if !gone && self.over != Zone::Nothing {
            // La bande de la bulle de nom, au-dessus de la partie survolée seulement.
            let pane = if matches!(self.over, Zone::Status(_)) { self.status.r } else { self.dock.r };
            let pane = rest(pane);
            add.push(px(rect(pane.left - 8.0, pane.top - 30.0, pane.right - pane.left + 16.0, 30.0), 0.0, 4.0));
        }
        if self.shelf_open || self.open > 0.01 {
            add.push(px(self.panel.r, 22.0, 20.0));
        }
        for p in add {
            CombineRgn(region, region, p, RGN_OR);
            let _ = DeleteObject(p);
        }
        SetWindowRgn(self.hwnd, region, false);
    }

    unsafe fn render(&self, sh: &Shared, shot: bool) {
        let mut panes = vec![(&self.dock, 1.0), (&self.status, 1.0)];
        if self.open > 0.01 {
            panes.push((&self.panel, self.open));
        }
        self.g.begin(&panes, shot);
        self.draw(sh);
    }
}

unsafe fn monitors() -> Vec<HMONITOR> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> BOOL {
        (*(l.0 as *mut Vec<HMONITOR>)).push(m);
        true.into()
    }
    let mut v: Vec<HMONITOR> = Vec::new();
    let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut v as *mut _ as isize));
    v
}

unsafe fn create(monitor: HMONITOR, class: &[u16]) -> windows::core::Result<Dock> {
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(monitor, &mut info);
    let (mut dx, mut dy) = (96u32, 96u32);
    let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
    let s = dx as f32 / 96.0;
    let m = info.rcMonitor;
    let (w, h) = (m.right - m.left, ((PANEL_H + 94.0) * s) as i32);
    let window = RECT { left: m.left, top: m.bottom - h, right: m.right, bottom: m.bottom };
    let inst = GetModuleHandleW(None)?;
    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
        PCWSTR(class.as_ptr()), PCWSTR(wide("Dock").as_ptr()), WS_POPUP,
        window.left, window.top, w, h, None, None, inst, None,
    )?;
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, (s * 1000.0) as isize);
    // Exclu des captures, sinon le verre se regarderait lui-même.
    let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
    DragAcceptFiles(hwnd, true);
    let mut g = Gfx::new(hwnd, window, monitor, (m.left, m.top), s)?;
    g.look = rustyfiles_look();
    let empty = || Pane { r: rect(0.0, 0.0, 0.0, 0.0), radius: 0.0 };
    Ok(Dock {
        hwnd, monitor, area: m, hide: 0.0, slide: 0.0, target: 0.0, used: Instant::now(), widths: STATUS, count: 0, fit: 1.0, scale: s, size: (w as f32 / s, h as f32 / s),
        dock: empty(), status: empty(), panel: empty(), g,
        icons: Vec::new(), hover: Vec::new(), over: Zone::Nothing, glow: 0.0, open: 0.0, shelf_open: false, wide: false,
        mouse: None, down: None, edge: None, files: Vec::new(), hidden: false, dirty: true, animating: false, shaped: false,
        note: String::new(),
    })
}

/// Un plantage ne doit pas laisser le PC sans barre : on note la cause, on remet la barre
/// Windows et on relance (sauf deux plantages en moins d'une minute, pour ne pas boucler).
fn survive() {
    std::panic::set_hook(Box::new(|info| {
        let log = home().join("erreur.log");
        let again = std::fs::metadata(&log).and_then(|m| m.modified()).map_or(true, |t| t.elapsed().map_or(true, |d| d.as_secs() > 60));
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&log) {
            use std::io::Write;
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let _ = writeln!(file, "{now} {} {info}", env!("CARGO_PKG_VERSION"));
        }
        unsafe { old_bar(true) };
        if again {
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).arg("--apres-maj").spawn();
            }
        }
    }));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |k: &str| args.iter().find_map(|a| a.strip_prefix(k).map(str::to_string));
    // Essai sans écran : télécharge puis quitte.
    // Essai du convertisseur sans ouvrir la barre : --convertir=fichier --vers=mp3
    if let Some(source) = std::env::args().find_map(|a| a.strip_prefix("--convertir=").map(str::to_string)) {
        let format = FORMATS.iter().copied().find(|f| std::env::args().any(|a| a == format!("--vers={f}"))).unwrap_or("mp3");
        let jobs: dl::Jobs = Default::default();
        dl::convert(source.into(), format, jobs.clone());
        while !jobs.lock().unwrap().iter().all(|j| j.done) {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        if let Some(j) = jobs.lock().unwrap().first() {
            let _ = std::fs::write(std::env::temp_dir().join("convertir.log"), j.error.clone().unwrap_or_else(|| "ok".into()));
        }
        return;
    }
    if let Some(url) = arg("--dl=") {
        let jobs: dl::Jobs = Default::default();
        let _ = dl::start(url, if args.iter().any(|a| a == "--audio") { "mp3" } else { "mp4" }, jobs.clone()).join();
        let j = jobs.lock().unwrap()[0].clone();
        let _ = std::fs::write(home().join("essai.log"), format!("{} {:.0}% erreur={:?}\n", j.label, j.percent, j.error));
        return;
    }
    // Secours : remet la barre Windows.
    if args.iter().any(|a| a == "--restore") {
        unsafe { old_bar(true) };
        return;
    }
    // Lancé par la tâche d'ouverture de session : on respecte le réglage « au démarrage ».
    if args.iter().any(|a| a == "--tache") && !load().startup {
        return;
    }
    if args.iter().any(|a| a == "--apres-maj") {
        std::thread::sleep(Duration::from_secs(3));
    }
    if arg("--shot=").is_none() {
        survive();
    }
    unsafe {
        if let Err(e) = run(arg("--shot="), args.iter().any(|a| a == "--shelf")) {
            old_bar(true);
            let _ = std::fs::write(home().join("erreur.log"), format!("{e:?}"));
        }
    }
}

unsafe fn reveal(docks: &[Dock], shown: Option<Instant>) -> Option<Instant> {
    if shown.is_none() {
        for d in docks {
            let _ = SetWindowDisplayAffinity(d.hwnd, WDA_NONE);
        }
    }
    Some(Instant::now() + Duration::from_secs(4))
}

fn favorites(c: &Config) -> Vec<(String, String)> {
    c.apps.iter().map(|a| (a.name.clone(), a.path.clone())).collect()
}

fn add_app(c: &mut Config, path: &str) -> bool {
    let p = Path::new(path);
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if (ext != "exe" && ext != "lnk") || c.apps.len() >= 12 {
        return false;
    }
    let name = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let exe = match p.file_name() {
        Some(n) if ext == "exe" => n.to_string_lossy().into_owned(),
        _ => format!("{name}.exe"),
    };
    c.apps.push(App { name, path: path.into(), exe });
    true
}

unsafe fn run(shot: Option<String>, shelf: bool) -> windows::core::Result<()> {
    let one = CreateMutexW(None, true, PCWSTR(wide("DockVerreUnique").as_ptr()))?;
    if shot.is_none() && GetLastError() == ERROR_ALREADY_EXISTS {
        return Ok(());
    }
    let _keep = one;
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    OleInitialize(None)?;
    let inst = GetModuleHandleW(None)?;
    let class = wide("DockVerre");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wndproc), hInstance: inst.into(), lpszClassName: PCWSTR(class.as_ptr()),
        hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default()
    };
    RegisterClassW(&wc);

    let mut config = load();
    if shot.is_some() {
        config.reserve = false;
        config.autohide = false;
    }
    let mut sh = Shared { config, running: HashSet::new(), front: String::new(), items: Vec::new(), jobs: Default::default(), audio: false, mode: 0, format: 0, time: clock(), lang: language() };
    let mut docks: Vec<Dock> = Vec::new();
    let mut failure = None;
    for m in monitors() {
        match create(m, &class) {
            Ok(d) => docks.push(d),
            Err(e) => failure = Some(e),
        }
    }
    if let Some(e) = &failure {
        let _ = std::fs::write(home().join("erreur.log"), format!("un ecran sans barre : {e:?}"));
    }
    if docks.is_empty() {
        return Err(failure.unwrap_or_else(windows::core::Error::from_win32));
    }
    sh.items = items(&sh.config.apps, &[], &windows_by_exe());
    sh.running = windows_by_exe().into_iter().map(|w| w.1).collect();
    for d in &mut docks {
        d.shelf_open = shelf;
        if let Some(n) = std::env::args().find_map(|a| a.strip_prefix("--mode=").and_then(|n| n.parse::<usize>().ok())) {
            sh.mode = n;
            d.wide = n == 2;
        }
        d.open = if shelf { 1.0 } else { 0.0 };
        d.reload(&sh.config, &sh.items);
        d.reload_files();
        let _ = ShowWindow(d.hwnd, SW_SHOWNOACTIVATE);
    }
    if shot.is_none() {
        if !home().join("dock.json").exists() {
            save(&sh.config);
            set_startup(sh.config.startup);
        }
        old_bar(false);
    }

    let start = Instant::now();
    let mut last = Instant::now();
    let mut slow = Instant::now();

    let mut panel: Option<settings::Panel> = None;
    let mut sliding = Instant::now();
    let mut menu_open: Option<start::Menu> = None;
    // Évite que le clic qui a fermé le menu le rouvre aussitôt.
    let mut menu_closed = Instant::now();
    let mut popup: Option<(popup::Popup, Option<usize>)> = None;
    let mut popup_closed = Instant::now();
    let mut tested = false;
    // Survol d'une appli : (barre, appli, depuis quand), puis depuis quand la souris est partie.
    let mut hovering: Option<(usize, usize, Instant)> = None;
    let mut shown_for: Option<(usize, usize)> = None;
    let mut left_at: Option<Instant> = None;
    let mut battery_read = Instant::now();
    let mut shown_battery = (String::new(), String::new());
    if shot.is_none() {
        winkey::install(docks[0].hwnd);
    }
    let demo = |k: &str| std::env::args().any(|a| a == k);
    let (test_tray, test_right, test_preview) = (demo("--sous-menu"), demo("--clic-droit"), demo("--apercu"));
    let test_mixer = demo("--melangeur");
    tray::read_battery();
    tray::refresh();
    start::prepare();
    if shot.is_none() {
        update::watch();
    }
    // Contrôle en image : --menu, ou --cherche=mot.
    let wanted = std::env::args().find_map(|a| a.strip_prefix("--cherche=").map(str::to_string));
    if wanted.is_some() || std::env::args().any(|a| a == "--menu") {
        menu_open = start::Menu::open(docks[0].monitor, &class, &favorites(&sh.config)).ok();
        if let (Some(m), Some(q)) = (menu_open.as_mut(), wanted) {
            q.chars().for_each(|c| m.typed(c));
        }
    }
    if std::env::args().any(|a| a == "--reglages") {
        panel = settings::Panel::open(docks[0].monitor, &class, &sh.config).ok();
        if let (Some(p), Some(n)) = (panel.as_mut(), std::env::args().find_map(|a| a.strip_prefix("--onglet=").and_then(|n| n.parse().ok()))) {
            p.tab = n;
            p.selected = 4;
        }
    }
    // Tant que ce délai court, la barre se laisse photographier et son verre est figé.
    let mut shown: Option<Instant> = None;

    loop {
        // Au repos, 20 images par seconde suffisent derrière le verre ; la souris réveille tout de suite.
        let wait = if anim::active() {
            0
        } else if docks.iter().all(|d| d.hidden) {
            25
        } else if docks.iter().any(|d| d.animating) {
            0
        } else if panel.is_some() || menu_open.is_some() || popup.is_some() || preview::open() || docks.iter().any(|d| d.mouse.is_some()) {
            16
        } else {
            30
        };
        MsgWaitForMultipleObjects(None, false, wait, QS_ALLINPUT);
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if !tested && start.elapsed() > Duration::from_millis(1500) {
            tested = true;
            let d = &docks[0];
            if test_tray {
                let r = d.cell(0);
                push(d.hwnd, Event::Up(r.left + 2.0, r.top + 2.0));
                EVENTS.with(|q| q.borrow_mut().insert(0, (d.hwnd.0 as isize, Event::Down(r.left + 2.0, r.top + 2.0))));
            }
            if test_mixer {
                let r = d.cell(5);
                push(d.hwnd, Event::Right(r.left + 2.0, r.top + 2.0));
            }
            if test_right || test_preview {
                let i = sh.items.iter().position(|a| a.exe.eq_ignore_ascii_case("claude.exe")).unwrap_or(0);
                let r = d.slot(&sh.config, i + 2);
                if test_right {
                    push(d.hwnd, Event::Right(r.left + 2.0, r.top + 2.0));
                } else if let Some(a) = sh.items.get(i) {
                    let mine: Vec<HWND> = windows_by_exe().into_iter().filter(|w| belongs(a, &w.1, &w.2)).map(|w| w.0).collect();
                    preview::show(&mine, d.above(r, sh.config.size), d.scale, "spotify");
                }
            }
        }
        let events: Vec<(isize, Event)> = EVENTS.with(|q| q.borrow_mut().drain(..).collect());
        let mut reload = false;
        let mut quit = false;
        for (window, e) in events {
            if let Some((p, app)) = popup.as_mut().filter(|p| p.0.hwnd.0 as isize == window) {
                match e {
                    // Le mélangeur reste ouvert : on tire ses curseurs.
                    Event::Down(x, y) | Event::Move(x, y) | Event::Up(x, y) if matches!(p.kind, popup::Kind::Mixer(_)) => {
                        let popup::Kind::Mixer(m) = &mut p.kind else { continue };
                        match e {
                            Event::Down(..) => m.down(x, y),
                            Event::Move(..) => m.moved(x, y),
                            _ => p.close = m.up(x, y),
                        }
                    }
                    Event::Wheel(_, y, delta) => {
                        if let popup::Kind::Mixer(m) = &mut p.kind {
                            m.wheel(y, delta);
                        }
                    }
                    Event::Move(x, y) => p.over = p.hit(x, y),
                    Event::Leave => {
                        p.over = None;
                        if let popup::Kind::Mixer(m) = &mut p.kind {
                            m.moved(-1.0, -1.0);
                        }
                    }
                    Event::Unfocus if shot.is_none() && !tray::OPEN.load(std::sync::atomic::Ordering::SeqCst) => p.close = true,
                    Event::Quit => p.close = true,
                    Event::Key(0x1B) => p.close = true,
                    Event::Up(x, y) | Event::Right(x, y) => {
                        let right = matches!(e, Event::Right(..));
                        let Some(i) = p.hit(x, y) else { continue };
                        p.close = true;
                        match &p.kind {
                            popup::Kind::Mixer(_) => {}
                            popup::Kind::Tray(list) => {
                                if let Some(icon) = list.get(i) {
                                    let _ = ShowWindow(p.hwnd, SW_HIDE);
                                    tray::press(icon.name.clone(), right);
                                }
                            }
                            popup::Kind::Menu(list) => {
                                let id = list.get(i).map(|c| c.id).unwrap_or(0);
                                let chosen = app.and_then(|i| sh.items.get(i)).cloned();
                                let open_windows = || -> Vec<HWND> {
                                    let Some(a) = &chosen else { return Vec::new() };
                                    windows_by_exe().into_iter().filter(|w| belongs(a, &w.1, &w.2)).map(|w| w.0).collect()
                                };
                                match id {
                                    1 => {
                                        if let Some(i) = app.filter(|&i| i < sh.config.apps.len()) {
                                            sh.config.apps.remove(i);
                                            reload = true;
                                        }
                                    }
                                    2 => {
                                        if panel.is_none() {
                                            panel = settings::Panel::open(p.monitor, &class, &sh.config).ok();
                                            sliding = Instant::now();
                                        }
                                    }
                                    3 => {
                                        if let Some(a) = &chosen {
                                            sh.config.apps.push(a.clone());
                                            reload = true;
                                        }
                                    }
                                    4 => {
                                        if let Some(a) = &chosen {
                                            open(&a.path);
                                        }
                                    }
                                    5 => open_windows().into_iter().for_each(|w| {
                                        let _ = PostMessageW(w, WM_CLOSE, WPARAM(0), LPARAM(0));
                                    }),
                                    6 => open("taskmgr.exe"),
                                    7 => keys(&[VK_LWIN, VIRTUAL_KEY(b'D' as u16)]),
                                    8 => open("ms-settings:"),
                                    9 => quit = true,
                                    n if n >= 100 => {
                                        if let Some(&w) = open_windows().get(n - 100) {
                                            if IsIconic(w).as_bool() {
                                                let _ = ShowWindow(w, SW_RESTORE);
                                            }
                                            let _ = SetForegroundWindow(w);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    _ => {}
                }
                continue;
            }
            if let Some(m) = menu_open.as_mut().filter(|m| m.hwnd.0 as isize == window) {
                match e {
                    Event::Move(x, y) => {
                        // Tirer un fichier trouvé vers une autre appli
                        if let Some(path) = m.moved(x, y) {
                            let _ = ReleaseCapture();
                            drag::file(m.hwnd, Path::new(&path));
                            m.close = true;
                        }
                    }
                    Event::Leave => m.over = start::Act::Nothing,
                    Event::Down(x, y) => m.press(x, y),
                    Event::Up(x, y) => m.click(x, y),
                    Event::Right(x, y) => m.options(x, y),
                    Event::Wheel(_, _, delta) => m.turn(if delta > 0 { -1 } else { 1 }),
                    Event::Char(c) => m.typed(c),
                    Event::Key(k) => m.key(k),
                    Event::Unfocus if shot.is_none() => m.close = true,
                    Event::Quit => m.close = true,
                    _ => {}
                }
                continue;
            }
            if let Some(p) = panel.as_mut().filter(|p| p.hwnd.0 as isize == window) {
                let mut close = false;
                match e {
                    Event::Move(x, y) => {
                        p.over = p.hit(x, y);
                        if let Some(i) = p.drag {
                            let v = settings::slider_value(x, p.columns[i]);
                            *[&mut sh.config.frost, &mut sh.config.tint, &mut sh.config.refraction, &mut sh.config.saturation, &mut sh.config.appear, &mut sh.config.hide_after, &mut sh.config.speed][i] = v;
                            for d in &mut docks {
                                d.g.look = look_of(&sh.config);
                                d.dirty = true;
                            }
                        }
                    }
                    Event::Leave => p.over = settings::Act::Nothing,
                    Event::Char(c) => p.typed(c),
                    Event::Down(x, y) => {
                        if let settings::Act::Slider(i) = p.hit(x, y) {
                            p.drag = Some(i);
                            push(p.hwnd, Event::Move(x, y));
                        }
                        if p.hit(x, y) == settings::Act::Nothing {
                            p.drag_window();
                        }
                    }
                    Event::Up(x, y) => {
                        if p.drag.take().is_some() {
                            save(&sh.config);
                            continue;
                        }
                        use settings::{Act, Flag};
                        if p.hit(x, y) != Act::City {
                            p.keep_city();
                        }
                        let c = &mut sh.config;
                        match p.hit(x, y) {
                            Act::Close => close = true,
                            Act::Tab(n) => {
                                p.tab = n;
                                p.refresh();
                            }
                            Act::Select(n) => p.selected = n,
                            Act::City => p.typing = true,
                            Act::SizePreset(n) => {
                                p.widgets.size[p.selected] = [65.0, 90.0, 120.0][n];
                                wconf::save(&p.widgets);
                            }
                            Act::Skin(n) => {
                                p.widgets.skin[p.selected] = n;
                                wconf::save(&p.widgets);
                            }
                            Act::SkinAll => {
                                p.widgets.skin = [p.widgets.skin[p.selected]; wconf::N];
                                wconf::save(&p.widgets);
                            }
                            Act::DeskStyle(n) => {
                                p.widgets.desk = n;
                                p.widgets.compact = true;
                                wconf::save(&p.widgets);
                            }
                            Act::Widget(n) => {
                                let w = &mut p.widgets;
                                match n {
                                    0..=9 => w.show[n] = !w.show[n],
                                    20..=29 => w.lock[n - 20] = !w.lock[n - 20],
                                    10 => w.compact = !w.compact,
                                    _ => w.icons = !w.icons,
                                }
                                wconf::save(w);
                                // Les widgets ne tournent peut-être pas : on les lance (un seul à la fois).
                                if let Some(exe) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("widgets.exe"))) {
                                    let _ = std::process::Command::new(exe).spawn();
                                }
                            }
                            Act::Quit => quit = true,
                            Act::Wallpaper => {
                                wallpaper(true);
                                p.refresh();
                            }
                            Act::WallpaperOff => {
                                wallpaper(false);
                                p.refresh();
                            }
                            Act::Screen(n) => p.toggle_screen(n),
                            Act::Boot(n) => p.toggle_boot(n),
                            Act::Install(n) => tools::install(n),
                            Act::Size(n) => (c.size, reload) = (n, true),
                            Act::Delay(n) => (c.delay, reload) = (n, true),
                            Act::Remove(i) if i < c.apps.len() => {
                                c.apps.remove(i);
                                reload = true;
                            }
                            Act::Earlier(i) if i > 0 && i < c.apps.len() => {
                                c.apps.swap(i, i - 1);
                                reload = true;
                            }
                            Act::Add => {
                                if let Some(path) = pick_app() {
                                    add_app(c, &path);
                                    reload = true;
                                }
                            }
                            Act::Toggle(f) => {
                                let v = match f {
                                    Flag::AutoHide => &mut c.autohide,
                                    Flag::Anim => &mut c.anim,
                                    Flag::Shadow => &mut c.shadow,
                                    Flag::Second => &mut c.second,
                                    Flag::Reserve => &mut c.reserve,
                                    Flag::Startup => &mut c.startup,
                                    Flag::Clock => &mut c.clock,
                                    Flag::Lang => &mut c.lang,
                                    Flag::Tray => &mut c.tray,
                                    Flag::Follow => &mut c.follow,
                                    Flag::Discord => &mut c.discord,
                                };
                                *v = !*v;
                                reload = true;
                                if f == Flag::Startup {
                                    set_startup(c.startup);
                                }
                                if f == Flag::AutoHide {
                                    sliding = Instant::now();
                                }
                            }
                            _ => {}
                        }
                    }
                    Event::Quit => close = true,
                    _ => {}
                }
                if close {
                    if let Some(mut gone) = panel.take() {
                        gone.keep_city();
                        gone.g.close_capture();
                        anim::close(gone.hwnd, Box::new(gone));
                    }
                    for d in &mut docks {
                        d.dirty = true;
                        d.used = Instant::now();
                    }
                }
                continue;
            }
            let Some(n) = docks.iter().position(|d| d.hwnd.0 as isize == window) else { continue };
            let d = &mut docks[n];
            let hwnd = d.hwnd;
            d.dirty = true;
            match e {
                Event::Move(x, y) => {
                    d.mouse = Some((x, y));
                    // Tirer un fichier de l'étagère vers une autre appli
                    if let Some((sx, sy, Zone::File(i))) = d.down {
                        if (x - sx).abs() + (y - sy).abs() > 6.0 {
                            d.down = None;
                            let _ = ReleaseCapture();
                            if let Some(path) = d.files.get(i).map(|f| f.0.clone()) {
                                drag::file(hwnd, &path);
                            }
                            d.mouse = None;
                        }
                    }
                }
                Event::Leave => d.mouse = None,
                Event::Down(x, y) => d.down = Some((x, y, d.zone(&sh, x, y))),
                Event::Wheel(x, y, delta) => {
                    if d.zone(&sh, x, y) == Zone::Status(5) {
                        keys(&[if delta > 0 { VK_VOLUME_UP } else { VK_VOLUME_DOWN }]);
                    }
                }
                // Clic droit sur le son : le mélangeur aussi.
                Event::Right(x, y) if d.zone(&sh, x, y) == Zone::Status(5) => {
                    d.down = Some((x, y, Zone::Status(5)));
                    push(hwnd, Event::Up(x, y));
                }
                Event::Up(x, y) => {
                    let z = d.zone(&sh, x, y);
                    if d.down.take().map(|p| p.2) != Some(z) {
                        continue;
                    }
                    match z {
                        Zone::Start => {
                            if menu_open.is_none() && menu_closed.elapsed() > Duration::from_millis(250) {
                                d.g.close_capture();
                                menu_open = start::Menu::open(d.monitor, &class, &favorites(&sh.config)).ok();
                            }
                        }
                        // La recherche rapide de rustyfiles.
                        Zone::Search => keys(&[VK_MENU, VK_SPACE]),
                        Zone::App(i) => {
                            if let Some(a) = sh.items.get(i) {
                                activate(a);
                            }
                        }
                        Zone::Shelf => {
                            d.shelf_open = !d.shelf_open;
                            d.note.clear();
                            d.reload_files();
                        }
                        Zone::Status(0) => {
                            if popup.is_none() && popup_closed.elapsed() > Duration::from_millis(250) {
                                let anchor = d.above(d.cell(0), sh.config.size);
                                let list = tray::ICONS.lock().unwrap().clone();
                                d.g.close_capture();
                                popup = popup::Popup::open(d.monitor, &class, anchor, popup::Kind::Tray(list)).ok().map(|p| (p, None));
                                tray::refresh();
                            }
                        }
                        Zone::Status(1) | Zone::Status(2) => tray::read_battery(),
                        Zone::Status(3) => keys(&[VK_LWIN, VK_SPACE]),
                        Zone::Status(4) => keys(&[VK_LWIN, VIRTUAL_KEY(b'A' as u16)]),
                        // Le mélangeur de volume de la barre.
                        Zone::Status(5) => {
                            if popup.is_none() && popup_closed.elapsed() > Duration::from_millis(250) {
                                let anchor = d.above(d.cell(5), sh.config.size);
                                d.g.close_capture();
                                popup = popup::Popup::open(d.monitor, &class, anchor, popup::Kind::Mixer(mixer::Mixer::new())).ok().map(|p| (p, None));
                            }
                        }
                        Zone::Status(6) => keys(&[VK_LWIN, VIRTUAL_KEY(b'N' as u16)]),
                        Zone::Status(_) => {
                            if panel.is_none() {
                                d.g.close_capture();
                                panel = settings::Panel::open(d.monitor, &class, &sh.config).ok();
                                sliding = Instant::now();
                            }
                        }
                        Zone::Paste => {
                            let url = clipboard();
                            let format = match sh.mode {
                                1 => FORMATS[sh.format],
                                _ if sh.audio => "mp3",
                                _ => "mp4",
                            };
                            if sh.mode == 2 {
                                for f in pick_images() {
                                    dl::cut_out(f, sh.jobs.clone());
                                }
                                d.shelf_open = true;
                            } else if !["mp4", "mp3", "wav"].contains(&format) {
                                d.note = "Un lien se convertit en MP4, MP3 ou WAV".into();
                            } else if dl::is_link(&url) {
                                d.note.clear();
                                dl::start(url, format, sh.jobs.clone());
                            } else {
                                d.note = "Copie d'abord un lien (https://…)".into();
                            }
                        }
                        Zone::Kind if sh.mode == 1 => sh.format = (sh.format + 1) % FORMATS.len(),
                        Zone::Kind => sh.audio = !sh.audio,
                        Zone::Tab(i) => {
                            sh.mode = i;
                            d.wide = i == 2;
                            d.note.clear();
                            if i == 2 {
                                dl::warm();
                            }
                        }
                        Zone::Folder => open(&dl::folder().to_string_lossy()),
                        Zone::Cancel(n) => dl::cancel(&sh.jobs, n),
                        Zone::File(i) => {
                            if let Some(f) = d.files.get(i) {
                                open(&f.0.to_string_lossy());
                            }
                        }
                        Zone::Nothing => {}
                    }
                }
                Event::Right(x, y) => {
                    let zone = d.zone(&sh, x, y);
                    let choice = |id: usize, glyph: &'static str, text: String| popup::Choice { id, glyph, text };
                    let mut list = Vec::new();
                    let (anchor, app) = match zone {
                        Zone::App(i) if i < sh.items.len() => {
                            let a = &sh.items[i];
                            for (n, w) in windows_by_exe().into_iter().filter(|w| belongs(a, &w.1, &w.2)).take(6).enumerate() {
                                let mut text = [0u16; 120];
                                let len = GetWindowTextW(w.0, &mut text) as usize;
                                let mut title = String::from_utf16_lossy(&text[..len]);
                                if title.chars().count() > 40 {
                                    title = title.chars().take(39).chain(['…']).collect();
                                }
                                list.push(choice(100 + n, "\u{E737}", title));
                            }
                            let running = !list.is_empty();
                            list.push(choice(4, "\u{E8A7}", if running { "Nouvelle fenêtre".into() } else { format!("Ouvrir {}", a.name) }));
                            if i < sh.config.apps.len() {
                                list.push(choice(1, "\u{E77A}", "Retirer de la barre".into()));
                            } else {
                                list.push(choice(3, "\u{E718}", "Épingler à la barre".into()));
                            }
                            if running {
                                list.push(choice(5, "\u{E711}", "Fermer".into()));
                            }
                            (d.above(d.slot(&sh.config, i + 2), sh.config.size), Some(i))
                        }
                        _ => {
                            list.push(choice(2, "\u{E713}", "Réglages de la barre".into()));
                            list.push(choice(6, "\u{E9D9}", "Gestionnaire des tâches".into()));
                            list.push(choice(7, "\u{E7FB}", "Afficher le bureau".into()));
                            list.push(choice(8, "\u{E770}", "Paramètres de Windows".into()));
                            list.push(choice(9, "\u{E7E8}", "Quitter et remettre la barre Windows".into()));
                            let r = rect(x - 1.0, 0.0, 2.0, 2.0);
                            (d.above(r, sh.config.size), None)
                        }
                    };
                    preview::hide();
                    d.g.close_capture();
                    popup = popup::Popup::open(d.monitor, &class, anchor, popup::Kind::Menu(list)).ok().map(|p| (p, app));
                    d.mouse = None;
                }
                Event::Drop(x, y, files) => {
                    let zone = d.zone(&sh, x, y);
                    // Sur le volet ou son icône : on traite le fichier. Ailleurs sur la barre : on l'épingle.
                    if zone == Zone::Shelf || (d.shelf_open && inside(d.panel.r, x, y)) {
                        for f in files {
                            match sh.mode {
                                1 => dl::convert(f.into(), FORMATS[sh.format], sh.jobs.clone()),
                                2 => dl::cut_out(f.into(), sh.jobs.clone()),
                                _ => d.note = "Choisis « Convertir » ou « Sans fond » pour un fichier".into(),
                            }
                        }
                        d.shelf_open = true;
                    } else {
                        for f in files {
                            reload |= add_app(&mut sh.config, &f);
                        }
                    }
                }
                Event::Quit => quit = true,
                Event::Reveal => shown = reveal(&docks, shown),
                Event::Char(_) | Event::Key(_) | Event::Unfocus => {}
            }
        }
        if update::READY.swap(false, std::sync::atomic::Ordering::SeqCst) {
            // La nouvelle version attend que celle-ci soit partie, puis prend sa place.
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).arg("--apres-maj").spawn();
                quit = true;
            }
        }
        anim::VISIBLE.store(sh.config.discord, std::sync::atomic::Ordering::Relaxed);
        if sh.config.discord || capturing(false) {
            shown = reveal(&docks, shown);
        }
        if shown.is_some_and(|t| Instant::now() > t) {
            shown = None;
            for d in &mut docks {
                let _ = SetWindowDisplayAffinity(d.hwnd, WDA_EXCLUDEFROMCAPTURE);
                d.dirty = true;
            }
        }
        if quit {
            for d in &docks {
                reserve(d.hwnd, d.area, 0, false);
            }
            old_bar(true);
            return Ok(());
        }
        if reload {
            save(&sh.config);
            sh.items = items(&sh.config.apps, &[], &windows_by_exe());
            for d in &mut docks {
                d.reload(&sh.config, &sh.items);
            }
            if let Some(p) = panel.as_mut() {
                p.reload(&sh.config);
            }
        }

        // Deux fois par seconde : applis ouvertes, heure, fichiers, plein écran.
        if slow.elapsed().as_millis() > 500 {
            slow = Instant::now();
            if battery_read.elapsed() > Duration::from_secs(60) {
                battery_read = Instant::now();
                tray::read_battery();
            }
            if shown.is_some() && capturing(true) {
                shown = reveal(&docks, shown);
            }
            let open_now = windows_by_exe();
            let front_window = GetForegroundWindow();
            let front = open_now.iter().find(|w| w.0 == front_window).map(|w| w.1.clone()).unwrap_or_default();
            let list = items(&sh.config.apps, &sh.items, &open_now);
            if list.len() != sh.items.len() || list.iter().zip(&sh.items).any(|(a, b)| a.path != b.path) {
                sh.items = list;
                for d in &mut docks {
                    d.set_items(&sh.config, &sh.items);
                }
            }
            if front != sh.front {
                sh.front = front;
                for d in &mut docks {
                    d.dirty = true;
                }
            }
            let running: HashSet<String> = open_now.into_iter().map(|w| w.1).collect();
            let (time, lang) = (clock(), language());
            let look = look_of(&sh.config);
            let changed = running != sh.running || time != sh.time || lang != sh.lang;
            (sh.running, sh.time, sh.lang) = (running, time, lang);
            // Windows fait parfois revenir son ancienne barre : on la recache.
            if !tray::OPEN.load(std::sync::atomic::Ordering::SeqCst) && shot.is_none() && (autohide_state() & ABS_AUTOHIDE == 0 || taskbars().iter().any(|&h| IsWindowVisible(h).as_bool())) {
                old_bar(false);
            }
            for d in &mut docks {
                let other = !sh.config.second && d.area.left != 0;
                let hide = shot.is_none() && (other || fullscreen(d.monitor));
                if hide != d.hidden {
                    d.hidden = hide;
                    if hide {
                        let _ = ShowWindow(d.hwnd, SW_HIDE);
                        d.g.close_capture();
                    } else {
                        let _ = ShowWindow(d.hwnd, SW_SHOWNOACTIVATE);
                        d.dirty = true;
                    }
                }
                if d.hidden {
                    continue;
                }
                if look != d.g.look {
                    d.g.look = look;
                    d.dirty = true;
                }
                d.dirty |= changed;
                if d.shelf_open {
                    d.reload_files();
                    d.dirty = true;
                }
                // Jamais par-dessus nos propres menus et aperçus.
                let covered = preview::open() || popup.is_some() || menu_open.is_some() || panel.is_some() || anim::active();
                if !covered && !tray::OPEN.load(std::sync::atomic::Ordering::SeqCst) {
                    let _ = SetWindowPos(d.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
            }
        }

        let busy = sh.jobs.lock().unwrap().iter().any(|j| !j.done);
        let dt = last.elapsed().as_secs_f32().min(0.05);
        last = Instant::now();
        let capture = shot.is_some() && start.elapsed().as_millis() > if test_tray || test_right || test_mixer { 4000 } else { 900 };
        for (n, d) in docks.iter_mut().enumerate() {
            if d.hidden {
                continue;
            }
            d.dirty |= busy && d.shelf_open;
            let held = menu_open.as_ref().is_some_and(|m| m.monitor == d.monitor)
                || popup.as_ref().is_some_and(|p| p.0.monitor == d.monitor)
                || (preview::open() && shown_for.is_some_and(|s| s.0 == n))
                || tray::OPEN.load(std::sync::atomic::Ordering::SeqCst) && d.slide < 0.5;
            d.animating = d.step(&sh, dt, held);
            let wants = d.shelf_open || d.open > 0.01;
            if wants != d.shaped {
                d.shaped = wants;
                d.shape();
            }
            // Repliée hors de l'écran : rien à dessiner.
            if d.slide == 1.0 && !d.animating && !capture {
                continue;
            }
            if (shown.is_none() && panel.as_ref().map(|p| p.monitor) != Some(d.monitor) && menu_open.as_ref().map(|m| m.monitor) != Some(d.monitor) && popup.as_ref().map(|p| p.0.monitor) != Some(d.monitor) && d.g.grab()) || d.animating || d.dirty || capture {
                d.render(&sh, shot.is_some());
                // En mode contrôle, l'image est lue avant d'être présentée.
                match &shot {
                    Some(path) if capture => {
                        let _ = d.g.dc.EndDraw(None, None);
                        d.g.save_png(&path.replace(".png", &format!("-{n}.png")))?;
                    }
                    _ => d.g.end(),
                }
                d.dirty = shot.is_some();
            }
        }
        // Une image par rafraîchissement de l'écran pendant les animations.
        anim::tick();
        if anim::active() || docks.iter().any(|d| d.animating) {
            let _ = DwmFlush();
        }
        if let Some(p) = panel.as_mut() {
            if !sh.config.discord {
                p.g.grab();
            }
            // L'aperçu montre la disparition en boucle quand elle est activée.
            let slide = if sh.config.autohide {
                let t = sliding.elapsed().as_secs_f32() % 3.2;
                ((t - 1.4) * 4.0).clamp(0.0, 1.0) - ((t - 2.8) * 4.0).clamp(0.0, 1.0)
            } else {
                0.0
            };
            match &shot {
                Some(path) if capture => p.draw(&sh.config, slide, Some(&path.replace(".png", "-menu.png")))?,
                _ => p.draw(&sh.config, slide, None)?,
            }
        }
        // La batterie vient d'être lue ou a changé : on refait la place et on redessine.
        let level = (tray::BATTERY.lock().unwrap().clone(), tray::HEADSET.lock().unwrap().clone());
        if level != shown_battery {
            shown_battery = level;
            for d in &mut docks {
                d.layout(&sh.config, sh.items.len());
                d.dirty = true;
            }
        }
        // Touche Windows : notre menu, sur l'écran où est la souris ; la barre vient avec lui.
        if winkey::PRESSED.swap(false, std::sync::atomic::Ordering::SeqCst) {
            if let Some(m) = menu_open.as_mut() {
                m.close = true;
            } else {
                let mut at = POINT::default();
                let _ = GetCursorPos(&mut at);
                let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
                let n = docks.iter().position(|d| d.monitor == monitor).unwrap_or(0);
                preview::hide();
                if let Some((p, _)) = popup.as_mut() {
                    p.g.close_capture();
                    p.close = true;
                }
                docks[n].g.close_capture();
                menu_open = start::Menu::open(docks[n].monitor, &class, &favorites(&sh.config)).ok();
            }
        }
        winkey::typing(menu_open.is_some());
        for t in winkey::take() {
            if let Some(m) = menu_open.as_mut() {
                match t {
                    winkey::Typed::Char(c) => m.typed(c),
                    winkey::Typed::Key(k) => m.key(k),
                }
            }
        }
        // Les icônes viennent d'être relues : le sous-menu ouvert se met à jour.
        if tray::FRESH.swap(false, std::sync::atomic::Ordering::SeqCst) {
            if let Some((p, _)) = popup.as_mut() {
                let list = tray::ICONS.lock().unwrap().clone();
                if matches!(&p.kind, popup::Kind::Tray(old) if old.len() != list.len()) {
                    let (monitor, anchor) = (p.monitor, p.anchor);
                    let _ = DestroyWindow(p.hwnd);
                    popup = popup::Popup::open(monitor, &class, anchor, popup::Kind::Tray(list)).ok().map(|p| (p, None));
                    if let Some((p, _)) = &popup {
                        anim::skip(p.hwnd);
                    }
                }
            }
        }
        // Le mélangeur suit les applis qui commencent ou arrêtent de faire du son.
        let grown = popup.as_mut().and_then(|(p, _)| match &mut p.kind {
            popup::Kind::Mixer(m) => (m.stale() && m.refresh()).then_some((p.hwnd, p.monitor, p.anchor)),
            _ => None,
        });
        if let Some((old, monitor, anchor)) = grown {
            let _ = DestroyWindow(old);
            popup = popup::Popup::open(monitor, &class, anchor, popup::Kind::Mixer(mixer::Mixer::new())).ok().map(|p| (p, None));
            if let Some((p, _)) = &popup {
                anim::skip(p.hwnd);
            }
        }
        if let Some((p, _)) = popup.as_mut() {
            // Un clic à côté ferme le menu, même s'il n'a plus le clavier.
            let pressed = GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0;
            if pressed && shot.is_none() {
                let (mut at, mut r) = (POINT::default(), RECT::default());
                let _ = GetCursorPos(&mut at);
                let _ = GetWindowRect(p.hwnd, &mut r);
                let inside = at.x >= r.left && at.x < r.right && at.y >= r.top && at.y < r.bottom;
                if !inside && p.opened.elapsed() > Duration::from_millis(300) {
                    p.close = true;
                }
            }
            if p.close {
                if let Some((mut gone, _)) = popup.take() {
                    gone.g.close_capture();
                    anim::close(gone.hwnd, Box::new(gone));
                }
                popup_closed = Instant::now();
                for d in &mut docks {
                    d.dirty = true;
                }
            } else {
                if !sh.config.discord {
                    p.g.grab();
                }
                match &shot {
                    Some(path) if capture => p.draw(Some(&path.replace(".png", "-menu-barre.png")))?,
                    _ => p.draw(None)?,
                }
            }
        }

        // Aperçu des fenêtres : après un instant sur une appli ouverte.
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let under = docks.iter().enumerate().find_map(|(n, d)| match d.over {
            Zone::App(i) if d.mouse.is_some() => Some((n, i)),
            _ => None,
        });
        if popup.is_some() || menu_open.is_some() || panel.is_some() {
            preview::hide();
            hovering = None;
        } else if let Some((n, i)) = under {
            left_at = None;
            if hovering.map(|h| (h.0, h.1)) != Some((n, i)) {
                hovering = Some((n, i, Instant::now()));
            }
            let wait = if preview::open() { 120 } else { 350 };
            let due = hovering.is_some_and(|h| h.2.elapsed() > Duration::from_millis(wait));
            if due && (shown_for != Some((n, i)) || !preview::open()) {
                shown_for = Some((n, i));
                let d = &docks[n];
                if let Some(a) = sh.items.get(i) {
                    let mine: Vec<HWND> = windows_by_exe().into_iter().filter(|w| belongs(a, &w.1, &w.2)).map(|w| w.0).collect();
                    let anchor = d.above(d.slot(&sh.config, i + 2), sh.config.size);
                    let stem = a.exe.to_lowercase().trim_end_matches(".exe").to_string();
                    preview::show(&mine, anchor, d.scale, &stem);
                }
            }
        } else if preview::open() && !test_preview {
            hovering = None;
            if preview::contains(cursor) {
                left_at = None;
            } else if left_at.get_or_insert_with(Instant::now).elapsed() > Duration::from_millis(280) {
                preview::hide();
                left_at = None;
            }
        } else {
            hovering = None;
        }

        if let Some(m) = menu_open.as_mut() {
            let pressed = GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0;
            if pressed && shot.is_none() && m.opened.elapsed() > Duration::from_millis(300) {
                let (mut at, mut r) = (POINT::default(), RECT::default());
                let _ = GetCursorPos(&mut at);
                let _ = GetWindowRect(m.hwnd, &mut r);
                if at.x < r.left || at.x >= r.right || at.y < r.top || at.y >= r.bottom {
                    m.close = true;
                }
            }
            if m.close {
                if let Some(mut gone) = menu_open.take() {
                    gone.g.close_capture();
                    anim::close(gone.hwnd, Box::new(gone));
                }
                menu_closed = Instant::now();
                for d in &mut docks {
                    d.dirty = true;
                }
            } else {
                if !sh.config.discord {
                    m.g.grab();
                }
                match &shot {
                    Some(path) if capture => m.draw(Some(&path.replace(".png", "-demarrer.png")))?,
                    _ => m.draw(None)?,
                }
            }
        }
        if capture {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod reglages_de_base {
    #[test]
    fn visible_sur_discord_meme_apres_une_ancienne_installation() {
        let neuf: super::Config = serde_json::from_str("{\"apps\":[]}").unwrap();
        let ancien: super::Config = serde_json::from_str("{\"apps\":[],\"discord\":false}").unwrap();
        let coupe: super::Config = serde_json::from_str("{\"apps\":[],\"visible\":false}").unwrap();
        assert!(neuf.discord && ancien.discord && !coupe.discord);
    }
}

#[cfg(test)]
mod petit_ecran {
    #[test]
    fn la_barre_ne_passe_jamais_sous_les_infos() {
        // grand écran : rien ne change
        assert_eq!(super::fit(10, 46.0, 1920.0, 320.0), 1.0);
        // portable 1920 à 150 % avec beaucoup d'applis : 1280 points
        let k = super::fit(20, 46.0, 1280.0, 320.0);
        assert!(k < 1.0 && 23.0 * 46.0 * k + 26.0 <= 1280.0 - 320.0 - 20.0);
    }
}
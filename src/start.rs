//! Le menu Démarrer : tes applis, la recherche d'applis et de fichiers, et l'alimentation.
use crate::calc::Order;
use crate::gfx::{color, rect, wide, Gfx, Pane};
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use windows::core::{GUID, PCWSTR, PWSTR};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Gdi::*;
use windows::core::Interface;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const W: f32 = 700.0;
pub const H: f32 = 712.0;
const COLS: usize = 6;
const ROWS: usize = 2;

#[derive(Clone)]
struct Entry {
    name: String,
    path: String,
    detail: String,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Act {
    Item(usize),
    Recent(usize),
    Folder(usize),
    /// Épingler ou détacher : (vrai = un fichier, numéro)
    Pin(bool, usize),
    Hide(bool, usize),
    /// 0 verrouiller, 1 veille, 2 redémarrer, 3 éteindre
    Power(usize),
    Place(usize),
    /// Ligne du clic droit : 0 ouvrir, 1 emplacement, 2 épingler, 3 administrateur,
    /// 4 ouvrir avec, 5 copier le fichier, 6 copier le chemin, 7 propriétés, 8 désinstaller
    Menu(usize),
    Nothing,
}

/// Un vrai fichier sur le disque (pas une appli du magasin Windows).
fn on_disk(path: &str) -> bool {
    !path.starts_with("shell:") && std::path::Path::new(path).exists()
}

/// Une ligne qui n'est ni une appli ni un fichier : un calcul, une recherche internet.
fn virtual_line(path: &str) -> bool {
    path.starts_with("calc:") || path.starts_with("order:") || path.starts_with("https://")
}

fn obey(order: &str) {
    let Some((what, minutes)) = order.split_once(':') else { return };
    let minutes: u64 = minutes.parse().unwrap_or(0);
    let shutdown = |args: &[&str]| {
        let _ = Command::new("shutdown.exe").args(args).creation_flags(0x0800_0000).spawn();
    };
    match what {
        "timer" => *crate::calc::ALARM.lock().unwrap() = (minutes > 0).then(|| std::time::Instant::now() + std::time::Duration::from_secs(minutes * 60)),
        "off" => shutdown(&["/s", "/t", &(minutes * 60).to_string()]),
        _ => shutdown(&["/a"]),
    }
}

/// Proposer « administrateur » : les programmes et les applis de bureau (pas celles du magasin).
fn can_elevate(path: &str) -> bool {
    if path.starts_with("shell:AppsFolder\\") {
        return !path.contains('!');
    }
    let low = path.to_lowercase();
    on_disk(path) && [".exe", ".lnk", ".bat", ".cmd", ".msi"].iter().any(|e| low.ends_with(e))
}

unsafe fn elevated(path: &str) {
    let (verb, file) = (wide("runas"), wide(path));
    // Refuser la demande de Windows ne fait simplement rien.
    ShellExecuteW(None, PCWSTR(verb.as_ptr()), PCWSTR(file.as_ptr()), None, None, SW_SHOWNORMAL);
}

unsafe fn open_with(path: &str) {
    let file = wide(path);
    let info = OPENASINFO { pcszFile: PCWSTR(file.as_ptr()), pcszClass: PCWSTR::null(), oaifInFlags: OAIF_EXEC };
    let _ = SHOpenWithDialog(None, &info);
}

unsafe fn properties(path: &str) {
    let file = wide(path);
    let _ = SHObjectProperties(None, SHOP_FILEPATH, PCWSTR(file.as_ptr()), None);
}

/// Un fichier tel que « Coller » l'attend dans l'explorateur (liste de fichiers de Windows).
fn file_list(path: &str) -> Vec<u8> {
    // en-tête : début de la liste, point (x, y), zone, texte en 16 bits
    let mut out: Vec<u8> = [20u32, 0, 0, 0, 1].iter().flat_map(|n| n.to_le_bytes()).collect();
    out.extend(path.encode_utf16().chain([0, 0]).flat_map(u16::to_le_bytes));
    out
}

/// `format` : 13 = texte, 15 = fichiers.
unsafe fn copy(format: u32, bytes: &[u8]) {
    if OpenClipboard(None).is_err() {
        return;
    }
    let _ = EmptyClipboard();
    if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) {
        let to = GlobalLock(memory) as *mut u8;
        if !to.is_null() {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), to, bytes.len());
            let _ = GlobalUnlock(memory);
            let _ = SetClipboardData(format, HANDLE(memory.0));
        }
    }
    let _ = CloseClipboard();
}

/// Ouvre le dossier du fichier, avec le fichier sélectionné.
pub unsafe fn reveal(path: &str) {
    let name = wide(path);
    let item = ILCreateFromPathW(PCWSTR(name.as_ptr()));
    if !item.is_null() {
        let _ = SHOpenFolderAndSelectItems(item, None, 0);
        ILFree(Some(item));
    }
}

const PLACES: [(&str, &str, &str); 4] = [
    ("\u{E896}", "Téléchargements", "shell:Downloads"),
    ("\u{E8A5}", "Documents", "shell:Personal"),
    ("\u{EB9F}", "Images", "shell:My Pictures"),
    ("\u{E713}", "Paramètres", "ms-settings:"),
];
const POWER: [(&str, &str); 4] = [("\u{E72E}", "Verrouiller"), ("\u{E708}", "Veille"), ("\u{E72C}", "Redémarrer"), ("\u{E7E8}", "Éteindre")];

type Found = Arc<Mutex<(String, Vec<String>)>>;

pub struct Menu {
    pub hwnd: HWND,
    pub monitor: HMONITOR,
    pub g: Gfx,
    pub close: bool,
    apps: Vec<Entry>,
    icons: HashMap<String, Option<ID2D1Bitmap1>>,
    hits: Vec<(D2D_RECT_F, Act)>,
    pub over: Act,
    query: String,
    selected: usize,
    armed: Option<usize>,
    ask: Sender<String>,
    found: Found,
    /// Applis de la grille : épinglées, puis les plus utilisées.
    mine: Vec<Entry>,
    recent: Vec<Entry>,
    folders: Vec<Entry>,
    choices: Choices,
    /// Les flèches du clavier ont servi : on montre la case choisie.
    keys: bool,
    pub opened: std::time::Instant,
    /// Clic droit ouvert : (x, y, chemin)
    context: Option<(f32, f32, String)>,
    /// Bouton enfoncé sur un fichier : de quoi le faire glisser.
    held: Option<(f32, f32, String)>,
}

/// Ce que tu as épinglé ou retiré du menu (menu.txt : « + chemin » ou « - chemin »).
#[derive(Default)]
struct Choices {
    pins: Vec<String>,
    hidden: Vec<String>,
}

fn choices_file() -> std::path::PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("menu.txt"))).unwrap_or_default()
}

impl Choices {
    fn load() -> Choices {
        let mut c = Choices::default();
        for line in std::fs::read_to_string(choices_file()).unwrap_or_default().lines() {
            match line.split_at_checked(2) {
                Some(("+ ", p)) => c.pins.push(p.to_string()),
                Some(("- ", p)) => c.hidden.push(p.to_string()),
                _ => {}
            }
        }
        c
    }

    fn save(&self) {
        let text: String = self.pins.iter().map(|p| format!("+ {p}\n")).chain(self.hidden.iter().map(|p| format!("- {p}\n"))).collect();
        let _ = std::fs::write(choices_file(), text);
    }
}

fn rot13(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'a'..='z' => (((c as u8 - b'a' + 13) % 26) + b'a') as char,
            'A'..='Z' => (((c as u8 - b'A' + 13) % 26) + b'A') as char,
            _ => c,
        })
        .collect()
}

/// « {GUID}\\dossier\\appli.exe » devient un vrai chemin.
unsafe fn real_path(name: &str) -> Option<String> {
    let path = if let Some(rest) = name.strip_prefix('{') {
        let (id, tail) = rest.split_once('}')?;
        if id.len() != 36 || !id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
            return None;
        }
        let folder = SHGetKnownFolderPath(&GUID::from(id), KF_FLAG_DEFAULT, None).ok()?;
        let base = folder.to_string().ok();
        CoTaskMemFree(Some(folder.0 as *const _));
        format!("{}{}", base?, tail)
    } else {
        name.to_string()
    };
    (path.to_lowercase().ends_with(".exe") && std::path::Path::new(&path).is_file()).then_some(path)
}

/// Les applis que tu utilises le plus, d'après le compteur que Windows tient déjà.
unsafe fn most_used(all: &[Entry]) -> Vec<Entry> {
    let key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\UserAssist\\{CEBFF5CD-ACE2-4F4F-9178-9926F41749EA}\\Count");
    let mut hkey = HKEY::default();
    if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
        return Vec::new();
    }
    let mut scored: Vec<(f32, String)> = Vec::new();
    for i in 0.. {
        let mut name = [0u16; 600];
        let mut len = name.len() as u32;
        let mut data = [0u8; 100];
        let mut size = data.len() as u32;
        let status = RegEnumValueW(hkey, i, PWSTR(name.as_mut_ptr()), &mut len, None, None, Some(data.as_mut_ptr()), Some(&mut size));
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status.is_err() || size < 16 {
            continue;
        }
        let word = |at: usize| u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) as f32;
        // Temps passé devant l'appli (minutes) et nombre d'ouvertures.
        let score = word(12) / 60_000.0 + word(4) * 3.0;
        if score > 0.0 {
            scored.push((score, rot13(&String::from_utf16_lossy(&name[..len as usize]))));
        }
    }
    let _ = RegCloseKey(hkey);
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let junk = ["explorer", "screensketch", "setup", "install", "unins", "update", "dock-verre", "msiexec", "crash", "searchhost", "startmenu", "shellexperience", "lockapp", "consent", "pickerhost", "snippingtool", "applicationframe", "openwith", "rundll32", "dllhost"];
    let mut list: Vec<Entry> = Vec::new();
    for (_, id) in scored {
        let low = id.to_lowercase();
        if junk.iter().any(|j| low.contains(j)) {
            continue;
        }
        let known = all.iter().find(|a| a.path.strip_prefix("shell:AppsFolder\\").is_some_and(|p| p.eq_ignore_ascii_case(&id)));
        let entry = match known {
            Some(e) => e.clone(),
            None => {
                let Some(path) = real_path(&id) else { continue };
                let stem = std::path::Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                // Si l'appli est installée sous un nom lisible, on le reprend.
                let name = all.iter().find(|a| a.name.eq_ignore_ascii_case(&stem)).map(|a| a.name.clone()).unwrap_or(stem);
                Entry { name, path, detail: "Application".into() }
            }
        };
        if !list.iter().any(|e| e.name.eq_ignore_ascii_case(&entry.name)) {
            list.push(entry);
        }
        if list.len() == 40 {
            break;
        }
    }
    list
}

/// Les dossiers d'où viennent le plus souvent tes derniers fichiers.
fn top_folders(files: &[Entry]) -> Vec<Entry> {
    let mut count: Vec<(usize, String)> = Vec::new();
    for f in files {
        let Some((folder, _)) = f.path.rsplit_once('\\') else { continue };
        if folder.to_lowercase().contains("\\appdata\\") {
            continue;
        }
        match count.iter_mut().find(|c| c.1 == folder) {
            Some(c) => c.0 += 1,
            None => count.push((1, folder.to_string())),
        }
    }
    count.sort_by(|a, b| b.0.cmp(&a.0));
    count
        .into_iter()
        .take(4)
        .map(|(_, path)| Entry { name: path.rsplit('\\').next().unwrap_or("").to_string(), path, detail: String::new() })
        .collect()
}

/// Un fichier qu'on a envie de retrouver (pas un journal ni un fichier technique).
fn useful(path: &str) -> bool {
    const KINDS: [&str; 30] = ["mp4", "mov", "mkv", "png", "jpg", "jpeg", "webp", "gif", "psd", "pdf", "docx", "xlsx", "pptx", "txt", "md", "mp3", "wav", "flp", "blend", "rbxl", "rbxlx", "zip", "rar", "7z", "py", "html", "csv", "svg", "aep", "prproj"];
    path.rsplit_once('.').is_some_and(|(_, e)| KINDS.contains(&e.to_lowercase().as_str()))
}

/// Les derniers fichiers ouverts, d'après la liste de Windows.
unsafe fn recent() -> Vec<Entry> {
    let Some(folder) = std::env::var_os("APPDATA").map(|a| std::path::PathBuf::from(a).join("Microsoft\\Windows\\Recent")) else { return Vec::new() };
    let Ok(dir) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut links: Vec<_> = dir
        .flatten()
        .filter(|f| f.path().extension().is_some_and(|e| e == "lnk"))
        .filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path())))
        .collect();
    links.sort_by(|a, b| b.0.cmp(&a.0));
    let Ok(link) = CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER) else { return Vec::new() };
    let Ok(file) = link.cast::<IPersistFile>() else { return Vec::new() };
    let mut list = Vec::new();
    for (_, path) in links.into_iter().take(80) {
        let name = wide(&path.to_string_lossy());
        if file.Load(PCWSTR(name.as_ptr()), STGM_READ).is_err() {
            continue;
        }
        let mut target = [0u16; 520];
        if link.GetPath(&mut target, std::ptr::null_mut(), 0).is_err() {
            continue;
        }
        let target = String::from_utf16_lossy(&target[..target.iter().position(|&c| c == 0).unwrap_or(0)]);
        // Fichiers seulement, pas les dossiers ni les disques débranchés.
        if target.starts_with("\\\\") || !useful(&target) || !std::path::Path::new(&target).is_file() {
            continue;
        }
        let (folder, name) = target.rsplit_once('\\').unwrap_or(("", &target));
        let detail = folder.rsplit('\\').next().unwrap_or("").to_string();
        list.push(Entry { name: name.to_string(), path: target.clone(), detail });
        if list.len() == 30 {
            break;
        }
    }
    list
}

/// Prend le clavier, même quand une autre appli était devant.
pub unsafe fn focus(hwnd: HWND) {
    let _ = SetForegroundWindow(hwnd);
    let front = GetForegroundWindow();
    if front != hwnd {
        let other = GetWindowThreadProcessId(front, None);
        let me = GetCurrentThreadId();
        let _ = AttachThreadInput(me, other, true);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
        let _ = AttachThreadInput(me, other, false);
    }
}

fn short(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        text.chars().take(max - 1).chain(['…']).collect()
    } else {
        text.to_string()
    }
}

/// Toutes les applis installées, telles que Windows les liste.
unsafe fn installed() -> Vec<Entry> {
    let mut list = Vec::new();
    let take = |p: windows::core::PWSTR| {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    };
    let Ok(folder) = SHGetKnownFolderItem::<_, IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) else { return list };
    let Ok(items) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else { return list };
    loop {
        let mut one = [None];
        let mut got = 0u32;
        if items.Next(&mut one, Some(&mut got)).is_err() || got == 0 {
            break;
        }
        let Some(item) = one[0].take() else { break };
        let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).map(take).unwrap_or_default();
        let id = item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING).map(take).unwrap_or_default();
        let low = name.to_lowercase();
        let noise = ["uninstall", "à propos", "a propos", "about ", "désinstall", "readme", "help", "aide ", "documentation", "website", "site web", "release notes", "manual"];
        if name.is_empty() || id.starts_with("http") || noise.iter().any(|n| low.contains(n)) {
            continue;
        }
        list.push(Entry { name, path: format!("shell:AppsFolder\\{id}"), detail: "Application".into() });
    }
    list.sort_by_key(|e| e.name.to_lowercase());
    list
}

/// Tes applis épinglées en tête, puis toutes les autres.
fn with_favorites(mine: &[(String, String)], all: Vec<Entry>) -> Vec<Entry> {
    let mut list: Vec<Entry> = mine.iter().map(|(name, path)| Entry { name: name.clone(), path: path.clone(), detail: "Appli".into() }).collect();
    let extra: Vec<Entry> = all.into_iter().filter(|a| !list.iter().any(|m| m.name.eq_ignore_ascii_case(&a.name))).collect();
    list.extend(extra);
    list
}

/// Ce qui est long à lire est gardé en mémoire : le menu s'ouvre alors tout de suite.
static CACHE: std::sync::Mutex<Option<(Vec<Entry>, Vec<Entry>)>> = std::sync::Mutex::new(None);
type Pixels = Option<(u32, u32, Vec<u8>)>;
static PIXELS: std::sync::Mutex<Option<HashMap<String, Pixels>>> = std::sync::Mutex::new(None);

fn icon_only(path: &str) -> bool {
    !path.contains(":\\") || path.starts_with("shell:")
}

fn cached_pixels(path: &str) -> Pixels {
    if let Some(p) = PIXELS.lock().unwrap().get_or_insert_with(HashMap::new).get(path) {
        return p.clone();
    }
    let p = unsafe { crate::gfx::pixels(path, 96, icon_only(path)) };
    PIXELS.lock().unwrap().get_or_insert_with(HashMap::new).insert(path.to_string(), p.clone());
    p
}

/// Relit les applis et les derniers fichiers en arrière-plan (au lancement, puis après chaque ouverture).
pub fn prepare() {
    std::thread::spawn(|| unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let apps = installed();
        let files = recent();
        let used = most_used(&apps);
        for e in used.iter().take(COLS * ROWS).chain(files.iter().take(8)) {
            cached_pixels(&e.path);
        }
        *CACHE.lock().unwrap() = Some((apps, files));
        CoUninitialize();
    });
}

/// Ce que la recherche montre : les sons d'abord, puis les vidéos, puis les images, projets et programmes.
/// Le reste (code, fichiers techniques) n'apparaît pas.
const SEARCHED: [(&str, usize); 3] = [
    ("ext:wav;mp3;flac;m4a;aac;ogg;opus;aif;aiff;mid;flp", 5),
    ("ext:mp4;mov;mkv;webm;avi", 9),
    ("ext:png;jpg;jpeg;webp;gif;svg;psd;blend;prproj;aep;rbxl;rbxlx;exe;lnk", 9),
];

/// Recherche de fichiers par Everything, dans un fil à part.
fn searcher() -> (Sender<String>, Found) {
    let (ask, rx) = channel::<String>();
    let found: Found = Default::default();
    let out = found.clone();
    std::thread::spawn(move || {
        // Everything doit tourner (en arrière-plan) pour répondre aux recherches.
        if let Some(path) = ["C:\\Program Files\\Everything\\Everything.exe", "C:\\Program Files (x86)\\Everything\\Everything.exe"]
            .iter()
            .find(|p| std::path::Path::new(p).exists())
        {
            let _ = Command::new(path).arg("-startup").spawn();
        }
        while let Ok(mut q) = rx.recv() {
            while let Ok(newer) = rx.try_recv() {
                q = newer;
            }
            let mut hits = Vec::new();
            if q.chars().count() >= 2 {
                let out_file = std::env::temp_dir().join("dock-verre-recherche.txt");
                for (kinds, most) in SEARCHED {
                    let mut c = Command::new(crate::tools::find("es.exe").unwrap_or_else(|| "es.exe".into()));
                    c.arg("-n").arg(most.min(9 - hits.len()).to_string());
                    c.args(["-sort", "date-modified-descending", "!C:\\Windows\\", "!\\AppData\\", "!\\$Recycle.Bin\\", "!\\node_modules\\", "!C:\\ProgramData\\", "!\\."]);
                    c.arg(kinds).args(q.split_whitespace());
                    c.arg("-export-txt").arg(&out_file).creation_flags(0x0800_0000);
                    let _ = std::fs::remove_file(&out_file);
                    if c.status().is_ok_and(|s| s.success()) {
                        let text = std::fs::read_to_string(&out_file).unwrap_or_default();
                        hits.extend(text.trim_start_matches('\u{feff}').lines().filter(|l| !l.is_empty()).map(str::to_string));
                        // les sons s'affichent sans attendre les vidéos et les images
                        *out.lock().unwrap() = (q.clone(), hits.clone());
                    }
                    if hits.len() >= 9 {
                        break;
                    }
                }
            }
            *out.lock().unwrap() = (q, hits);
        }
    });
    (ask, found)
}

impl Menu {
    pub unsafe fn open(monitor: HMONITOR, class: &[u16], mine: &[(String, String)]) -> windows::core::Result<Menu> {
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let s = dx as f32 / 96.0;
        let m = info.rcMonitor;
        let (w, h) = ((W * s) as i32, (H * s) as i32);
        let (x, y) = (m.left + (m.right - m.left - w) / 2, m.bottom - h - (70.0 * s) as i32);
        let window = RECT { left: x, top: y, right: x + w, bottom: y + h };
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            PCWSTR(class.as_ptr()), PCWSTR(wide("Menu Démarrer").as_ptr()), WS_POPUP,
            x, y, w, h, None, None, GetModuleHandleW(None)?, None,
        )?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (s * 1000.0) as isize);
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let g = Gfx::new(hwnd, window, monitor, (m.left, m.top), s)?;
        let (ask, found) = searcher();
        let mut menu = Menu {
            hwnd, monitor, g, close: false, apps: with_favorites(mine, CACHE.lock().unwrap().as_ref().map(|c| c.0.clone()).unwrap_or_else(|| installed())), icons: HashMap::new(), hits: Vec::new(), over: Act::Nothing,
            query: String::new(), selected: 0, armed: None, ask, found, keys: false, opened: std::time::Instant::now(), context: None, held: None,
            mine: Vec::new(), recent: Vec::new(), folders: Vec::new(), choices: Choices::load(),
        };
        menu.arrange(mine);
        crate::anim::open(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOW);
        focus(hwnd);
        prepare();
        Ok(menu)
    }

    /// Remplit la grille et les fichiers : tes épingles d'abord.
    unsafe fn arrange(&mut self, bar: &[(String, String)]) {
        let used = most_used(&self.apps);
        let files = CACHE.lock().unwrap().as_ref().map(|c| c.1.clone()).unwrap_or_else(|| recent());
        self.folders = top_folders(&files);
        let entry = |path: &String| -> Entry {
            self.apps.iter().chain(&used).find(|e| e.path == *path).cloned().unwrap_or_else(|| {
                let name = path.rsplit('\\').next().unwrap_or(path).to_string();
                let folder = path.rsplit('\\').nth(1).unwrap_or("").to_string();
                Entry { name, path: path.clone(), detail: folder }
            })
        };
        let is_app = |p: &str| p.starts_with("shell:") || p.to_lowercase().ends_with(".exe") || p.to_lowercase().ends_with(".lnk");
        let mut apps: Vec<Entry> = self.choices.pins.iter().filter(|p| is_app(p)).map(entry).collect();
        let spare = bar.iter().map(|(name, path)| Entry { name: name.clone(), path: path.clone(), detail: "Application".into() });
        for e in used.clone().into_iter().chain(spare) {
            if !apps.iter().any(|a| a.name.eq_ignore_ascii_case(&e.name)) && !self.choices.hidden.contains(&e.path) {
                apps.push(e);
            }
        }
        apps.truncate(COLS * ROWS);
        let mut docs: Vec<Entry> = self.choices.pins.iter().filter(|p| !is_app(p)).map(entry).collect();
        for e in files {
            if !docs.iter().any(|d| d.path == e.path) && !self.choices.hidden.contains(&e.path) {
                docs.push(e);
            }
        }
        docs.truncate(8);
        self.mine = apps;
        self.recent = docs;
    }

    /// Le chemin de l'appli ou du fichier sous la souris.
    fn under(&self, x: f32, y: f32) -> Option<String> {
        match self.hit(x, y) {
            Act::Item(i) | Act::Pin(false, i) => self.shown().get(i).map(|e| e.path.clone()),
            Act::Recent(i) | Act::Pin(true, i) => self.recent.get(i).map(|e| e.path.clone()),
            _ => None,
        }
    }

    /// Clic droit : ouvrir, montrer dans l'explorateur, épingler.
    pub fn options(&mut self, x: f32, y: f32) {
        self.context = None;
        self.held = None;
        self.context = self.under(x, y).filter(|p| !virtual_line(p)).map(|p| (x, y, p));
    }

    pub fn press(&mut self, x: f32, y: f32) {
        self.held = if self.context.is_some() { None } else { self.under(x, y).filter(|p| on_disk(p)).map(|p| (x, y, p)) };
    }

    /// Souris déplacée ; rend le fichier à faire glisser quand on a assez tiré.
    pub fn moved(&mut self, x: f32, y: f32) -> Option<String> {
        self.over = self.hit(x, y);
        let (from_x, from_y, _) = self.held.as_ref()?;
        if (x - from_x).abs() + (y - from_y).abs() <= 6.0 {
            return None;
        }
        self.held.take().map(|h| h.2)
    }

    fn toggle(&mut self, path: String) {
        match self.choices.pins.iter().position(|p| *p == path) {
            Some(i) => {
                self.choices.pins.remove(i);
            }
            None => {
                self.choices.hidden.retain(|p| *p != path);
                self.choices.pins.push(path);
            }
        }
        self.choices.save();
        unsafe { self.arrange(&[]) };
    }

    fn remove(&mut self, path: String) {
        self.choices.pins.retain(|p| *p != path);
        self.choices.hidden.push(path);
        self.choices.save();
        unsafe { self.arrange(&[]) };
    }

    /// Ce qui est listé quand on tape : les applis qui collent, puis les fichiers.
    fn results(&self) -> Vec<Entry> {
        let q = self.query.to_lowercase();
        let mut apps: Vec<Entry> = self.apps.iter().filter(|a| a.name.to_lowercase().contains(&q)).cloned().collect();
        apps.sort_by_key(|a| !a.name.to_lowercase().starts_with(&q));
        apps.truncate(4);
        let found = self.found.lock().unwrap();
        for path in &found.1 {
            let (folder, name) = path.rsplit_once('\\').unwrap_or(("", path));
            apps.push(Entry { name: name.to_string(), path: path.clone(), detail: folder.to_string() });
        }
        apps.truncate(8);
        let typed = self.query.trim();
        if let Some(order) = crate::calc::order(typed) {
            let (name, path, detail) = match order {
                Order::Timer(0) => ("Arrêter le minuteur".to_string(), "order:timer:0".to_string(), "Entrée pour arrêter"),
                Order::Timer(m) => (format!("Minuteur de {m} min"), format!("order:timer:{m}"), "Entrée pour lancer : le temps restant s'affiche sous l'heure"),
                Order::Off(m) => (format!("Éteindre le PC dans {m} min"), format!("order:off:{m}"), "Les applis seront fermées. Pour changer d'avis : « annuler extinction »"),
                Order::KeepOn => ("Annuler l'extinction".to_string(), "order:keep:0".to_string(), "Entrée pour annuler"),
            };
            apps.insert(0, Entry { name, path, detail: detail.into() });
            apps.truncate(8);
        } else if let Some(value) = crate::calc::compute(typed) {
            apps.insert(0, Entry { name: format!("= {value}"), path: format!("calc:{value}"), detail: "Entrée pour copier le résultat".into() });
            apps.truncate(8);
        } else if apps.is_empty() && !typed.is_empty() {
            apps.push(Entry { name: format!("Chercher « {typed} » sur internet"), path: crate::calc::web(typed), detail: "Internet".into() });
        }
        apps
    }

    fn shown(&self) -> Vec<Entry> {
        if self.query.is_empty() {
            self.mine.clone()
        } else {
            self.results()
        }
    }

    pub fn hit(&self, x: f32, y: f32) -> Act {
        self.hits
            .iter()
            .rev()
            .find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
            .map(|h| h.1)
            .unwrap_or(Act::Nothing)
    }

    fn open_item(&mut self, i: usize) {
        if let Some(e) = self.shown().get(i) {
            if let Some(value) = e.path.strip_prefix("calc:") {
                unsafe { copy(13, &value.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<u8>>()) };
            } else if let Some(order) = e.path.strip_prefix("order:") {
                obey(order);
            } else {
                unsafe { crate::open(&e.path) };
            }
            self.close = true;
        }
    }

    pub fn click(&mut self, x: f32, y: f32) {
        self.held = None;
        if let Some((_, _, path)) = self.context.take() {
            match self.hit(x, y) {
                Act::Menu(0) => unsafe {
                    crate::open(&path);
                    self.close = true;
                },
                Act::Menu(1) => unsafe {
                    reveal(&path);
                    self.close = true;
                },
                Act::Menu(2) => self.toggle(path),
                Act::Menu(n) => unsafe {
                    match n {
                        3 => elevated(&path),
                        4 => open_with(&path),
                        5 => copy(15, &file_list(&path)),
                        6 => copy(13, &path.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<u8>>()),
                        // La page des applis de Windows : c'est là que la désinstallation se confirme.
                        8 => crate::open("ms-settings:appsfeatures"),
                        _ => properties(&path),
                    }
                    self.close = true;
                },
                // cliquer à côté ferme seulement le petit menu
                _ => {}
            }
            return;
        }
        match self.hit(x, y) {
            Act::Item(i) => self.open_item(i),
            Act::Folder(i) => {
                if let Some(e) = self.folders.get(i) {
                    unsafe { crate::open(&e.path) };
                    self.close = true;
                }
            }
            Act::Pin(file, i) | Act::Hide(file, i) => {
                let hide = matches!(self.hit(x, y), Act::Hide(..));
                let list = if file { self.recent.clone() } else { self.shown() };
                if let Some(e) = list.get(i) {
                    if hide {
                        self.remove(e.path.clone());
                    } else {
                        self.toggle(e.path.clone());
                    }
                }
            }
            Act::Recent(i) => {
                if let Some(e) = self.recent.get(i) {
                    unsafe { crate::open(&e.path) };
                    self.close = true;
                }
            }
            Act::Place(i) => {
                unsafe { crate::open(PLACES[i].2) };
                self.close = true;
            }
            // Redémarrer et éteindre demandent un second clic.
            Act::Power(i) if i >= 2 && self.armed != Some(i) => self.armed = Some(i),
            Act::Power(i) => {
                let (program, args): (&str, &[&str]) = match i {
                    0 => ("rundll32.exe", &["user32.dll,LockWorkStation"]),
                    1 => ("rundll32.exe", &["powrprof.dll,SetSuspendState", "0,1,0"]),
                    2 => ("shutdown.exe", &["/r", "/t", "0"]),
                    _ => ("shutdown.exe", &["/s", "/t", "0"]),
                };
                let _ = Command::new(program).args(args).creation_flags(0x0800_0000).spawn();
                self.close = true;
            }
            Act::Menu(_) => {}
            Act::Nothing => self.armed = None,
        }
    }

    pub fn turn(&mut self, _step: i32) {}

    pub fn typed(&mut self, c: char) {
        self.context = None;
        if c == '\u{8}' {
            self.query.pop();
        } else if !c.is_control() {
            self.query.push(c);
        } else {
            return;
        }
        self.selected = 0;
        let _ = self.ask.send(self.query.clone());
    }

    pub fn key(&mut self, vk: u16) {
        match vk {
            0x1B if self.context.is_some() => self.context = None,
            0x1B => self.close = true,
            0x0D => self.open_item(self.selected),
            0x25..=0x28 => {
                let step = match vk {
                    0x25 => -1,
                    0x27 => 1,
                    0x26 => -(if self.query.is_empty() { COLS as i32 } else { 1 }),
                    _ => if self.query.is_empty() { COLS as i32 } else { 1 },
                };
                let last = self.shown().len().saturating_sub(1) as i32;
                if self.keys || !self.query.is_empty() {
                    self.selected = (self.selected as i32 + step).clamp(0, last) as usize;
                }
                self.keys = true;
            }
            0x21 => self.turn(-1),
            0x22 => self.turn(1),
            _ => {}
        }
    }

    unsafe fn icon(&mut self, path: &str) -> Option<ID2D1Bitmap1> {
        if !self.icons.contains_key(path) {
            let b = cached_pixels(path).and_then(|(w, h, data)| self.g.bitmap(w, h, &data));
            self.icons.insert(path.to_string(), b);
        }
        self.icons[path].clone()
    }

    pub unsafe fn draw(&mut self, save: Option<&str>) -> windows::core::Result<()> {
        let shown = self.shown();
        let icons: Vec<_> = shown.iter().map(|e| self.icon(&e.path)).collect();
        let recent = self.recent.clone();
        // Le curseur clignote dans la recherche : on voit qu'on peut taper.
        let blink = self.opened.elapsed().as_millis() / 530 % 2 == 0;
        let thumbs: Vec<_> = recent.iter().map(|e| self.icon(&e.path)).collect();
        let back = Pane { r: rect(0.0, 0.0, W, H), radius: 24.0 };
        self.g.begin(&[(&back, 1.0)], save.is_some());
        self.hits.clear();
        let white = |a: f32| color(1.0, 1.0, 1.0, a);
        let accent = color(0.36, 0.66, 1.0, 1.0);
        let g = &self.g;
        g.fill(back.r, 24.0, color(0.075, 0.078, 0.095, 0.76));
        g.stroke(rect(0.5, 0.5, W - 1.0, H - 1.0), 24.0, white(0.13), 1.0);

        let field = rect(24.0, 22.0, W - 48.0, 46.0);
        g.fill(field, 23.0, white(0.09));
        g.stroke(field, 23.0, white(if self.query.is_empty() { 0.10 } else { 0.28 }), 1.0);
        g.glyph("\u{E721}", rect(field.left + 12.0, field.top, 30.0, 46.0), 15.0, white(0.65));
        let (text, alpha) = if self.query.is_empty() { ("Chercher une appli ou un fichier", 0.42) } else { (self.query.as_str(), 0.97) };
        g.text(text, rect(field.left + 50.0, field.top, W - 140.0, 46.0), 15.0, false, false, white(alpha));
        if blink {
            let at = if self.query.is_empty() { field.left + 46.0 } else { field.left + 52.0 + self.query.chars().count() as f32 * 7.6 };
            g.fill(rect(at.min(field.right - 20.0), field.top + 13.0, 1.6, 20.0), 0.8, accent);
        }

        // Apparition en cascade : chaque partie arrive un peu après la précédente.
        let age = self.opened.elapsed().as_secs_f32();
        let slide = |delay: f32| {
            let t = ((age - delay * 0.35) / 0.16).clamp(0.0, 1.0);
            (1.0 - (1.0 - (1.0 - t).powi(3))) * 26.0
        };
        let fade = |delay: f32| ((age - delay * 0.35) / 0.1).clamp(0.0, 1.0);
        if self.query.is_empty() {
            let (dy, a) = (slide(0.03), fade(0.03));
            g.text("Tes applis", rect(36.0, 84.0 + dy, 200.0, 24.0), 13.0, true, false, white(0.92 * a));
            g.text("clic droit : options", rect(W - 200.0, 84.0 + dy, 164.0, 24.0), 11.0, false, false, white(0.32 * a));
            for (i, e) in shown.iter().enumerate() {
                let dy = slide(0.04 + (i % COLS) as f32 * 0.018 + (i / COLS) as f32 * 0.04);
                let x = 26.0 + (i % COLS) as f32 * 108.0;
                let y = 112.0 + (i / COLS) as f32 * 96.0 + dy;
                let r = rect(x, y, 106.0, 92.0);
                let over = matches!(self.over, Act::Item(n) | Act::Pin(false, n) | Act::Hide(false, n) if n == i);
                if over || (self.keys && self.selected == i) {
                    g.fill(r, 14.0, white(0.11));
                }
                if let Some(b) = &icons[i] {
                    let lift = if over { 3.0 } else { 0.0 };
                    g.image(b, rect(x + 30.0, y + 10.0 - lift, 46.0, 46.0));
                }
                g.text(&short(&e.name, 16), rect(x, y + 62.0, 106.0, 22.0), 11.5, false, true, white(0.90));
                self.hits.push((r, Act::Item(i)));
                let pinned = self.choices.pins.contains(&e.path);
                if pinned {
                    g.fill(rect(x + 8.0, y + 8.0, 6.0, 6.0), 3.0, accent);
                }
                if over {
                    for (act, left, glyph) in [(Act::Pin(false, i), x + 4.0, if pinned { "\u{E77A}" } else { "\u{E718}" }), (Act::Hide(false, i), x + 80.0, "\u{E711}")] {
                        let b = rect(left, y + 4.0, 22.0, 22.0);
                        g.fill(b, 11.0, white(if self.over == act { 0.30 } else { 0.14 }));
                        g.glyph(glyph, b, 10.0, white(0.95));
                        self.hits.push((b, act));
                    }
                }
            }

            let (dy, a) = (slide(0.12), fade(0.12));
            g.text("Tes dossiers", rect(36.0, 314.0 + dy, 240.0, 24.0), 13.0, true, false, white(0.92 * a));
            for (i, e) in self.folders.iter().enumerate() {
                let r = rect(28.0 + i as f32 * 162.0, 342.0 + dy, 156.0, 38.0);
                g.fill(r, 11.0, white(if self.over == Act::Folder(i) { 0.16 } else { 0.07 } * a));
                g.glyph("\u{E8B7}", rect(r.left + 8.0, r.top, 22.0, 38.0), 13.0, color(0.98, 0.78, 0.36, a));
                g.text(&short(&e.name, 17), rect(r.left + 36.0, r.top, 116.0, 38.0), 12.0, false, false, white(0.9 * a));
                self.hits.push((r, Act::Folder(i)));
            }

            let dy = slide(0.18);
            let a = fade(0.18);
            g.text("Tes fichiers", rect(36.0, 394.0 + dy, 240.0, 24.0), 13.0, true, false, white(0.92 * a));
            for (i, e) in recent.iter().enumerate() {
                let dy = slide(0.18 + (i / 2) as f32 * 0.03);
                let x = 28.0 + (i % 2) as f32 * 324.0;
                let y = 422.0 + (i / 2) as f32 * 54.0 + dy;
                let r = rect(x, y, 320.0, 50.0);
                let over = matches!(self.over, Act::Recent(n) | Act::Pin(true, n) | Act::Hide(true, n) if n == i);
                if over {
                    g.fill(r, 12.0, white(0.11));
                }
                if let Some(b) = &thumbs[i] {
                    g.image(b, rect(x + 8.0, y + 6.0, 38.0, 38.0));
                }
                let room = if over { 26 } else { 34 };
                g.text(&short(&e.name, room), rect(x + 56.0, y + 6.0, 250.0, 20.0), 12.5, false, false, white(0.94));
                g.text(&short(&e.detail, 36), rect(x + 56.0, y + 26.0, 250.0, 18.0), 11.0, false, false, white(0.45));
                self.hits.push((r, Act::Recent(i)));
                let pinned = self.choices.pins.contains(&e.path);
                if pinned {
                    g.fill(rect(x + 2.0, y + 22.0, 5.0, 5.0), 2.5, accent);
                }
                if over {
                    for (act, left, glyph) in [(Act::Pin(true, i), x + 262.0, if pinned { "\u{E77A}" } else { "\u{E718}" }), (Act::Hide(true, i), x + 290.0, "\u{E711}")] {
                        let b = rect(left, y + 13.0, 24.0, 24.0);
                        g.fill(b, 12.0, white(if self.over == act { 0.30 } else { 0.12 }));
                        g.glyph(glyph, b, 10.0, white(0.95));
                        self.hits.push((b, act));
                    }
                }
            }
        } else {
            for (i, e) in shown.iter().enumerate() {
                let r = rect(24.0, 84.0 + i as f32 * 62.0, W - 48.0, 58.0);
                if self.selected == i || self.over == Act::Item(i) {
                    g.fill(r, 14.0, white(if self.selected == i { 0.12 } else { 0.08 }));
                }
                if self.selected == i {
                    g.fill(rect(r.left + 2.0, r.top + 16.0, 3.0, 26.0), 1.5, accent);
                }
                if virtual_line(&e.path) {
                    let glyph = match e.path.split(':').next() {
                        Some("calc") => "\u{E8EF}",
                        Some("order") if e.path.starts_with("order:timer") => "\u{E916}",
                        Some("order") => "\u{E7E8}",
                        _ => "\u{E774}",
                    };
                    g.glyph(glyph, rect(r.left + 14.0, r.top + 9.0, 40.0, 40.0), 20.0, white(0.9));
                } else if let Some(b) = &icons[i] {
                    g.image(b, rect(r.left + 14.0, r.top + 9.0, 40.0, 40.0));
                }
                g.text(&short(&e.name, 68), rect(r.left + 68.0, r.top + 9.0, W - 150.0, 22.0), 13.5, false, false, white(0.96));
                let start = e.detail.chars().count().saturating_sub(82);
                let detail: String = e.detail.chars().skip(start).collect();
                g.text(&detail, rect(r.left + 68.0, r.top + 31.0, W - 150.0, 18.0), 11.0, false, false, white(0.45));
                self.hits.push((r, Act::Item(i)));
            }
            if shown.is_empty() {
                g.text("Rien trouvé", rect(0.0, 140.0, W, 30.0), 13.0, false, true, white(0.55));
            }
        }

        g.line(0.0, H - 66.0, W, H - 66.0, white(0.09), 1.0);
        let user = std::env::var("USERNAME").unwrap_or_default();
        let face = rect(28.0, H - 50.0, 34.0, 34.0);
        g.fill(face, 17.0, color(0.85, 0.47, 0.34, 1.0));
        g.text(&user.chars().take(1).collect::<String>().to_uppercase(), face, 14.0, true, true, white(1.0));
        g.text(&user, rect(72.0, H - 50.0, 150.0, 34.0), 13.0, false, false, white(0.92));

        for (i, (glyph, _, _)) in PLACES.iter().enumerate() {
            let r = rect(W - 420.0 + i as f32 * 44.0, H - 52.0, 38.0, 38.0);
            if self.over == Act::Place(i) {
                g.fill(r, 19.0, white(0.14));
            }
            g.glyph(glyph, r, 15.0, white(0.88));
            self.hits.push((r, Act::Place(i)));
        }
        g.line(W - 228.0, H - 46.0, W - 228.0, H - 20.0, white(0.14), 1.0);
        for (i, (glyph, _)) in POWER.iter().enumerate() {
            let r = rect(W - 210.0 + i as f32 * 46.0, H - 52.0, 38.0, 38.0);
            if self.armed == Some(i) {
                g.fill(r, 19.0, color(0.85, 0.27, 0.3, 0.95));
            } else if self.over == Act::Power(i) {
                g.fill(r, 19.0, white(0.14));
            }
            g.glyph(glyph, r, 15.0, white(0.90));
            self.hits.push((r, Act::Power(i)));
        }
        // La petite explication, juste au-dessus des boutons.
        let hint = match (self.armed, self.over) {
            (Some(i), _) => Some((format!("Reclique pour {}", POWER[i].1.to_lowercase()), W - 210.0 + i as f32 * 46.0)),
            (None, Act::Power(i)) => Some((POWER[i].1.to_string(), W - 210.0 + i as f32 * 46.0)),
            (None, Act::Place(i)) => Some((PLACES[i].1.to_string(), W - 420.0 + i as f32 * 44.0)),
            _ => None,
        };
        if let Some((text, x)) = hint {
            let wide = text.chars().count() as f32 * 7.0 + 22.0;
            let r = rect((x + 19.0 - wide / 2.0).min(W - wide - 8.0), H - 84.0, wide, 24.0);
            g.fill(r, 8.0, color(0.05, 0.05, 0.07, 0.94));
            g.text(&text, r, 11.5, false, true, white(0.95));
        }
        if let Some((x, y, path)) = &self.context {
            let pinned = self.choices.pins.contains(path);
            let mut lines = vec![(0, "\u{E8E5}", "Ouvrir")];
            if can_elevate(path) {
                lines.push((3, "\u{E7EF}", "Ouvrir en tant qu'administrateur"));
            }
            if on_disk(path) {
                if std::path::Path::new(path).is_file() && !can_elevate(path) {
                    lines.push((4, "\u{E7AC}", "Ouvrir avec…"));
                }
                lines.push((1, "\u{E838}", "Ouvrir l'emplacement du fichier"));
                lines.push((5, "\u{E8C8}", "Copier"));
                lines.push((6, "\u{E71B}", "Copier le chemin"));
                lines.push((7, "\u{E946}", "Propriétés"));
            }
            let low = path.to_lowercase();
            if path.starts_with("shell:AppsFolder\\") || low.ends_with(".exe") || low.ends_with(".lnk") {
                lines.push((8, "\u{E74D}", "Désinstaller…"));
            }
            lines.push((2, if pinned { "\u{E77A}" } else { "\u{E718}" }, if pinned { "Détacher" } else { "Épingler" }));
            let (w, h) = (276.0, lines.len() as f32 * 36.0 + 12.0);
            let (x, y) = (x.min(W - w - 8.0), y.min(H - h - 8.0));
            let back = rect(x, y, w, h);
            g.fill(back, 12.0, color(0.11, 0.115, 0.14, 0.98));
            g.stroke(back, 12.0, white(0.18), 1.0);
            // tout ce qui est dessous ne réagit plus
            self.hits.clear();
            for (i, (n, glyph, text)) in lines.into_iter().enumerate() {
                let r = rect(x + 6.0, y + 6.0 + i as f32 * 36.0, w - 12.0, 34.0);
                if self.over == Act::Menu(n) {
                    g.fill(r, 8.0, white(0.13));
                }
                g.glyph(glyph, rect(r.left + 6.0, r.top, 24.0, 34.0), 13.0, white(0.85));
                g.text(text, rect(r.left + 40.0, r.top, w - 58.0, 34.0), 13.0, false, false, white(0.96));
                self.hits.push((r, Act::Menu(n)));
            }
        }
        match save {
            Some(path) => {
                let _ = self.g.dc.EndDraw(None, None);
                self.g.save_png(path)?;
            }
            None => self.g.end(),
        }
        Ok(())
    }
}
#[cfg(test)]
mod clic_droit {
    use super::*;

    #[test]
    fn un_fichier_copie_est_une_liste_de_fichiers_windows() {
        let bytes = file_list("C:\\a.txt");
        assert_eq!(bytes[..4], 20u32.to_le_bytes()[..]);
        assert_eq!(bytes[16..20], 1u32.to_le_bytes()[..]);
        assert_eq!(bytes.len(), 20 + ("C:\\a.txt".len() + 2) * 2);
        assert!(bytes.ends_with(&[0, 0, 0, 0]));
    }

    #[test]
    fn administrateur_seulement_pour_ce_qui_se_lance() {
        assert!(can_elevate("shell:AppsFolder\\{6D809377}\\Notepad++\\notepad++.exe"));
        assert!(!can_elevate("shell:AppsFolder\\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"));
        assert!(!can_elevate("shell:Downloads"));
    }
}

//! Widgets de bureau en « papier déchiré » : heure, Claude, musique et contenu du bureau.
//! Ils restent sous les autres fenêtres, se déplacent à la souris et retiennent leur place.
#![windows_subsystem = "windows"]

#[path = "../wconf.rs"]
mod wconf;

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::core::{w, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Media::Control::*;
use windows::Storage::Streams::DataReader;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::{GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{CreateMutexW, GetSystemTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, SetFocus, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn home() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default()
}

// ---------------------------------------------------------------- réglages

const NAMES: [&str; N] = ["Heure", "Claude", "Musique", "Bureau", "Météo", "Calendrier", "PC", "Notes", "Tâches", "Minuteur"];

/// Taille d'un widget avant le réglage « Taille ».
fn dims(kind: usize, conf: &wconf::Conf, open: bool) -> (f32, f32) {
    match (kind, conf.compact) {
        (0, false) => (330.0, 170.0),
        (1, false) => (330.0, 250.0),
        (2, false) => (330.0, 190.0),
        (0, true) => (210.0, 104.0),
        (1, true) => (264.0, 100.0),
        (2, true) => (320.0, 92.0),
        (7, _) => (280.0, 250.0),
        (8, _) => (270.0, 230.0),
        (9, _) => (230.0, 120.0),
        (3, true) if !open && conf.desk == 1 => (316.0, 100.0),
        (3, true) if !open && conf.desk == 2 => (240.0, 232.0),
        (3, true) if !open => (190.0, 66.0),
        (3, _) => (600.0, 440.0),
        (4, _) => (290.0, 104.0),
        (5, _) => (270.0, 252.0),
        _ => (230.0, 108.0),
    }
}
const HOUR: usize = 0;
const CLAUDE: usize = 1;
const MUSIC: usize = 2;
const DESK: usize = 3;
const WEATHER: usize = 4;
const CALENDAR: usize = 5;
const SYSTEM: usize = 6;
const NOTES: usize = 7;
const TASKS: usize = 8;
const TIMER: usize = 9;
use wconf::N;

#[derive(Clone, Copy)]
struct Place {
    x: i32,
    y: i32,
}

fn load_places(defaults: [Place; N]) -> [Place; N] {
    let mut p = defaults;
    let text = std::fs::read_to_string(home().join("widgets.txt")).unwrap_or_default();
    for (i, line) in text.lines().take(N).enumerate() {
        let v: Vec<i32> = line.split(' ').filter_map(|n| n.parse().ok()).collect();
        if v.len() >= 2 {
            p[i] = Place { x: v[0], y: v[1] };
        }
    }
    p
}

// ---------------------------------------------------------------- consommation de Claude

#[derive(Default, Clone)]
struct Usage {
    /// jetons envoyés et reçus (hors relecture du cache), du plus ancien jour à aujourd'hui
    days: [u64; 7],
    out_today: u64,
    cache_today: u64,
    hours5: u64,
    ready: bool,
}

static USAGE: Mutex<Option<Usage>> = Mutex::new(None);

/// « 2026-12-26T18:04:11.123Z » en secondes depuis 1970.
fn unix(t: &str) -> Option<i64> {
    let n = |a: usize, b: usize| t.get(a..b)?.parse::<i64>().ok();
    let (y, m, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468;
    Some(days * 86400 + n(11, 13)? * 3600 + n(14, 16)? * 60 + n(17, 19)?)
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Décalage de l'heure locale, en secondes.
fn offset() -> i64 {
    let mut z = TIME_ZONE_INFORMATION::default();
    let kind = unsafe { GetTimeZoneInformation(&mut z) };
    let extra = match kind {
        2 => z.DaylightBias,
        _ => z.StandardBias,
    };
    -((z.Bias + extra) as i64) * 60
}

fn transcripts(dir: &std::path::Path, since: SystemTime, out: &mut Vec<PathBuf>, depth: u32) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let path = e.path();
        let Ok(meta) = e.metadata() else { continue };
        if meta.is_dir() {
            if depth < 4 {
                transcripts(&path, since, out, depth + 1);
            }
        } else if path.extension().is_some_and(|x| x == "jsonl") && meta.modified().is_ok_and(|m| m > since) {
            out.push(path);
        }
    }
}

/// Lit les journaux de Claude Code de ce PC (rien n'est envoyé nulle part).
fn watch_usage() {
    std::thread::spawn(|| {
        let root = PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join(".claude").join("projects");
        let mut seen: HashMap<PathBuf, u64> = HashMap::new();
        // identifiant du message -> (heure, envoyé, reçu, cache relu)
        let mut messages: HashMap<String, (i64, u64, u64, u64)> = HashMap::new();
        loop {
            let mut files = Vec::new();
            transcripts(&root, SystemTime::now() - Duration::from_secs(8 * 86400), &mut files, 0);
            for f in files {
                let start = *seen.get(&f).unwrap_or(&0);
                let Ok(mut file) = std::fs::File::open(&f) else { continue };
                if file.seek(SeekFrom::Start(start)).is_err() {
                    continue;
                }
                let mut bytes = Vec::new();
                if file.read_to_end(&mut bytes).is_err() {
                    continue;
                }
                // On ne garde que les lignes terminées.
                let Some(end) = bytes.iter().rposition(|&b| b == b'\n') else { continue };
                seen.insert(f, start + end as u64 + 1);
                for line in bytes[..end].split(|&b| b == b'\n') {
                    let Ok(text) = std::str::from_utf8(line) else { continue };
                    if !text.contains("\"usage\"") {
                        continue;
                    }
                    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { continue };
                    let (Some(id), Some(time)) = (v["message"]["id"].as_str(), v["timestamp"].as_str().and_then(unix)) else { continue };
                    let u = &v["message"]["usage"];
                    let n = |k: &str| u[k].as_u64().unwrap_or(0);
                    messages.insert(
                        id.to_string(),
                        (time, n("input_tokens") + n("cache_creation_input_tokens"), n("output_tokens"), n("cache_read_input_tokens")),
                    );
                }
            }
            let shift = offset();
            let today = (now() + shift).div_euclid(86400);
            let mut u = Usage { ready: true, ..Default::default() };
            for &(time, sent, received, cached) in messages.values() {
                let back = today - (time + shift).div_euclid(86400);
                if (0..7).contains(&back) {
                    u.days[6 - back as usize] += sent + received;
                }
                if back == 0 {
                    u.out_today += received;
                    u.cache_today += cached;
                }
                if now() - time < 5 * 3600 {
                    u.hours5 += sent + received;
                }
            }
            *USAGE.lock().unwrap() = Some(u);
            refresh(CLAUDE);
            std::thread::sleep(Duration::from_secs(90));
        }
    });
}

fn short(n: u64) -> String {
    match n {
        1_000_000.. => format!("{:.1} M", n as f64 / 1e6).replace('.', ","),
        1_000.. => format!("{} k", n / 1000),
        _ => n.to_string(),
    }
}

// ---------------------------------------------------------------- musique

#[derive(Default, Clone)]
struct Track {
    title: String,
    artist: String,
    app: String,
    playing: bool,
    cover: Vec<u8>,
}

static TRACK: Mutex<Option<Track>> = Mutex::new(None);

fn manager() -> Option<GlobalSystemMediaTransportControlsSessionManager> {
    GlobalSystemMediaTransportControlsSessionManager::RequestAsync().ok()?.get().ok()
}

fn session(manager: &GlobalSystemMediaTransportControlsSessionManager) -> Option<GlobalSystemMediaTransportControlsSession> {
    let sessions = manager.GetSessions().ok()?;
    let spotify = (0..sessions.Size().ok()?)
        .filter_map(|i| sessions.GetAt(i).ok())
        .find(|s| s.SourceAppUserModelId().is_ok_and(|a| a.to_string().to_lowercase().contains("spotify")));
    spotify.or_else(|| manager.GetCurrentSession().ok())
}

fn read_track(manager: &GlobalSystemMediaTransportControlsSessionManager) -> Option<Track> {
    let s = session(manager)?;
    let p = s.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
    let playing = s.GetPlaybackInfo().ok()?.PlaybackStatus().ok()? == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
    let cover = (|| {
        let stream = p.Thumbnail().ok()?.OpenReadAsync().ok()?.get().ok()?;
        let size = stream.Size().ok()? as u32;
        if size == 0 || size > 8_000_000 {
            return None;
        }
        let reader = DataReader::CreateDataReader(&stream).ok()?;
        reader.LoadAsync(size).ok()?.get().ok()?;
        let mut bytes = vec![0u8; size as usize];
        reader.ReadBytes(&mut bytes).ok()?;
        Some(bytes)
    })()
    .unwrap_or_default();
    Some(Track {
        title: p.Title().ok()?.to_string(),
        artist: p.Artist().map(|a| a.to_string()).unwrap_or_default(),
        app: s.SourceAppUserModelId().map(|a| a.to_string()).unwrap_or_default(),
        playing,
        cover,
    })
}

fn watch_music() {
    std::thread::spawn(|| unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let mut last = String::new();
        // Une seule connexion pour toute la vie du programme : en redemander une chaque seconde
        // accumule des abonnés côté Windows, et la consommation monte au fil des heures.
        let mut link = None;
        loop {
            if link.is_none() {
                link = manager();
            }
            let t = link.as_ref().and_then(read_track);
            let key = t.as_ref().map(|t| format!("{}|{}|{}|{}", t.title, t.artist, t.playing, t.cover.len())).unwrap_or_default();
            if key != last {
                last = key;
                *TRACK.lock().unwrap() = t;
                refresh(MUSIC);
            }
            std::thread::sleep(Duration::from_millis(1000));
        }
    });
}

fn spotify() {
    unsafe {
        ShellExecuteW(None, w!("open"), w!("spotify:"), None, None, SW_SHOWNORMAL);
    }
    // puis on attend sa fenêtre pour la mettre en grand, devant le reste
    std::thread::spawn(|| unsafe {
        for _ in 0..60 {
            std::thread::sleep(Duration::from_millis(150));
            let mut found = HWND::default();
            let _ = EnumWindows(Some(is_spotify), LPARAM(&mut found as *mut HWND as isize));
            if !found.0.is_null() {
                let _ = ShowWindow(found, SW_MAXIMIZE);
                let _ = SetForegroundWindow(found);
                break;
            }
        }
    });
}

unsafe extern "system" fn is_spotify(h: HWND, out: LPARAM) -> BOOL {
    if !IsWindowVisible(h).as_bool() || GetWindowTextLengthW(h) == 0 {
        return TRUE;
    }
    let mut id = 0u32;
    GetWindowThreadProcessId(h, Some(&mut id));
    let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) else { return TRUE };
    let mut path = [0u16; 520];
    let mut len = path.len() as u32;
    let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, windows::core::PWSTR(path.as_mut_ptr()), &mut len).is_ok();
    let _ = CloseHandle(process);
    if ok && String::from_utf16_lossy(&path[..len as usize]).to_lowercase().ends_with("\\spotify.exe") {
        *(out.0 as *mut HWND) = h;
        return FALSE;
    }
    TRUE
}

fn command(which: usize) {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if let Some(s) = manager().as_ref().and_then(session) {
            let _ = match which {
                0 => s.TrySkipPreviousAsync().and_then(|a| a.get()),
                1 => s.TryTogglePlayPauseAsync().and_then(|a| a.get()),
                _ => s.TrySkipNextAsync().and_then(|a| a.get()),
            };
        }
    });
}

// ---------------------------------------------------------------- météo et état du PC

#[derive(Default, Clone)]
struct Weather {
    city: String,
    now: i64,
    low: i64,
    high: i64,
    tomorrow: i64,
    sky: &'static str,
}

static WEATHER_NOW: Mutex<Option<Weather>> = Mutex::new(None);
static CPU: AtomicIsize = AtomicIsize::new(0);
static RAM: AtomicIsize = AtomicIsize::new(0);

/// Lit une réponse JSON avec curl (fourni avec Windows). `q` : couples « nom=valeur ».
fn fetch(url: &str, q: &[String]) -> Option<serde_json::Value> {
    use std::os::windows::process::CommandExt;
    let mut c = std::process::Command::new("curl.exe");
    c.args(["-sS", "--max-time", "15", "--proto", "=https", "-G"]);
    for p in q {
        c.arg("--data-urlencode").arg(p);
    }
    let out = c.arg("--url").arg(url).creation_flags(0x0800_0000).output().ok()?;
    serde_json::from_slice(&out.stdout).ok()
}

fn sky(code: i64) -> &'static str {
    match code {
        0 => "Ciel dégagé",
        1 | 2 => "Quelques nuages",
        3 => "Couvert",
        45 | 48 => "Brouillard",
        51..=67 | 80..=82 => "Pluie",
        71..=77 | 85 | 86 => "Neige",
        95..=99 => "Orage",
        _ => "",
    }
}

/// Seul le nom de la ville écrit dans ville.txt est envoyé (service gratuit open-meteo).
fn weather(city: &str) -> Option<Weather> {
    let place = fetch("https://geocoding-api.open-meteo.com/v1/search", &[format!("name={city}"), "count=1".into(), "language=fr".into()])?;
    let p = &place["results"][0];
    let w = fetch("https://api.open-meteo.com/v1/forecast", &[
        format!("latitude={}", p["latitude"].as_f64()?),
        format!("longitude={}", p["longitude"].as_f64()?),
        "current=temperature_2m,weather_code".into(),
        "daily=temperature_2m_max,temperature_2m_min".into(),
        "timezone=auto".into(),
    ])?;
    let n = |v: &serde_json::Value| v.as_f64().map(|x| x.round() as i64);
    Some(Weather {
        city: p["name"].as_str()?.to_string(),
        now: n(&w["current"]["temperature_2m"])?,
        low: n(&w["daily"]["temperature_2m_min"][0])?,
        high: n(&w["daily"]["temperature_2m_max"][0])?,
        tomorrow: n(&w["daily"]["temperature_2m_max"][1])?,
        sky: sky(w["current"]["weather_code"].as_i64().unwrap_or(-1)),
    })
}

fn watch_weather() {
    std::thread::spawn(|| {
        let mut last = (String::new(), UNIX_EPOCH);
        loop {
            let city = std::fs::read_to_string(home().join("ville.txt")).unwrap_or_default().trim_start_matches('\u{feff}').trim().chars().take(60).collect::<String>();
            if city != last.0 || last.1.elapsed().map_or(true, |d| d.as_secs() > 1800) {
                let found = if city.is_empty() { None } else { weather(&city) };
                // en cas d'échec, on réessaie dans une minute
                let when = if found.is_some() || city.is_empty() { SystemTime::now() } else { SystemTime::now() - Duration::from_secs(1740) };
                last = (city, when);
                *WEATHER_NOW.lock().unwrap() = found;
                refresh(WEATHER);
            }
            std::thread::sleep(Duration::from_secs(3));
        }
    });
}

/// Le widget « PC » est-il à l'écran ? Sinon inutile de le redessiner toutes les trois secondes.
static SYSTEM_SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

fn watch_system() {
    std::thread::spawn(|| unsafe {
        let mut rounds = 0u32;
        let ticks = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
        let mut before = (0u64, 0u64);
        loop {
            let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
            if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
                // « kernel » compte déjà le repos
                let now = (ticks(idle), ticks(kernel) + ticks(user));
                let total = now.1.saturating_sub(before.1);
                if total > 0 && before.1 > 0 {
                    CPU.store((100 - now.0.saturating_sub(before.0) * 100 / total) as isize, Ordering::Relaxed);
                }
                before = now;
            }
            let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
            if GlobalMemoryStatusEx(&mut m).is_ok() {
                RAM.store(m.dwMemoryLoad as isize, Ordering::Relaxed);
            }
            // Deux premiers dessins quoi qu'il arrive : les réglages montrent l'aperçu.
            if rounds < 2 || SYSTEM_SHOWN.load(Ordering::Relaxed) {
                rounds = rounds.saturating_add(1);
                refresh(SYSTEM);
            }
            std::thread::sleep(Duration::from_secs(3));
        }
    });
}

// ---------------------------------------------------------------- bureau

#[derive(Clone)]
struct Item {
    name: String,
    path: PathBuf,
    folder: bool,
    time: SystemTime,
}

const TABS: [&str; 5] = ["Récents", "Dossiers", "Vidéos", "Images", "Tout"];
const COLS: usize = 5;
const ROWS: usize = 3;

fn desktop() -> Vec<Item> {
    let mut list = Vec::new();
    for var in ["USERPROFILE", "PUBLIC"] {
        let dir = PathBuf::from(std::env::var(var).unwrap_or_default()).join("Desktop");
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for e in entries.flatten() {
            let Ok(meta) = e.metadata() else { continue };
            use std::os::windows::fs::MetadataExt;
            // cachés et fichiers système (desktop.ini)
            if meta.file_attributes() & 0x6 != 0 {
                continue;
            }
            let path = e.path();
            let link = path.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk") || x.eq_ignore_ascii_case("url"));
            let name = if link { path.file_stem() } else { path.file_name() };
            list.push(Item {
                name: name.map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                folder: meta.is_dir(),
                time: meta.modified().unwrap_or(UNIX_EPOCH),
                path,
            });
        }
    }
    list
}

fn filtered(all: &[Item], tab: usize) -> Vec<Item> {
    let kind = |i: &Item, set: &[&str]| i.path.extension().is_some_and(|x| set.contains(&x.to_string_lossy().to_lowercase().as_str()));
    let mut v: Vec<Item> = all
        .iter()
        .filter(|i| match tab {
            1 => i.folder,
            2 => kind(i, &["mp4", "mov", "mkv", "webm", "avi"]),
            3 => kind(i, &["png", "jpg", "jpeg", "webp", "gif", "psd"]),
            _ => true,
        })
        .cloned()
        .collect();
    if tab == 0 || tab == 2 || tab == 3 {
        v.sort_by(|a, b| b.time.cmp(&a.time));
    } else {
        v.sort_by_key(|i| (!i.folder, i.name.to_lowercase()));
    }
    v
}

// ---------------------------------------------------------------- tâches et presse-papiers

/// Une ligne par tâche : « x texte » si elle est faite, « - texte » sinon.
fn tasks() -> Vec<(bool, String)> {
    std::fs::read_to_string(home().join("taches.txt"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| Some((l.starts_with("x "), l.get(2..)?.to_string())))
        .collect()
}

fn save_tasks(list: &[(bool, String)]) {
    let text: String = list.iter().map(|(done, t)| format!("{} {t}\n", if *done { 'x' } else { '-' })).collect();
    let _ = std::fs::write(home().join("taches.txt"), text);
}

unsafe fn clipboard() -> String {
    let mut out = String::new();
    if OpenClipboard(None).is_ok() {
        // 13 : texte Unicode
        if let Ok(h) = GetClipboardData(13) {
            let p = GlobalLock(HGLOBAL(h.0)) as *const u16;
            if !p.is_null() {
                let max = GlobalSize(HGLOBAL(h.0)) / 2;
                let len = (0..max.min(4000)).take_while(|&i| *p.add(i) != 0).count();
                out = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
                let _ = GlobalUnlock(HGLOBAL(h.0));
            }
        }
        let _ = CloseClipboard();
    }
    out
}

// ---------------------------------------------------------------- dessin

const CREAM: (f32, f32, f32) = (0.91, 0.89, 0.85);
const INK: (f32, f32, f32) = (0.045, 0.04, 0.036);

fn color(c: (f32, f32, f32), a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

fn noise(seed: u32) -> f32 {
    let mut x = seed.wrapping_mul(2654435761).wrapping_add(0x9E3779B9);
    x ^= x >> 15;
    x = x.wrapping_mul(2246822519);
    x ^= x >> 13;
    (x & 0xffff) as f32 / 65535.0
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    /// clic sur la pochette
    Spotify,
    Prev,
    Play,
    Next,
    Tab(usize),
    Open(usize),
    /// déplier ou replier le bureau
    Fold,
    /// écrire dans les notes ou les tâches
    Write,
    /// cocher une tâche
    Check(usize),
    /// retirer les tâches cochées
    Clean,
    /// lancer le minuteur pour tant de minutes, ou l'arrêter
    Minutes(u64),
    Stop,
}

struct Widget {
    hwnd: HWND,
    kind: usize,
    scale: f32,
    dc: HDC,
    bitmap: HBITMAP,
    bits: *mut u8,
    size: (i32, i32),
    target: ID2D1DCRenderTarget,
    hits: Vec<(D2D_RECT_F, Act)>,
    over: Option<Act>,
}

struct App {
    factory: ID2D1Factory,
    write: IDWriteFactory,
    imaging: IWICImagingFactory,
    widgets: Vec<Widget>,
    places: [Place; N],
    items: Vec<Item>,
    tab: usize,
    scroll: usize,
    icons: HashMap<PathBuf, Option<(i32, i32, Vec<u8>)>>,
    listed: SystemTime,
    conf: wconf::Conf,
    /// opacité du prochain dessin (sert à l'animation d'ouverture)
    alpha: u8,
    open: bool,
    /// widget dans lequel on écrit, et la tâche en cours de frappe
    writing: Option<usize>,
    draft: String,
    until: Option<std::time::Instant>,
    rang: bool,
    stamp: SystemTime,
    ticks: u64,
}

static WINDOWS: [AtomicIsize; N] = [const { AtomicIsize::new(0) }; N];
thread_local!(static APP: std::cell::RefCell<Option<App>> = const { std::cell::RefCell::new(None) });

/// Demande à un widget de se redessiner (depuis n'importe quel fil).
fn refresh(kind: usize) {
    let h = WINDOWS[kind].load(Ordering::SeqCst);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(HWND(h as *mut _), WM_APP, WPARAM(0), LPARAM(0));
        }
    }
}

struct Painter<'a> {
    rt: &'a ID2D1DCRenderTarget,
    factory: &'a ID2D1Factory,
    write: &'a IDWriteFactory,
    /// sans fond, le texte a besoin d'une ombre pour rester lisible
    shadow: bool,
    skin: usize,
    inv: (f32, f32, f32),
}

impl Painter<'_> {
    unsafe fn brush(&self, c: D2D1_COLOR_F) -> ID2D1SolidColorBrush {
        self.rt.CreateSolidColorBrush(&c, None).unwrap()
    }

    unsafe fn fill(&self, r: D2D_RECT_F, c: D2D1_COLOR_F) {
        self.rt.FillRectangle(&r, &self.brush(c));
    }

    unsafe fn dot(&self, x: f32, y: f32, radius: f32, c: D2D1_COLOR_F) {
        let e = D2D1_ELLIPSE { point: D2D_POINT_2F { x, y }, radiusX: radius, radiusY: radius };
        self.rt.FillEllipse(&e, &self.brush(c));
    }

    unsafe fn polygon(&self, points: &[(f32, f32)], c: D2D1_COLOR_F) {
        let Ok(path) = self.factory.CreatePathGeometry() else { return };
        let Ok(sink) = path.Open() else { return };
        sink.BeginFigure(D2D_POINT_2F { x: points[0].0, y: points[0].1 }, D2D1_FIGURE_BEGIN_FILLED);
        for p in &points[1..] {
            sink.AddLine(D2D_POINT_2F { x: p.0, y: p.1 });
        }
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        if sink.Close().is_ok() {
            self.rt.FillGeometry(&path, &self.brush(c), None);
        }
    }

    /// Contour d'une feuille déchirée.
    fn torn(x: f32, y: f32, w: f32, h: f32, jag: f32, seed: u32) -> Vec<(f32, f32)> {
        let mut out = Vec::new();
        let sides = [((x, y), (x + w, y), (0.0, 1.0)), ((x + w, y), (x + w, y + h), (-1.0, 0.0)), ((x + w, y + h), (x, y + h), (0.0, -1.0)), ((x, y + h), (x, y), (1.0, 0.0))];
        for (s, (a, b, inward)) in sides.into_iter().enumerate() {
            let len = ((b.0 - a.0).abs() + (b.1 - a.1).abs()).max(1.0);
            let steps = (len / 6.0) as u32;
            for i in 0..steps {
                let t = i as f32 / steps as f32;
                let k = seed.wrapping_add(s as u32 * 1000 + i);
                let deep = noise(k) * jag + noise(k / 5 + 77) * jag * 0.8;
                out.push((a.0 + (b.0 - a.0) * t + inward.0 * deep, a.1 + (b.1 - a.1) * t + inward.1 * deep));
            }
        }
        out
    }

    unsafe fn text(&self, s: &str, r: D2D_RECT_F, size: f32, serif: bool, bold: bool, centre: bool, c: D2D1_COLOR_F) {
        let face = if serif && self.skin <= 2 { w!("Times New Roman") } else { w!("Segoe UI") };
        let weight = if bold { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
        let Ok(format) = self.write.CreateTextFormat(face, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("fr-FR")) else { return };
        let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        if centre {
            let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        }
        let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        if let Ok(sign) = self.write.CreateEllipsisTrimmingSign(&format) {
            let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            let _ = format.SetTrimming(&trim, &sign);
        }
        let t: Vec<u16> = s.encode_utf16().collect();
        if self.skin == 3 && c.r > 0.5 {
            let s = rect(r.left, r.top + 1.2, r.right - r.left, r.bottom - r.top);
            self.rt.DrawText(&t, &format, &s, &self.brush(color((0.0, 0.12, 0.25), 0.55 * c.a)), D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
        // pas d'ombre sous l'encre noire
        if self.shadow && c.r > 0.5 {
            for (dx, dy, a) in [(1.0, 1.0, 0.85), (-1.0, 1.0, 0.6), (1.0, -1.0, 0.6), (-1.0, -1.0, 0.6), (0.0, 2.5, 0.5)] {
                let s = rect(r.left + dx, r.top + dy, r.right - r.left, r.bottom - r.top);
                self.rt.DrawText(&t, &format, &s, &self.brush(color((0.0, 0.0, 0.0), a * c.a)), D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
            }
        }
        self.rt.DrawText(&t, &format, &r, &self.brush(c), D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
    }

    /// Texte en écriture manuscrite, sur plusieurs lignes.
    unsafe fn hand(&self, s: &str, r: D2D_RECT_F, size: f32, c: D2D1_COLOR_F) {
        let Ok(format) = self.write.CreateTextFormat(w!("Ink Free"), None, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("fr-FR")) else { return };
        let t: Vec<u16> = s.encode_utf16().collect();
        if self.shadow && c.r > 0.5 {
            for (dx, dy) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0), (0.0, 2.5)] {
                let sh = rect(r.left + dx, r.top + dy, r.right - r.left, r.bottom - r.top);
                self.rt.DrawText(&t, &format, &sh, &self.brush(color((0.0, 0.0, 0.0), 0.7 * c.a)), D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
            }
        }
        self.rt.DrawText(&t, &format, &r, &self.brush(c), D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
    }

    unsafe fn image(&self, w: i32, h: i32, pixels: &[u8], r: D2D_RECT_F) {
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let size = D2D_SIZE_U { width: w as u32, height: h as u32 };
        let Ok(bmp) = self.rt.CreateBitmap(size, Some(pixels.as_ptr() as *const _), w as u32 * 4, &props) else { return };
        // Garde les proportions.
        let (bw, bh) = (r.right - r.left, r.bottom - r.top);
        let s = (bw / w as f32).min(bh / h as f32);
        let out = rect(r.left + (bw - w as f32 * s) / 2.0, r.top + (bh - h as f32 * s) / 2.0, w as f32 * s, h as f32 * s);
        self.rt.DrawBitmap(&bmp, Some(&out), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
    }

    unsafe fn round(&self, r: D2D_RECT_F, radius: f32, c: D2D1_COLOR_F) {
        self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, &self.brush(c));
    }

    unsafe fn line(&self, r: D2D_RECT_F, radius: f32, c: D2D1_COLOR_F) {
        self.rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, &self.brush(c), 1.2, None);
    }

    /// Une étiquette : déchirée pour les styles en papier, arrondie pour les autres.
    unsafe fn tag(&self, x: f32, y: f32, w: f32, h: f32, jag: f32, seed: u32, c: D2D1_COLOR_F) {
        if self.skin <= 2 {
            self.polygon(&Self::torn(x, y, w, h, jag, seed), c);
        } else {
            self.round(rect(x, y, w, h), (h / 2.0).min(11.0), c);
        }
    }

    /// Trois couleurs fondues de haut en bas.
    unsafe fn blend(&self, r: D2D_RECT_F, radius: f32, colors: [D2D1_COLOR_F; 3]) {
        let stops = [0.0, 0.55, 1.0].into_iter().zip(colors).map(|(position, color)| D2D1_GRADIENT_STOP { position, color }).collect::<Vec<_>>();
        let Ok(list) = self.rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
        let ends = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: D2D_POINT_2F { x: r.left, y: r.top }, endPoint: D2D_POINT_2F { x: r.left, y: r.bottom } };
        let Ok(brush) = self.rt.CreateLinearGradientBrush(&ends, None, &list) else { return };
        self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, &brush);
    }

    /// Le fond du widget, selon son style.
    unsafe fn card(&self, w: f32, h: f32, seed: u32) {
        // presque invisible, mais on peut attraper le widget n'importe où
        self.fill(rect(8.0, 8.0, w - 24.0, h - 26.0), color((0.0, 0.0, 0.0), 0.006));
        let face = rect(4.0, 4.0, w - 15.0, h - 17.0);
        let drop = rect(7.0, 9.0, w - 15.0, h - 17.0);
        let black = (0.0, 0.0, 0.0);
        let white = (1.0, 1.0, 1.0);
        match self.skin {
            1 => {
                self.polygon(&Self::torn(11.0, 13.0, w - 14.0, h - 16.0, 4.0, seed), color(black, 0.42));
                self.polygon(&Self::torn(3.0, 3.0, w - 14.0, h - 16.0, 3.5, seed + 9000), color(CREAM, 1.0));
                self.polygon(&Self::torn(10.0, 10.0, w - 28.0, h - 30.0, 3.0, seed + 500), color(INK, 0.97));
                self.halftone(w, h, color(CREAM, 0.13), false);
            }
            2 => {
                // papier blanc froissé, encre et rouge, comme un collage
                let red = (0.86, 0.06, 0.05);
                self.polygon(&Self::torn(10.0, 12.0, w - 14.0, h - 16.0, 4.5, seed), color(black, 0.45));
                self.polygon(&Self::torn(3.0, 3.0, w - 14.0, h - 16.0, 4.5, seed + 9000), color((0.945, 0.935, 0.915), 1.0));
                for k in 0..7 {
                    let x = w - 20.0 - noise(seed + 40 + k) * 30.0;
                    let y = 11.0 + noise(seed + 60 + k) * 10.0;
                    self.dot(x, y, 4.0 + noise(seed + 80 + k) * 8.0, color(red, 0.16));
                }
                self.halftone(w, h, color(black, 0.20), true);
                // le fil rouge
                let mut before = (8.0, h - 30.0);
                for k in 1..=24 {
                    let t = k as f32 / 24.0;
                    let next = (8.0 + t * (w - 26.0), h - 30.0 + (t * 7.0).sin() * 6.0 + t * 8.0);
                    self.rt.DrawLine(D2D_POINT_2F { x: before.0, y: before.1 }, D2D_POINT_2F { x: next.0, y: next.1 }, &self.brush(color(red, 0.75)), 1.3, None);
                    before = next;
                }
                self.polygon(&Self::torn(w - 62.0, 1.0, 34.0, 11.0, 1.5, seed + 7), color(black, 0.82));
            }
            3 => {
                // Frutiger Aero : ciel, herbe, reflet et bulles
                self.round(drop, 20.0, color(black, 0.28));
                self.blend(face, 20.0, [color((0.56, 0.84, 1.0), 0.97), color((0.09, 0.52, 0.86), 0.97), color((0.36, 0.74, 0.24), 0.97)]);
                for k in 0..5 {
                    let r = 5.0 + noise(seed + 30 + k) * 11.0;
                    let x = w - 34.0 - noise(seed + 10 + k) * (w * 0.5);
                    let y = 14.0 + noise(seed + 20 + k) * (h - 48.0);
                    self.dot(x, y, r, color(white, 0.13));
                    self.dot(x - r * 0.35, y - r * 0.35, r * 0.28, color(white, 0.65));
                }
                self.blend(rect(face.left + 5.0, face.top + 3.0, w - 25.0, (h - 17.0) * 0.44), 15.0, [color(white, 0.62), color(white, 0.22), color(white, 0.04)]);
                self.line(face, 20.0, color(white, 0.85));
            }
            4 => {
                self.round(drop, 16.0, color(black, 0.3));
                self.round(face, 16.0, color((0.055, 0.055, 0.06), 0.97));
                self.line(face, 16.0, color(white, 0.09));
            }
            5 => {
                self.round(drop, 16.0, color(black, 0.25));
                self.round(face, 16.0, color((0.97, 0.97, 0.965), 0.98));
            }
            6 => {
                self.round(drop, 18.0, color(black, 0.14));
                self.round(face, 18.0, color((0.04, 0.045, 0.055), 0.64));
                self.blend(face, 18.0, [color(white, 0.17), color(white, 0.06), color(white, 0.03)]);
                self.line(face, 18.0, color(white, 0.38));
            }
            _ => {}
        }
    }

    /// Trame de points, plus dense dans un coin.
    unsafe fn halftone(&self, w: f32, h: f32, c: D2D1_COLOR_F, low: bool) {
        let step = 9.0;
        let mut y = 20.0;
        let mut row = 0;
        while y < h - 26.0 {
            let mut x = 20.0 + if row % 2 == 0 { 0.0 } else { step / 2.0 };
            while x < w - 24.0 {
                let (dx, dy, reach) = if low { (x, h - y, w * 0.42) } else { (w - x, y, w * 0.75) };
                let near = 1.0 - ((dx * dx + dy * dy).sqrt() / reach).min(1.0);
                if near > 0.05 {
                    self.dot(x, y, 0.4 + near * 2.0, c);
                }
                x += step;
            }
            y += step * 0.86;
            row += 1;
        }
    }
}

/// L'icône (ou la vignette) d'un fichier, en BGRA.
unsafe fn icon(path: &std::path::Path) -> Option<(i32, i32, Vec<u8>)> {
    let p = wide(&path.to_string_lossy());
    let factory: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(p.as_ptr()), None).ok()?;
    let bitmap = factory.GetImage(SIZE { cx: 96, cy: 96 }, SIIGBF_RESIZETOFIT).ok()?;
    let mut info = BITMAP::default();
    GetObjectW(bitmap, std::mem::size_of::<BITMAP>() as i32, Some(&mut info as *mut _ as *mut _));
    let (w, h) = (info.bmWidth, info.bmHeight);
    let mut head = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() },
        ..Default::default()
    };
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    let dc = GetDC(None);
    let lines = GetDIBits(dc, bitmap, 0, h as u32, Some(pixels.as_mut_ptr() as *mut _), &mut head, DIB_RGB_COLORS);
    ReleaseDC(None, dc);
    let _ = DeleteObject(bitmap);
    if lines == 0 {
        return None;
    }
    // Certaines vignettes n'ont pas de transparence : on les rend opaques.
    if pixels.chunks_exact(4).all(|p| p[3] == 0) {
        pixels.chunks_exact_mut(4).for_each(|p| p[3] = 255);
    }
    Some((w, h, pixels))
}

unsafe fn decode(imaging: &IWICImagingFactory, bytes: &[u8]) -> Option<(i32, i32, Vec<u8>)> {
    let stream = imaging.CreateStream().ok()?;
    stream.InitializeFromMemory(bytes).ok()?;
    let decoder = imaging.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
    let frame = decoder.GetFrame(0).ok()?;
    let converter = imaging.CreateFormatConverter().ok()?;
    converter.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut).ok()?;
    let (mut w, mut h) = (0u32, 0u32);
    converter.GetSize(&mut w, &mut h).ok()?;
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    converter.CopyPixels(std::ptr::null(), w * 4, &mut pixels).ok()?;
    Some((w as i32, h as i32, pixels))
}

impl App {
    unsafe fn draw(&mut self, i: usize) {
        let kind = self.widgets[i].kind;
        SYSTEM_SHOWN.store(self.conf.show[SYSTEM], Ordering::Relaxed);
        if kind == DESK && self.listed.elapsed().map_or(true, |d| d.as_secs() >= 5) {
            self.items = desktop();
            self.listed = SystemTime::now();
        }
        let shown = if kind == DESK { filtered(&self.items, self.tab) } else { Vec::new() };
        // Ce que le bureau montre à la fois, et de combien avance un cran de molette.
        let closed = self.conf.compact && !self.open;
        let (step, visible) = match self.conf.desk {
            2 if closed => (1, 6),
            1 if closed => (1, 4),
            _ => (COLS, COLS * ROWS),
        };
        self.scroll = self.scroll.min(shown.len().saturating_sub(visible).div_ceil(step));
        let first = self.scroll * step;
        if kind == DESK {
            for it in shown.iter().skip(first).take(COLS * ROWS) {
                // les petits styles montrent les premiers de la même liste
                if !self.icons.contains_key(&it.path) {
                    let img = icon(&it.path);
                    self.icons.insert(it.path.clone(), img);
                }
            }
        }
        self.fit(i);
        let (compact, open) = (self.conf.compact, self.open);
        let skin = self.conf.skin[kind];
        let (lw, lh) = dims(kind, &self.conf, open);
        let cover = if kind == MUSIC {
            TRACK.lock().unwrap().as_ref().and_then(|t| decode(&self.imaging, &t.cover))
        } else {
            None
        };

        let (factory, write) = (self.factory.clone(), self.write.clone());
        let wd = &mut self.widgets[i];
        wd.hits.clear();
        let bounds = RECT { left: 0, top: 0, right: wd.size.0, bottom: wd.size.1 };
        if wd.target.BindDC(wd.dc, &bounds).is_err() {
            return;
        }
        let rt = wd.target.clone();
        rt.BeginDraw();
        rt.SetTransform(&Matrix3x2 { M11: wd.scale, M12: 0.0, M21: 0.0, M22: wd.scale, M31: 0.0, M32: 0.0 });
        rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        // encre claire sur les fonds sombres, foncée sur les fonds clairs
        let (fg, inv) = match skin {
            2 | 5 => ((0.06, 0.05, 0.05), (0.95, 0.94, 0.92)),
            3 => ((1.0, 1.0, 1.0), (0.02, 0.22, 0.40)),
            _ => (CREAM, INK),
        };
        let g = Painter { rt: &rt, factory: &factory, write: &write, shadow: skin == 0, skin, inv };
        g.card(lw, lh, 40 + kind as u32 * 97);
        let cream = |a: f32| color(fg, a);
        match kind {
            HOUR if compact => {
                let t = GetLocalTime();
                g.text(&format!("{:02}:{:02}", t.wHour, t.wMinute), rect(0.0, 8.0, lw - 6.0, 60.0), 56.0, true, false, true, cream(1.0));
                let day = ["dim.", "lun.", "mar.", "mer.", "jeu.", "ven.", "sam."][t.wDayOfWeek as usize % 7];
                let month = ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"][(t.wMonth as usize + 11) % 12];
                g.text(&format!("{day} {} {month}", t.wDay), rect(0.0, 63.0, lw - 6.0, 22.0), 16.0, true, false, true, cream(0.92));
            }
            CLAUDE if compact => {
                let u = USAGE.lock().unwrap().clone().unwrap_or_default();
                g.text("Claude", rect(18.0, 14.0, 100.0, 22.0), 18.0, true, false, false, cream(0.92));
                let big = if u.ready { short(u.days[6]) } else { "…".into() };
                g.text(&big, rect(18.0, 38.0, 130.0, 42.0), 34.0, true, false, false, cream(1.0));
                let top = u.days.iter().copied().max().unwrap_or(1).max(1) as f32;
                for (d, v) in u.days.iter().enumerate() {
                    let h = (*v as f32 / top * 52.0).max(3.0);
                    let x = 148.0 + d as f32 * 14.0;
                    g.fill(rect(x + 1.0, 75.0 - h, 9.0, h), color((0.0, 0.0, 0.0), 0.6));
                    g.fill(rect(x, 74.0 - h, 9.0, h), cream(if d == 6 { 1.0 } else { 0.55 }));
                }
            }
            MUSIC if compact => {
                let t = TRACK.lock().unwrap().clone();
                let art = rect(16.0, 15.0, 56.0, 56.0);
                wd.hits.push((art, Act::Spotify));
                g.tag(art.left - 3.0, art.top - 3.0, 62.0, 62.0, 1.5, 7, cream(0.95));
                match &cover {
                    Some((w, h, p)) => g.image(*w, *h, p, art),
                    None => {
                        g.fill(art, color(g.inv, 1.0));
                        g.text("♪", art, 26.0, true, false, true, cream(0.6));
                    }
                }
                let (title, artist, playing) = match &t {
                    Some(t) => (t.title.clone(), t.artist.clone(), t.playing),
                    None => ("Rien en cours".into(), "lance Spotify".into(), false),
                };
                g.text(&title, rect(84.0, 17.0, 134.0, 28.0), 18.0, true, false, false, cream(1.0));
                g.text(&artist, rect(84.0, 45.0, 134.0, 22.0), 13.0, false, false, false, cream(0.85));
                for (n, act) in [Act::Prev, Act::Play, Act::Next].into_iter().enumerate() {
                    let cx = 236.0 + n as f32 * 28.0;
                    let r = rect(cx - 13.0, 28.0, 26.0, 30.0);
                    let hot = wd.over == Some(act);
                    if hot {
                        g.tag(r.left, r.top, 26.0, 30.0, 1.5, 90 + n as u32, cream(1.0));
                    }
                    let shapes = |dx: f32, ink: D2D1_COLOR_F| {
                        let tri = |x: f32, dir: f32| g.polygon(&[(x - 4.0 * dir + dx, 37.0 + dx), (x + 5.0 * dir + dx, 43.0 + dx), (x - 4.0 * dir + dx, 49.0 + dx)], ink);
                        match n {
                            0 => {
                                tri(cx, -1.0);
                                g.fill(rect(cx - 8.0 + dx, 37.0 + dx, 2.5, 12.0), ink);
                            }
                            2 => {
                                tri(cx, 1.0);
                                g.fill(rect(cx + 5.5 + dx, 37.0 + dx, 2.5, 12.0), ink);
                            }
                            _ if playing => {
                                g.fill(rect(cx - 5.0 + dx, 37.0 + dx, 3.5, 12.0), ink);
                                g.fill(rect(cx + 1.5 + dx, 37.0 + dx, 3.5, 12.0), ink);
                            }
                            _ => tri(cx, 1.0),
                        }
                    };
                    if !hot {
                        shapes(1.2, color((0.0, 0.0, 0.0), 0.75));
                    }
                    shapes(0.0, if hot { color(g.inv, 1.0) } else { cream(0.98) });
                    wd.hits.push((r, act));
                }
            }
            DESK if compact && !open && self.conf.desk == 0 => {
                if wd.over == Some(Act::Fold) {
                    g.tag(10.0, 8.0, 164.0, 48.0, 2.0, 11, color(g.inv, 0.8));
                }
                g.text("Bureau", rect(20.0, 14.0, 100.0, 34.0), 26.0, true, false, false, cream(1.0));
                g.text(&format!("{}", self.items.len()), rect(122.0, 18.0, 50.0, 30.0), 17.0, true, false, false, cream(0.75));
                wd.hits.push((rect(8.0, 6.0, 170.0, 52.0), Act::Fold));
            }
            HOUR => {
                let t = GetLocalTime();
                g.text(&format!("{:02}:{:02}", t.wHour, t.wMinute), rect(0.0, 20.0, lw - 6.0, 90.0), 82.0, true, false, true, cream(1.0));
                let day = ["dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi"][t.wDayOfWeek as usize % 7];
                let month = ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"][(t.wMonth as usize + 11) % 12];
                g.text(&format!("{day} {} {month}", t.wDay), rect(0.0, 112.0, lw - 6.0, 30.0), 19.0, true, false, true, cream(0.8));
            }
            CLAUDE => {
                let u = USAGE.lock().unwrap().clone().unwrap_or_default();
                g.text("Claude", rect(28.0, 20.0, 160.0, 36.0), 28.0, true, false, false, cream(1.0));
                g.text("sur ce PC", rect(190.0, 28.0, 110.0, 24.0), 12.0, false, false, false, cream(0.55));
                if u.ready {
                    g.text(&short(u.days[6]), rect(28.0, 58.0, 170.0, 50.0), 42.0, true, false, false, cream(1.0));
                    g.text("jetons aujourd'hui", rect(28.0, 106.0, 170.0, 20.0), 12.0, false, false, false, cream(0.6));
                    g.text(&format!("5 h : {}", short(u.hours5)), rect(196.0, 66.0, 110.0, 20.0), 13.0, false, false, false, cream(0.85));
                    g.text(&format!("réponses : {}", short(u.out_today)), rect(196.0, 86.0, 110.0, 20.0), 13.0, false, false, false, cream(0.85));
                    g.text(&format!("cache : {}", short(u.cache_today)), rect(196.0, 106.0, 110.0, 20.0), 13.0, false, false, false, cream(0.55));
                    let top = u.days.iter().copied().max().unwrap_or(1).max(1) as f32;
                    let t = GetLocalTime();
                    for (d, v) in u.days.iter().enumerate() {
                        let x = 30.0 + d as f32 * 39.0;
                        let h = (*v as f32 / top * 62.0).max(2.0);
                        g.fill(rect(x, 204.0 - h, 26.0, h), cream(if d == 6 { 1.0 } else { 0.38 }));
                        let w = (t.wDayOfWeek as usize + 1 + d) % 7;
                        g.text(["D", "L", "M", "M", "J", "V", "S"][w], rect(x, 206.0, 26.0, 16.0), 11.0, true, false, true, cream(0.6));
                    }
                } else {
                    g.text("Lecture…", rect(28.0, 90.0, 200.0, 30.0), 16.0, true, false, false, cream(0.7));
                }
            }
            MUSIC => {
                let t = TRACK.lock().unwrap().clone();
                let art = rect(26.0, 30.0, 96.0, 96.0);
                wd.hits.push((art, Act::Spotify));
                g.tag(art.left - 4.0, art.top - 4.0, 104.0, 104.0, 2.0, 7, cream(0.95));
                match &cover {
                    Some((w, h, p)) => g.image(*w, *h, p, art),
                    None => {
                        g.fill(art, color(g.inv, 1.0));
                        g.text("♪", art, 40.0, true, false, true, cream(0.6));
                    }
                }
                let (title, artist, playing) = match &t {
                    Some(t) => (t.title.clone(), t.artist.clone(), t.playing),
                    None => ("Rien en cours".into(), "lance Spotify".into(), false),
                };
                g.text(&title, rect(136.0, 36.0, 170.0, 32.0), 21.0, true, false, false, cream(1.0));
                g.text(&artist, rect(136.0, 68.0, 170.0, 24.0), 14.0, false, false, false, cream(0.65));
                if let Some(t) = &t {
                    let app = if t.app.to_lowercase().contains("spotify") { "Spotify" } else { "en lecture" };
                    g.text(app, rect(136.0, 96.0, 170.0, 20.0), 11.0, false, false, false, cream(0.4));
                }
                for (n, act) in [Act::Prev, Act::Play, Act::Next].into_iter().enumerate() {
                    let cx = 105.0 + n as f32 * 60.0;
                    let r = rect(cx - 22.0, 132.0, 44.0, 36.0);
                    let hot = wd.over == Some(act);
                    if hot || n == 1 {
                        g.tag(r.left, r.top, 44.0, 36.0, 2.0, 90 + n as u32, cream(if hot { 1.0 } else { 0.88 }));
                    }
                    let ink = if hot || n == 1 { color(g.inv, 1.0) } else { cream(0.95) };
                    let tri = |x: f32, dir: f32| g.polygon(&[(x - 6.0 * dir, 142.0), (x + 7.0 * dir, 150.0), (x - 6.0 * dir, 158.0)], ink);
                    match n {
                        0 => {
                            tri(cx - 1.0, -1.0);
                            g.fill(rect(cx - 11.0, 142.0, 3.0, 16.0), ink);
                        }
                        2 => {
                            tri(cx + 1.0, 1.0);
                            g.fill(rect(cx + 8.0, 142.0, 3.0, 16.0), ink);
                        }
                        _ if playing => {
                            g.fill(rect(cx - 7.0, 142.0, 5.0, 16.0), ink);
                            g.fill(rect(cx + 2.0, 142.0, 5.0, 16.0), ink);
                        }
                        _ => tri(cx, 1.0),
                    }
                    wd.hits.push((r, act));
                }
            }
            WEATHER => {
                let v = WEATHER_NOW.lock().unwrap().clone().unwrap_or_default();
                if v.city.is_empty() {
                    g.text("Météo", rect(18.0, 14.0, 200.0, 30.0), 22.0, true, false, false, cream(1.0));
                    g.text("Écris ta ville dans les", rect(18.0, 46.0, 220.0, 20.0), 13.0, false, false, false, cream(0.9));
                    g.text("réglages, onglet Widgets.", rect(18.0, 66.0, 220.0, 20.0), 13.0, false, false, false, cream(0.9));
                } else {
                    g.text(&format!("{}°", v.now), rect(18.0, 10.0, 110.0, 58.0), 50.0, true, false, false, cream(1.0));
                    g.text(&v.city, rect(118.0, 16.0, lw - 134.0, 26.0), if v.city.chars().count() > 18 { 14.0 } else { 17.0 }, true, false, false, cream(1.0));
                    g.text(v.sky, rect(118.0, 44.0, lw - 134.0, 20.0), 13.0, false, false, false, cream(0.9));
                    g.text(&format!("de {}° à {}°   demain {}°", v.low, v.high, v.tomorrow), rect(18.0, 64.0, lw - 34.0, 20.0), 13.0, false, false, false, cream(0.92));
                }
            }
            CALENDAR => {
                let t = GetLocalTime();
                let month = ["Janvier", "Février", "Mars", "Avril", "Mai", "Juin", "Juillet", "Août", "Septembre", "Octobre", "Novembre", "Décembre"][(t.wMonth as usize + 11) % 12];
                g.text(&format!("{month} {}", t.wYear), rect(18.0, 12.0, 230.0, 30.0), 21.0, true, false, false, cream(1.0));
                for (c, d) in ["L", "M", "M", "J", "V", "S", "D"].iter().enumerate() {
                    g.text(d, rect(18.0 + c as f32 * 33.0, 48.0, 30.0, 20.0), 13.0, true, false, true, cream(0.6));
                }
                let y = t.wYear as i32;
                let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
                let days = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][(t.wMonth as usize + 11) % 12];
                // colonne du 1er du mois (0 = lundi)
                let first = (t.wDayOfWeek as i32 + 6 - (t.wDay as i32 - 1)).rem_euclid(7);
                for d in 1..=days {
                    let cell = first + d - 1;
                    let r = rect(18.0 + (cell % 7) as f32 * 33.0, 72.0 + (cell / 7) as f32 * 27.0, 30.0, 25.0);
                    let today = d == t.wDay as i32;
                    if today {
                        g.tag(r.left, r.top, 30.0, 25.0, 1.5, 41, cream(1.0));
                    }
                    g.text(&d.to_string(), r, 14.0, true, today, true, if today { color(g.inv, 1.0) } else { cream(0.95) });
                }
            }
            SYSTEM => {
                let (cpu, ram) = (CPU.load(Ordering::Relaxed), RAM.load(Ordering::Relaxed));
                for (n, (name, v)) in [("Processeur", cpu), ("Mémoire", ram)].into_iter().enumerate() {
                    let y = 16.0 + n as f32 * 40.0;
                    g.text(name, rect(18.0, y, 130.0, 22.0), 16.0, true, false, false, cream(1.0));
                    g.text(&format!("{v} %"), rect(160.0, y, 60.0, 22.0), 16.0, true, false, false, cream(0.9));
                    g.fill(rect(19.0, y + 26.0, 190.0, 6.0), cream(0.22));
                    g.fill(rect(18.0, y + 25.0, 190.0 * v as f32 / 100.0, 6.0), cream(0.95));
                }
            }
            NOTES => {
                g.hand("Notes", rect(18.0, 10.0, 200.0, 36.0), 26.0, cream(1.0));
                g.fill(rect(19.0, 45.0, 90.0, 2.0), cream(0.7));
                let typing = self.writing == Some(NOTES);
                let mut text = std::fs::read_to_string(home().join("notes.txt")).unwrap_or_default();
                if typing {
                    text.push('|');
                }
                // on garde la fin quand la page est pleine
                let lines: Vec<String> = text.split('\n').flat_map(|l| l.chars().collect::<Vec<_>>().chunks(26).map(|c| c.iter().collect::<String>()).chain(l.is_empty().then(String::new)).collect::<Vec<_>>()).collect();
                let tail = lines[lines.len().saturating_sub(7)..].join("\n");
                let (shown, a) = if tail.trim().is_empty() { ("Clique et écris…".to_string(), 0.6) } else { (tail, 1.0) };
                g.hand(&shown, rect(20.0, 52.0, lw - 40.0, 182.0), 18.0, cream(a));
                wd.hits.push((rect(8.0, 8.0, lw - 20.0, lh - 24.0), Act::Write));
            }
            TASKS => {
                g.hand("À faire", rect(18.0, 10.0, 160.0, 36.0), 26.0, cream(1.0));
                let tasks = tasks();
                if tasks.iter().any(|t| t.0) {
                    let r = rect(174.0, 16.0, 78.0, 24.0);
                    if wd.over == Some(Act::Clean) {
                        g.tag(r.left, r.top, 78.0, 24.0, 1.5, 61, cream(0.25));
                    }
                    g.text("nettoyer", r, 12.0, false, false, true, cream(0.75));
                    wd.hits.push((r, Act::Clean));
                }
                let first = tasks.len().saturating_sub(5);
                for (row, (done, text)) in tasks.iter().enumerate().skip(first) {
                    let y = 50.0 + (row - first) as f32 * 28.0;
                    let dot = rect(20.0, y + 6.0, 14.0, 14.0);
                    g.tag(dot.left, dot.top, 14.0, 14.0, 1.0, row as u32, cream(if *done { 1.0 } else { 0.35 }));
                    g.hand(text, rect(44.0, y, lw - 66.0, 28.0), 17.0, cream(if *done { 0.45 } else { 1.0 }));
                    if *done {
                        g.fill(rect(44.0, y + 13.0, (text.chars().count() as f32 * 8.5).min(lw - 70.0), 2.0), cream(0.6));
                    }
                    wd.hits.push((rect(14.0, y, lw - 30.0, 28.0), Act::Check(row)));
                }
                let y = 50.0 + (tasks.len() - first) as f32 * 28.0;
                let line = if self.writing == Some(TASKS) { format!("{}|", self.draft) } else { "+ ajouter".into() };
                g.hand(&line, rect(20.0, y, lw - 40.0, 28.0), 17.0, cream(0.75));
                wd.hits.push((rect(14.0, y, lw - 30.0, 28.0), Act::Write));
            }
            TIMER => {
                let left = self.until.map(|u| u.saturating_duration_since(std::time::Instant::now()).as_secs());
                match left {
                    Some(s) => {
                        let shown = if s == 0 { "Fini !".to_string() } else { format!("{:02}:{:02}", s / 60, s % 60) };
                        g.text(&shown, rect(0.0, 8.0, lw - 6.0, 62.0), 46.0, true, false, true, cream(1.0));
                        g.text("cliquer pour arrêter", rect(0.0, 74.0, lw - 6.0, 20.0), 12.0, false, false, true, cream(0.7));
                        wd.hits.push((rect(8.0, 8.0, lw - 20.0, lh - 24.0), Act::Stop));
                    }
                    None => {
                        g.text("Minuteur", rect(18.0, 12.0, 160.0, 30.0), 22.0, true, false, false, cream(1.0));
                        for (n, m) in [5u64, 15, 25].into_iter().enumerate() {
                            let r = rect(18.0 + n as f32 * 66.0, 52.0, 58.0, 34.0);
                            let hot = wd.over == Some(Act::Minutes(m));
                            g.tag(r.left, r.top, 58.0, 34.0, 1.5, 70 + n as u32, if hot { cream(1.0) } else { color(g.inv, 0.85) });
                            g.text(&format!("{m} min"), r, 14.0, true, false, true, if hot { color(g.inv, 1.0) } else { cream(1.0) });
                            wd.hits.push((r, Act::Minutes(m)));
                        }
                    }
                }
            }
            DESK if compact && !open && self.conf.desk == 1 => {
                for (slot, it) in shown.iter().skip(first).take(4).enumerate() {
                    let r = rect(14.0 + slot as f32 * 62.0, 16.0, 58.0, 62.0);
                    let act = Act::Open(first + slot);
                    if wd.over == Some(act) {
                        g.tag(r.left, r.top, 58.0, 62.0, 2.0, 600 + slot as u32, color(g.inv, 0.8));
                    }
                    if let Some(Some((w, h, p))) = self.icons.get(&it.path) {
                        g.image(*w, *h, p, rect(r.left + 7.0, r.top + 9.0, 44.0, 44.0));
                    }
                    wd.hits.push((r, act));
                }
                let more = rect(264.0, 30.0, 34.0, 34.0);
                g.tag(more.left, more.top, 34.0, 34.0, 1.5, 13, color(g.inv, if wd.over == Some(Act::Fold) { 1.0 } else { 0.8 }));
                g.text("＋", more, 18.0, false, false, true, cream(1.0));
                wd.hits.push((more, Act::Fold));
            }
            DESK if compact && !open && self.conf.desk == 2 => {
                g.text("Bureau", rect(18.0, 12.0, 120.0, 30.0), 22.0, true, false, false, cream(1.0));
                g.text("tout ›", rect(160.0, 16.0, 60.0, 24.0), 13.0, false, false, false, cream(if wd.over == Some(Act::Fold) { 1.0 } else { 0.7 }));
                wd.hits.push((rect(10.0, 8.0, 218.0, 36.0), Act::Fold));
                if shown.len() > 6 {
                    // petit repère de position à droite
                    let size = (162.0 * 6.0 / shown.len() as f32).max(10.0);
                    let top = 48.0 + (162.0 - size) * first as f32 / (shown.len() - 6) as f32;
                    g.fill(rect(226.0, top, 3.0, size), cream(0.7));
                }
                for (row, it) in shown.iter().skip(first).take(6).enumerate() {
                    let r = rect(14.0, 48.0 + row as f32 * 27.0, 208.0, 26.0);
                    let act = Act::Open(first + row);
                    if wd.over == Some(act) {
                        g.tag(r.left, r.top, 208.0, 26.0, 1.5, 620 + row as u32, color(g.inv, 0.85));
                    }
                    if let Some(Some((w, h, p))) = self.icons.get(&it.path) {
                        g.image(*w, *h, p, rect(r.left + 4.0, r.top + 3.0, 20.0, 20.0));
                    }
                    g.text(&it.name, rect(r.left + 32.0, r.top + 2.0, 172.0, 22.0), 13.0, false, false, false, cream(0.96));
                    wd.hits.push((r, act));
                }
            }
            _ => {
                g.text("Bureau", rect(28.0, 18.0, 130.0, 40.0), 30.0, true, false, false, cream(1.0));
                let mut x = 150.0;
                for (n, label) in TABS.iter().enumerate() {
                    let r = rect(x, 24.0, 78.0, 28.0);
                    let on = self.tab == n;
                    let hot = wd.over == Some(Act::Tab(n));
                    if on || hot {
                        g.tag(r.left, r.top, 78.0, 28.0, 2.0, 300 + n as u32, cream(if on { 1.0 } else { 0.18 }));
                    }
                    g.text(label, r, 14.0, true, on, true, if on { color(g.inv, 1.0) } else { cream(0.85) });
                    wd.hits.push((r, Act::Tab(n)));
                    x += 80.0;
                }
                if compact {
                    let r = rect(554.0, 24.0, 28.0, 28.0);
                    if wd.over == Some(Act::Fold) {
                        g.tag(r.left, r.top, 28.0, 28.0, 1.5, 12, cream(0.25));
                    }
                    g.text("✕", r, 14.0, false, false, true, cream(0.9));
                    wd.hits.push((r, Act::Fold));
                }
                for (slot, it) in shown.iter().skip(first).take(COLS * ROWS).enumerate() {
                    let r = rect(26.0 + (slot % COLS) as f32 * 108.0, 62.0 + (slot / COLS) as f32 * 111.0, 104.0, 108.0);
                    let act = Act::Open(first + slot);
                    if wd.over == Some(act) {
                        g.tag(r.left, r.top, 104.0, 110.0, 2.5, 600 + slot as u32, cream(0.17));
                    }
                    if let Some(Some((w, h, p))) = self.icons.get(&it.path) {
                        g.image(*w, *h, p, rect(r.left + 18.0, r.top + 8.0, 68.0, 68.0));
                    }
                    g.text(&it.name, rect(r.left + 4.0, r.top + 82.0, 96.0, 20.0), 12.0, false, false, true, cream(0.92));
                    wd.hits.push((r, act));
                }
                let foot = if shown.len() > COLS * ROWS {
                    format!("{} éléments, molette pour voir la suite", shown.len())
                } else {
                    format!("{} éléments", shown.len())
                };
                g.text(&foot, rect(0.0, 397.0, lw - 6.0, 18.0), 11.0, false, false, true, cream(0.45));
            }
        }
        if rt.EndDraw(None, None).is_err() {
            return;
        }
        // aperçu montré dans les réglages de la barre
        let _ = GdiFlush();
        let pixels = std::slice::from_raw_parts(wd.bits, (wd.size.0 * wd.size.1 * 4) as usize);
        let mut preview = Vec::with_capacity(pixels.len() + 8);
        preview.extend_from_slice(&(wd.size.0 as u32).to_le_bytes());
        preview.extend_from_slice(&(wd.size.1 as u32).to_le_bytes());
        preview.extend_from_slice(pixels);
        let _ = std::fs::write(home().join(format!("apercu-{kind}.bin")), preview);
        let size = SIZE { cx: wd.size.0, cy: wd.size.1 };
        let zero = POINT::default();
        let blend = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: self.alpha, AlphaFormat: 1 };
        let _ = UpdateLayeredWindow(wd.hwnd, None, None, Some(&size), wd.dc, Some(&zero), COLORREF(0), Some(&blend), ULW_ALPHA);
    }

    fn index(&self, hwnd: HWND) -> Option<usize> {
        self.widgets.iter().position(|w| w.hwnd == hwnd)
    }

    fn hit(&self, i: usize, x: i32, y: i32) -> Option<Act> {
        let w = &self.widgets[i];
        let (x, y) = (x as f32 / w.scale, y as f32 / w.scale);
        w.hits.iter().find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom).map(|h| h.1)
    }

    unsafe fn save(&mut self) {
        let text: String = self.places.iter().map(|p| format!("{} {}\n", p.x, p.y)).collect();
        let _ = std::fs::write(home().join("widgets.txt"), text);
    }

    /// Met la fenêtre et son image à la taille demandée.
    unsafe fn fit(&mut self, i: usize) {
        let kind = self.widgets[i].kind;
        let (lw, lh) = dims(kind, &self.conf, self.open);
        let scale = GetDpiForSystem() as f32 / 96.0 * self.conf.size[kind] / 100.0;
        let size = ((lw * scale) as i32, (lh * scale) as i32);
        let w = &mut self.widgets[i];
        w.scale = scale;
        if w.size == size {
            return;
        }
        if let Some((bitmap, bits)) = surface(w.dc, size) {
            SelectObject(w.dc, bitmap);
            let _ = DeleteObject(w.bitmap);
            (w.bitmap, w.bits, w.size) = (bitmap, bits, size);
        }
        // Reste dans l'écran.
        let p = self.places[kind];
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromPoint(POINT { x: p.x, y: p.y }, MONITOR_DEFAULTTONEAREST), &mut info);
        let a = info.rcWork;
        let x = p.x.min(a.right - size.0).max(a.left);
        let y = p.y.min(a.bottom - size.1).max(a.top);
        let _ = SetWindowPos(w.hwnd, HWND_BOTTOM, x, y, size.0, size.1, SWP_NOACTIVATE);
    }

    /// Ouvre ou referme le grand bureau, en fondu avec une petite glissade.
    unsafe fn fold(&mut self) {
        let Some(i) = self.widgets.iter().position(|w| w.kind == DESK) else { return };
        let closing = self.open;
        if closing {
            self.slide(i, false, 110.0);
        }
        self.open = !self.open;
        self.scroll = 0;
        self.tab = 0;
        self.widgets[i].over = None;
        self.alpha = 0;
        self.draw(i);
        self.slide(i, true, if closing { 130.0 } else { 190.0 });
        self.alpha = 255;
        let hwnd = self.widgets[i].hwnd;
        if self.open {
            // on oublie les clics passés, puis on guette un clic ailleurs
            let _ = GetAsyncKeyState(VK_LBUTTON.0 as i32);
            let _ = GetAsyncKeyState(VK_RBUTTON.0 as i32);
            SetTimer(hwnd, 5, 30, None);
        } else {
            let _ = KillTimer(hwnd, 5);
        }
    }

    /// Une image par rafraîchissement de l'écran : seules l'opacité et la position changent.
    unsafe fn slide(&self, i: usize, appear: bool, ms: f32) {
        let w = &self.widgets[i];
        let mut r = RECT::default();
        if GetWindowRect(w.hwnd, &mut r).is_err() {
            return;
        }
        let size = SIZE { cx: w.size.0, cy: w.size.1 };
        let zero = POINT::default();
        let start = std::time::Instant::now();
        loop {
            let t = (start.elapsed().as_secs_f32() * 1000.0 / ms).min(1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            let a = if appear { eased } else { 1.0 - eased };
            let at = POINT { x: r.left, y: r.top + ((1.0 - a) * 18.0 * w.scale) as i32 };
            let blend = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: (a * 255.0) as u8, AlphaFormat: 1 };
            let _ = UpdateLayeredWindow(w.hwnd, None, Some(&at), Some(&size), w.dc, Some(&zero), COLORREF(0), Some(&blend), ULW_ALPHA);
            if t >= 1.0 {
                break;
            }
            let _ = DwmFlush();
        }
    }

    /// Grand bureau ouvert : un clic ailleurs le referme.
    unsafe fn outside(&mut self, i: usize) {
        let hwnd = self.widgets[i].hwnd;
        if !self.open || !self.conf.compact {
            let _ = KillTimer(hwnd, 5);
            return;
        }
        let left = GetAsyncKeyState(VK_LBUTTON.0 as i32);
        let right = GetAsyncKeyState(VK_RBUTTON.0 as i32);
        if left == 0 && right == 0 {
            return;
        }
        let (mut at, mut r) = (POINT::default(), RECT::default());
        if GetCursorPos(&mut at).is_err() || GetWindowRect(hwnd, &mut r).is_err() {
            return;
        }
        let under = WindowFromPoint(at);
        let mut name = [0u16; 32];
        let n = GetClassNameW(under, &mut name) as usize;
        let class = String::from_utf16_lossy(&name[..n]);
        // les trous du widget laissent passer jusqu'au bureau de Windows, et le menu du clic droit compte aussi
        let see_through = ["Progman", "WorkerW", "SysListView32", "#32768"].contains(&class.as_str());
        let inside = under == hwnd || class == "#32768" || (see_through && at.x >= r.left && at.x < r.right && at.y >= r.top && at.y < r.bottom);
        if !inside {
            self.fold();
        }
    }

    /// Prend le clavier pour écrire dans les notes ou les tâches.
    unsafe fn begin(&mut self, i: usize) {
        let w = &self.widgets[i];
        if w.kind != NOTES && w.kind != TASKS {
            return;
        }
        let (kind, hwnd) = (w.kind, w.hwnd);
        self.writing = Some(kind);
        self.draft.clear();
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
        self.draw(i);
    }

    unsafe fn redraw(&mut self, kind: usize) {
        if let Some(i) = self.widgets.iter().position(|w| w.kind == kind) {
            self.draw(i);
        }
    }

    unsafe fn finish(&mut self) {
        let Some(kind) = self.writing.take() else { return };
        if kind == TASKS {
            self.add_task();
        }
        self.redraw(kind);
    }

    fn add_task(&mut self) {
        let text = std::mem::take(&mut self.draft);
        if !text.trim().is_empty() {
            let mut list = tasks();
            list.push((false, text.trim().to_string()));
            save_tasks(&list);
        }
    }

    unsafe fn typed(&mut self, c: char) {
        let Some(kind) = self.writing else { return };
        if c == '\u{1b}' {
            return self.finish();
        }
        // Ctrl+V colle
        let added = if c == '\u{16}' { clipboard() } else if c == '\r' { "\n".into() } else if c.is_control() { String::new() } else { c.to_string() };
        if kind == NOTES {
            let path = home().join("notes.txt");
            let mut text = std::fs::read_to_string(&path).unwrap_or_default();
            if c == '\u{8}' {
                text.pop();
            } else if text.len() < 20_000 {
                text.push_str(&added.replace('\r', ""));
            }
            let _ = std::fs::write(path, text);
        } else if c == '\u{8}' {
            self.draft.pop();
        } else if c == '\r' {
            self.add_task();
        } else if self.draft.len() < 200 {
            self.draft.push_str(added.lines().next().unwrap_or(""));
        }
        self.redraw(kind);
    }

    /// Chaque seconde : le minuteur avance et sonne une fois à la fin.
    unsafe fn tick(&mut self) {
        // Une fois par minute, la mémoire qui ne sert pas retourne à Windows.
        self.ticks += 1;
        if self.ticks % 60 == 15 {
            let me = windows::Win32::System::Threading::GetCurrentProcess();
            let _ = windows::Win32::System::Threading::SetProcessWorkingSetSize(me, usize::MAX, usize::MAX);
        }
        let Some(until) = self.until else { return };
        if !self.rang && std::time::Instant::now() >= until {
            self.rang = true;
            for _ in 0..3 {
                let _ = MessageBeep(MB_ICONASTERISK);
            }
        }
        self.redraw(TIMER);
    }

    unsafe fn click(&mut self, i: usize, x: i32, y: i32) {
        let app = self;
        match app.hit(i, x, y) {
                Some(Act::Fold) => app.fold(),
                Some(Act::Write) => app.begin(i),
                Some(Act::Check(n)) => {
                    let mut list = tasks();
                    if let Some(t) = list.get_mut(n) {
                        t.0 = !t.0;
                    }
                    save_tasks(&list);
                    app.draw(i);
                }
                Some(Act::Clean) => {
                    let mut list = tasks();
                    list.retain(|t| !t.0);
                    save_tasks(&list);
                    app.draw(i);
                }
                Some(Act::Minutes(n)) => {
                    app.until = Some(std::time::Instant::now() + Duration::from_secs(n * 60));
                    app.rang = false;
                    app.draw(i);
                }
                Some(Act::Stop) => {
                    app.until = None;
                    app.draw(i);
                }
                Some(Act::Spotify) => spotify(),
                Some(Act::Prev) => command(0),
                Some(Act::Play) => command(1),
                Some(Act::Next) => command(2),
                Some(Act::Tab(t)) => {
                    app.tab = t;
                    app.scroll = 0;
                    app.draw(i);
                }
                Some(Act::Open(n)) => {
                    if let Some(it) = filtered(&app.items, app.tab).get(n) {
                        let p = wide(&it.path.to_string_lossy());
                        ShellExecuteW(None, w!("open"), PCWSTR(p.as_ptr()), None, None, SW_SHOWNORMAL);
                    }
                }
                None => {}
        }
    }

    /// Applique les réglages changés depuis la barre.
    unsafe fn follow(&mut self) {
        let stamp = std::fs::metadata(wconf::path()).and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH);
        if stamp != self.stamp {
            self.stamp = stamp;
            self.apply(wconf::load());
        }
    }

    unsafe fn apply(&mut self, conf: wconf::Conf) {
        let icons = conf.icons != self.conf.icons;
        self.conf = conf;
        if icons {
            show_icons(self.conf.icons);
        }
        for i in 0..self.widgets.len() {
            self.draw(i);
            let w = &self.widgets[i];
            let _ = ShowWindow(w.hwnd, if self.conf.show[w.kind] { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
    }
}

// ---------------------------------------------------------------- icônes du bureau et démarrage

unsafe fn icon_list() -> Option<(HWND, HWND)> {
    let mut view = FindWindowExW(FindWindowW(w!("Progman"), None).ok()?, None, w!("SHELLDLL_DefView"), None).ok();
    let mut after = HWND::default();
    while view.is_none() {
        after = FindWindowExW(None, after, w!("WorkerW"), None).ok()?;
        view = FindWindowExW(after, None, w!("SHELLDLL_DefView"), None).ok();
    }
    let view = view?;
    let list = FindWindowExW(view, None, w!("SysListView32"), None).ok()?;
    Some((view, list))
}

unsafe fn icons_shown() -> bool {
    icon_list().is_some_and(|(_, list)| IsWindowVisible(list).as_bool())
}

/// Affiche ou cache les icônes du bureau, comme le menu « Affichage » de Windows.
/// Aucun fichier n'est déplacé.
unsafe fn show_icons(show: bool) {
    if let Some((view, _)) = icon_list() {
        if icons_shown() != show {
            SendMessageW(view, WM_COMMAND, WPARAM(0x7402), LPARAM(0));
        }
    }
}

const RUN: &str = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run";

fn reg(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("reg.exe").args(args).creation_flags(0x0800_0000).status().is_ok_and(|s| s.success())
}

fn starts() -> bool {
    reg(&["query", RUN, "/v", "WidgetsVerre"])
}

fn set_start(on: bool) {
    if on {
        let exe = std::env::current_exe().map(|p| format!("\"{}\"", p.display())).unwrap_or_default();
        reg(&["add", RUN, "/v", "WidgetsVerre", "/t", "REG_SZ", "/d", &exe, "/f"]);
    } else {
        reg(&["delete", RUN, "/v", "WidgetsVerre", "/f"]);
    }
}

unsafe fn menu(app: &mut App, hwnd: HWND) {
    let Ok(m) = CreatePopupMenu() else { return };
    let check = |on: bool| if on { MF_STRING | MF_CHECKED } else { MF_STRING };
    for (i, name) in NAMES.iter().enumerate() {
        let t = wide(&format!("Widget {name}"));
        let _ = AppendMenuW(m, check(app.conf.show[i]), 10 + i, PCWSTR(t.as_ptr()));
    }
    let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
    let kind = app.index(hwnd).map(|i| app.widgets[i].kind).unwrap_or(0);
    if let Ok(styles) = CreatePopupMenu() {
        for (n, name) in wconf::STYLES.iter().enumerate() {
            let t = wide(name);
            let _ = AppendMenuW(styles, check(app.conf.skin[kind] == n), 40 + n, PCWSTR(t.as_ptr()));
        }
        let _ = AppendMenuW(styles, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(styles, MF_STRING, 47, w!("Mettre ce style partout"));
        let _ = AppendMenuW(m, MF_POPUP, styles.0 as usize, w!("Style de ce widget"));
    }
    let _ = AppendMenuW(m, check(app.conf.lock[kind]), 30, w!("Verrouiller ce widget"));
    let _ = AppendMenuW(m, check(app.conf.lock.iter().all(|&l| l)), 31, w!("Verrouiller tous les widgets"));
    let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(m, check(icons_shown()), 20, w!("Icônes du bureau"));
    let starting = starts();
    let _ = AppendMenuW(m, check(starting), 21, w!("Lancer avec Windows"));
    let _ = AppendMenuW(m, MF_STRING, 22, w!("Quitter et remettre les icônes"));
    let mut p = POINT::default();
    let _ = GetCursorPos(&mut p);
    let _ = SetForegroundWindow(hwnd);
    let chosen = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, 0, hwnd, None).0 as usize;
    let _ = DestroyMenu(m);
    let mut conf = app.conf.clone();
    match chosen {
        10..=19 => conf.show[chosen - 10] = !conf.show[chosen - 10],
        30 => conf.lock[kind] = !conf.lock[kind],
        40..=46 => conf.skin[kind] = chosen - 40,
        47 => conf.skin = [conf.skin[kind]; N],
        31 => conf.lock = [!conf.lock.iter().all(|&l| l); N],
        20 => conf.icons = !icons_shown(),
        21 => set_start(!starting),
        22 => {
            show_icons(true);
            PostQuitMessage(0);
        }
        _ => {}
    }
    if conf != app.conf {
        wconf::save(&conf);
        app.apply(conf);
    }
}

// ---------------------------------------------------------------- fenêtres

unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let x = (lp.0 & 0xffff) as i16 as i32;
    let y = ((lp.0 >> 16) & 0xffff) as i16 as i32;
    if m == WM_WINDOWPOSCHANGING {
        // Toujours tout en dessous : un widget ne passe jamais devant une appli.
        let p = &mut *(lp.0 as *mut WINDOWPOS);
        p.hwndInsertAfter = HWND_BOTTOM;
        p.flags &= !SWP_NOZORDER;
        return LRESULT(0);
    }
    let mut start_drag = false;
    let handled = APP.with(|cell| {
        // Le menu et le déplacement relancent des messages : on ne s'y reprend pas à deux fois.
        let Ok(mut borrow) = cell.try_borrow_mut() else { return false };
        let Some(app) = borrow.as_mut() else { return false };
        let Some(i) = app.index(h) else { return false };
        match m {
            WM_APP => app.draw(i),
            WM_TIMER if wp.0 == 2 => app.follow(),
            WM_TIMER if wp.0 == 3 => app.tick(),
            WM_TIMER if wp.0 == 5 => app.outside(i),
            WM_TIMER => app.draw(i),
            WM_CHAR => app.typed(char::from_u32(wp.0 as u32).unwrap_or('\0')),
            WM_KILLFOCUS => app.finish(),
            WM_MOUSEMOVE => {
                let over = app.hit(i, x, y);
                if over != app.widgets[i].over {
                    app.widgets[i].over = over;
                    app.draw(i);
                }
                let mut track = windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT>() as u32,
                    dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::TME_LEAVE,
                    hwndTrack: h,
                    dwHoverTime: 0,
                };
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::TrackMouseEvent(&mut track);
            }
            0x02A3 => {
                app.widgets[i].over = None;
                app.draw(i);
            }
            WM_LBUTTONDOWN => start_drag = true,
            WM_MOUSEWHEEL => {
                if app.widgets[i].kind == DESK {
                    let delta = ((wp.0 >> 16) & 0xffff) as i16;
                    app.scroll = if delta < 0 { app.scroll + 1 } else { app.scroll.saturating_sub(1) };
                    app.draw(i);
                }
            }
            WM_RBUTTONUP => menu(app, h),
            _ => return false,
        }
        true
    });
    if start_drag {
        let locked = APP.with(|cell| {
            let Ok(mut b) = cell.try_borrow_mut() else { return false };
            let Some(app) = b.as_mut() else { return false };
            let Some(i) = app.index(h) else { return false };
            let locked = app.conf.lock[app.widgets[i].kind];
            if locked {
                app.click(i, x, y);
            }
            locked
        });
        if locked {
            return LRESULT(0);
        }
        let (mut before, mut after) = (RECT::default(), RECT::default());
        let _ = GetWindowRect(h, &mut before);
        let _ = ReleaseCapture();
        SendMessageW(h, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
        let _ = GetWindowRect(h, &mut after);
        APP.with(|cell| {
            if let Ok(mut b) = cell.try_borrow_mut() {
                if let Some(app) = b.as_mut() {
                    if let Some(i) = app.index(h) {
                        if before != after {
                            // la nouvelle place est gardée, même déplacé ouvert
                            app.places[app.widgets[i].kind] = Place { x: after.left, y: after.top };
                            app.save();
                        } else {
                            // pas bougé : c'était un clic
                            app.click(i, x, y);
                        }
                    }
                }
            }
        });
    }
    if handled {
        return LRESULT(0);
    }
    DefWindowProcW(h, m, wp, lp)
}

unsafe fn run(shot: Option<String>) -> windows::core::Result<()> {
    // Désinstallation : les icônes du bureau reviennent et rien ne se relance.
    if std::env::args().any(|a| a == "--retirer") {
        show_icons(true);
        set_start(false);
        return Ok(());
    }
    if std::env::args().any(|a| a == "--spotify") {
        spotify();
        std::thread::sleep(Duration::from_secs(10));
        return Ok(());
    }
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
    let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
    let imaging: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;

    let instance = GetModuleHandleW(None)?;
    let class = w!("VerreWidget");
    let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: instance.into(), lpszClassName: class, hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() };
    RegisterClassW(&wc);

    // Place de départ : à droite de l'écran principal.
    let mut area = RECT::default();
    SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut area as *mut _ as *mut _), Default::default())?;
    let scale = GetDpiForSystem() as f32 / 96.0;
    let at = |dx: f32, dy: f32| Place { x: area.right - (dx * scale) as i32, y: area.top + (dy * scale) as i32 };
    let places = load_places([at(360.0, 30.0), at(360.0, 215.0), at(360.0, 480.0), at(980.0, 30.0), at(360.0, 660.0), at(360.0, 790.0), at(660.0, 660.0), at(980.0, 500.0), at(690.0, 500.0), at(690.0, 760.0)]);

    // Rattachés au bureau : « Afficher le bureau » ne les fait pas disparaître.
    let owner = FindWindowW(w!("Progman"), None).unwrap_or_default();
    let mut widgets = Vec::new();
    let conf = wconf::load();
    for kind in 0..N {
        let (lw, lh) = dims(kind, &conf, false);
        let scale = scale * conf.size[kind] / 100.0;
        let size = ((lw * scale) as i32, (lh * scale) as i32);
        let p = places[kind];
        let title = wide(NAMES[kind]);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            p.x,
            p.y,
            size.0,
            size.1,
            owner,
            None,
            instance,
            None,
        )?;
        let dc = CreateCompatibleDC(None);
        let (bitmap, bits) = surface(dc, size).ok_or_else(windows::core::Error::from_win32)?;
        SelectObject(dc, bitmap);
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let target = factory.CreateDCRenderTarget(&props)?;
        widgets.push(Widget { hwnd, kind, scale, dc, bitmap, bits, size, target, hits: Vec::new(), over: None });
    }
    let first = !home().join("widgets.txt").exists();
    let mut app = App { factory, write, imaging, widgets, places, items: desktop(), tab: 0, scroll: 0, icons: HashMap::new(), listed: SystemTime::now(), conf, open: false, alpha: 255, writing: None, draft: String::new(), until: None, rang: false, stamp: UNIX_EPOCH, ticks: 0 };

    if let Some(path) = shot {
        watch_usage();
        watch_music();
        watch_weather();
        watch_system();
        std::thread::sleep(Duration::from_secs(if std::env::args().any(|a| a == "--vite") { 3 } else { 45 }));
        app.open = std::env::args().any(|a| a == "--ouvert");
        if let Some(n) = std::env::args().find_map(|a| a.strip_prefix("--style=").and_then(|n| n.parse::<usize>().ok())) {
            app.conf.skin = [n; N];
        }
        for i in 0..N {
            app.draw(i);
            save_png(&app.widgets[i], &format!("{path}-{i}.png"));
        }
        return Ok(());
    }

    for (i, wd) in app.widgets.iter().enumerate() {
        WINDOWS[wd.kind].store(wd.hwnd.0 as isize, Ordering::SeqCst);
        app.draw_later(i);
        if app.conf.show[wd.kind] {
            let _ = ShowWindow(wd.hwnd, SW_SHOWNOACTIVATE);
        }
    }
    if first {
        // Première fois : bureau dégagé et widgets au démarrage (les deux se décochent au clic droit).
        set_start(true);
        app.save();
    }
    wconf::save(&app.conf);
    show_icons(app.conf.icons);
    SetTimer(app.widgets[HOUR].hwnd, 1, 5000, None);
    SetTimer(app.widgets[HOUR].hwnd, 2, 400, None);
    SetTimer(app.widgets[HOUR].hwnd, 3, 1000, None);
    SetTimer(app.widgets[DESK].hwnd, 1, 15000, None);
    APP.with(|a| *a.borrow_mut() = Some(app));
    watch_usage();
    watch_music();
    watch_weather();
    watch_system();
    for kind in 0..N {
        refresh(kind);
    }
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    Ok(())
}

impl App {
    /// Le premier dessin passe par la file de messages, une fois tout en place.
    fn draw_later(&self, i: usize) {
        unsafe {
            let _ = PostMessageW(self.widgets[i].hwnd, WM_APP, WPARAM(0), LPARAM(0));
        }
    }
}

/// Contrôle en image, avec sa transparence.
unsafe fn save_png(w: &Widget, path: &str) {
    let _ = GdiFlush();
    let src = std::slice::from_raw_parts(w.bits, (w.size.0 * w.size.1 * 4) as usize);
    let mut out = Vec::with_capacity(src.len());
    for p in src.chunks_exact(4) {
        let a = p[3] as u32;
        for k in [2, 1, 0] {
            out.push(if a == 0 { 0 } else { (p[k] as u32 * 255 / a).min(255) as u8 });
        }
        out.push(p[3]);
    }
    let Ok(file) = std::fs::File::create(path) else { return };
    let mut enc = png::Encoder::new(file, w.size.0 as u32, w.size.1 as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    if let Ok(mut writer) = enc.write_header() {
        let _ = writer.write_image_data(&out);
    }
}

/// Une image en mémoire que Direct2D remplit et que la fenêtre affiche.
unsafe fn surface(dc: HDC, size: (i32, i32)) -> Option<(HBITMAP, *mut u8)> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: size.0, biHeight: -size.1, biPlanes: 1, biBitCount: 32, ..Default::default() },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    Some((bitmap, bits as *mut u8))
}

fn main() {
    let shot = std::env::args().find_map(|a| a.strip_prefix("--shot=").map(str::to_string));
    unsafe {
        if shot.is_none() {
            let one = CreateMutexW(None, true, w!("WidgetsVerreUnique"));
            if one.is_err() || GetLastError() == ERROR_ALREADY_EXISTS {
                return;
            }
        }
        if let Err(e) = run(shot) {
            let _ = std::fs::write(home().join("widgets-erreur.log"), format!("{e:?}"));
        }
    }
}

#![windows_subsystem = "windows"]
//! Courrier : ta boîte Gmail sans les pubs. Connexion IMAP chiffrée, directement chez Google.
#[path = "../gfx.rs"]
mod gfx;
#[path = "../glass.rs"]
mod glass;
#[path = "../otp.rs"]
mod otp;

use gfx::{color, rect, wide, Gfx, Pane};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Security::Cryptography::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

const W: f32 = 900.0;
const H: f32 = 640.0;
const ROW: f32 = 54.0;
const VISIBLE: usize = 10;
/// (nom de l'onglet, recherche Gmail)
const TABS: [(&str, &str); 3] = [
    ("Principal", "in:inbox category:primary"),
    ("Pubs", "in:inbox category:promotions"),
    ("Réseaux", "in:inbox category:social"),
];

#[derive(Clone, Default)]
struct Mail {
    uid: u32,
    from: String,
    subject: String,
    date: String,
    unread: bool,
}

#[derive(Default)]
struct State {
    connected: bool,
    busy: bool,
    error: String,
    lists: [Vec<Mail>; 3],
    body: Option<(u32, Vec<String>)>,
}

enum Ask {
    Login(String, String),
    Refresh,
    Read(u32),
    /// Sort ces mails de la boîte de réception (ils restent dans « Tous les messages »).
    Archive(Vec<u32>),
}

type Session = imap::Session<native_tls::TlsStream<std::net::TcpStream>>;

fn connect(user: &str, password: &str) -> Result<Session, String> {
    let tls = native_tls::TlsConnector::new().map_err(|e| e.to_string())?;
    let client = imap::connect(("imap.gmail.com", 993), "imap.gmail.com", &tls).map_err(|e| format!("Pas de connexion : {e}"))?;
    let mut s = client
        .login(user, password)
        .map_err(|_| "Google refuse la connexion. Vérifie l'adresse et le mot de passe d'application.".to_string())?;
    s.select("INBOX").map_err(|e| e.to_string())?;
    Ok(s)
}

fn list(s: &mut Session, query: &str) -> imap::error::Result<Vec<Mail>> {
    let mut ids: Vec<u32> = s.uid_search(format!("X-GM-RAW \"{query}\""))?.into_iter().collect();
    ids.sort_unstable_by(|a, b| b.cmp(a));
    ids.truncate(60);
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let set = ids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let fetched = s.uid_fetch(set, "(UID FLAGS BODY.PEEK[HEADER.FIELDS (FROM SUBJECT DATE)])")?;
    let mut mails: Vec<Mail> = fetched
        .iter()
        .filter_map(|f| {
            let m = mail_parser::MessageParser::default().parse(f.header()?)?;
            let from = m.from().and_then(|a| a.first()).and_then(|a| a.name().or(a.address())).unwrap_or("?").to_string();
            Some(Mail {
                uid: f.uid?,
                from,
                subject: m.subject().unwrap_or("(sans objet)").to_string(),
                date: m.date().map(|d| format!("{:02}/{:02} {:02}:{:02}", d.day, d.month, d.hour, d.minute)).unwrap_or_default(),
                unread: !f.flags().iter().any(|x| matches!(x, imap::types::Flag::Seen)),
            })
        })
        .collect();
    mails.sort_by(|a, b| b.uid.cmp(&a.uid));
    Ok(mails)
}

/// Coupe le texte en lignes d'environ `width` caractères.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let mut current = String::new();
        for word in line.split_whitespace() {
            let word: String = word.chars().take(width).collect();
            if !current.is_empty() && current.chars().count() + word.chars().count() + 1 > width {
                out.push(std::mem::take(&mut current));
            }
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(&word);
        }
        // Pas plus d'une ligne vide de suite.
        if !current.is_empty() || out.last().is_some_and(|l| !l.is_empty()) {
            out.push(current);
        }
        if out.len() > 600 {
            break;
        }
    }
    out
}

fn body(s: &mut Session, uid: u32) -> imap::error::Result<Vec<String>> {
    let fetched = s.uid_fetch(uid.to_string(), "BODY[]")?;
    let text = fetched
        .iter()
        .next()
        .and_then(|f| f.body())
        .and_then(|raw| mail_parser::MessageParser::default().parse(raw).and_then(|m| m.body_text(0).map(|t| t.into_owned())))
        .unwrap_or_else(|| "(Ce mail n'a pas de texte lisible : ouvre-le dans Gmail.)".into());
    Ok(wrap(&text, 108))
}

fn worker(rx: Receiver<Ask>, state: Arc<Mutex<State>>) {
    let mut account: Option<(String, String)> = None;
    let mut session: Option<Session> = None;
    loop {
        // Sans rien à faire, la boîte se relit toutes les deux minutes.
        let ask = match rx.recv_timeout(std::time::Duration::from_secs(120)) {
            Ok(a) => a,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ask::Refresh,
            Err(_) => return,
        };
        if let Ask::Login(user, password) = &ask {
            account = Some((user.clone(), password.clone()));
            session = None;
        }
        let Some((user, password)) = &account else { continue };
        state.lock().unwrap().busy = true;
        // La connexion a pu se couper depuis la dernière fois.
        if session.as_mut().is_some_and(|s| s.noop().is_err()) {
            session = None;
        }
        if session.is_none() {
            match connect(user, password) {
                Ok(s) => {
                    session = Some(s);
                    if matches!(ask, Ask::Login(..)) {
                        remember(user, password);
                    }
                }
                Err(e) => {
                    let mut st = state.lock().unwrap();
                    st.error = e;
                    st.busy = false;
                    st.connected = false;
                    continue;
                }
            }
        }
        let s = session.as_mut().unwrap();
        let mut reload = matches!(ask, Ask::Login(..) | Ask::Refresh);
        let result: imap::error::Result<()> = (|| {
            match &ask {
                Ask::Read(uid) => {
                    let lines = body(s, *uid)?;
                    let mut st = state.lock().unwrap();
                    st.body = Some((*uid, lines));
                    st.lists.iter_mut().flatten().filter(|m| m.uid == *uid).for_each(|m| m.unread = false);
                }
                Ask::Archive(ids) if !ids.is_empty() => {
                    let set = ids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
                    s.uid_store(set, "-X-GM-LABELS (\\Inbox)")?;
                    reload = true;
                }
                _ => {}
            }
            if reload {
                for (i, (_, query)) in TABS.iter().enumerate() {
                    let mails = list(s, query)?;
                    let mut st = state.lock().unwrap();
                    st.lists[i] = mails;
                    st.connected = true;
                }
            }
            Ok(())
        })();
        let mut st = state.lock().unwrap();
        st.busy = false;
        st.error = result.err().map(|e| e.to_string()).unwrap_or_default();
    }
}

fn file() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("courrier.bin"))).unwrap_or_default()
}

/// Chiffre ou déchiffre avec la clé de ta session Windows.
fn protect(data: &[u8], encrypt: bool) -> Option<Vec<u8>> {
    unsafe {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        if encrypt {
            CryptProtectData(&input, PCWSTR::null(), None, None, None, 0, &mut out).ok()?;
        } else {
            CryptUnprotectData(&input, None, None, None, None, 0, &mut out).ok()?;
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(HLOCAL(out.pbData as *mut _));
        Some(v)
    }
}

fn remember(user: &str, password: &str) {
    if let Some(v) = protect(format!("{user}\n{password}").as_bytes(), true) {
        let _ = std::fs::write(file(), v);
    }
}

fn saved() -> Option<(String, String)> {
    let v = protect(&std::fs::read(file()).ok()?, false)?;
    let text = String::from_utf8(v).ok()?;
    let (u, p) = text.split_once('\n')?;
    Some((u.into(), p.into()))
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    Close,
    Minimize,
    Field(usize),
    Login,
    Help,
    Tab(usize),
    Open(usize),
    Back,
    Refresh,
    ArchiveAll,
    ArchiveOne,
    Web,
    Logout,
    Nothing,
}

enum Event {
    Move(f32, f32),
    Up(f32, f32),
    Wheel(i16),
    Char(char),
    Quit,
}

thread_local!(static EVENTS: RefCell<Vec<Event>> = RefCell::new(Vec::new()));

unsafe extern "system" fn wndproc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let s = (GetWindowLongPtrW(h, GWLP_USERDATA).max(1)) as f32 / 1000.0;
    let x = (l.0 & 0xffff) as i16 as f32 / s;
    let y = ((l.0 >> 16) & 0xffff) as i16 as f32 / s;
    let e = match msg {
        WM_MOUSEMOVE => Event::Move(x, y),
        WM_LBUTTONUP => Event::Up(x, y),
        WM_MOUSEWHEEL => Event::Wheel((w.0 >> 16) as i16),
        WM_CHAR => Event::Char(char::from_u32(w.0 as u32).unwrap_or('\0')),
        WM_CLOSE | WM_DESTROY => Event::Quit,
        _ => return DefWindowProcW(h, msg, w, l),
    };
    EVENTS.with(|q| q.borrow_mut().push(e));
    LRESULT(0)
}

unsafe fn clipboard() -> String {
    let mut out = String::new();
    if OpenClipboard(None).is_ok() {
        if let Ok(h) = GetClipboardData(13) {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if !p.is_null() {
                let len = (0..200).take_while(|&i| *p.add(i) != 0).count();
                out = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
                let _ = GlobalUnlock(g);
            }
        }
        let _ = CloseClipboard();
    }
    out.trim().to_string()
}

unsafe fn open(path: &str) {
    ShellExecuteW(None, w!("open"), PCWSTR(wide(path).as_ptr()), None, None, SW_SHOWNORMAL);
}

struct App {
    g: Gfx,
    state: Arc<Mutex<State>>,
    ask: Sender<Ask>,
    fields: [String; 2],
    focus: usize,
    tab: usize,
    top: usize,
    reading: Option<Mail>,
    line: usize,
    over: Act,
    hits: Vec<(D2D_RECT_F, Act)>,
}

impl App {
    fn hit(&self, x: f32, y: f32) -> Act {
        self.hits.iter().rev().find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom).map(|h| h.1).unwrap_or(Act::Nothing)
    }

    fn login(&mut self) {
        let user = self.fields[0].trim().to_string();
        let password = self.fields[1].replace(' ', "");
        if user.contains('@') && password.len() >= 8 {
            self.state.lock().unwrap().error.clear();
            let _ = self.ask.send(Ask::Login(user, password));
        } else {
            self.state.lock().unwrap().error = "Mets ton adresse Gmail et le mot de passe d'application.".into();
        }
    }

    unsafe fn button(&mut self, r: D2D_RECT_F, text: &str, act: Act, strong: bool) {
        let hover = self.over == act;
        let fill = if strong {
            color(0.22, 0.54, 0.95, if hover { 1.0 } else { 0.85 })
        } else {
            color(1.0, 1.0, 1.0, if hover { 0.18 } else { 0.09 })
        };
        self.g.fill(r, 10.0, fill);
        self.g.text(text, r, 12.5, strong, true, color(1.0, 1.0, 1.0, 0.95));
        self.hits.push((r, act));
    }

    unsafe fn text(&self, s: &str, x: f32, y: f32, w: f32, size: f32, bold: bool, alpha: f32) {
        self.g.text(s, rect(x, y, w, size + 10.0), size, bold, false, color(1.0, 1.0, 1.0, alpha));
    }

    unsafe fn draw(&mut self, save: Option<&str>) -> windows::core::Result<()> {
        let back = Pane { r: rect(0.0, 0.0, W, H), radius: 20.0 };
        self.g.begin(&[(&back, 1.0)], save.is_some());
        self.hits.clear();
        self.g.fill(back.r, 20.0, color(0.07, 0.08, 0.11, 0.80));
        self.g.stroke(rect(0.5, 0.5, W - 1.0, H - 1.0), 20.0, color(1.0, 1.0, 1.0, 0.14), 1.0);
        self.text("Courrier", 24.0, 16.0, 200.0, 17.0, true, 0.97);
        self.button(rect(W - 46.0, 14.0, 30.0, 28.0), "✕", Act::Close, false);
        self.button(rect(W - 82.0, 14.0, 30.0, 28.0), "—", Act::Minimize, false);

        let st = self.state.lock().unwrap();
        let (connected, busy, error) = (st.connected, st.busy, st.error.clone());
        let mails = st.lists[self.tab].clone();
        let counts = [st.lists[0].len(), st.lists[1].len(), st.lists[2].len()];
        let body = st.body.clone();
        drop(st);

        if !connected {
            self.text("Connecte ta boîte Gmail", 250.0, 90.0, 420.0, 20.0, true, 0.97);
            for (i, line) in [
                "1. Active la validation en deux étapes sur ton compte Google.",
                "2. Crée un « mot de passe d'application » (bouton ci-dessous).",
                "3. Colle-le ici avec Ctrl + V. Il reste chiffré sur ce PC.",
            ]
            .iter()
            .enumerate()
            {
                self.text(line, 250.0, 132.0 + i as f32 * 24.0, 480.0, 13.0, false, 0.75);
            }
            self.button(rect(250.0, 214.0, 400.0, 34.0), "Ouvrir la page Google des mots de passe d'application", Act::Help, false);
            for (i, hint) in ["Adresse Gmail", "Mot de passe d'application (16 lettres)"].iter().enumerate() {
                let r = rect(250.0, 270.0 + i as f32 * 56.0, 400.0, 42.0);
                self.g.fill(r, 11.0, color(1.0, 1.0, 1.0, 0.09));
                if self.focus == i {
                    self.g.stroke(r, 11.0, color(0.36, 0.66, 0.95, 1.0), 1.5);
                }
                let shown = if self.fields[i].is_empty() {
                    hint.to_string()
                } else if i == 1 {
                    "•".repeat(self.fields[i].chars().count())
                } else {
                    self.fields[i].clone()
                };
                self.text(&shown, r.left + 14.0, r.top + 10.0, 380.0, 13.5, false, if self.fields[i].is_empty() { 0.45 } else { 0.96 });
                self.hits.push((r, Act::Field(i)));
            }
            self.button(rect(250.0, 390.0, 400.0, 40.0), if busy { "Connexion…" } else { "Se connecter" }, Act::Login, true);
            self.text(&error, 250.0, 446.0, 620.0, 12.0, false, 0.9);
        } else if let Some(mail) = self.reading.clone() {
            self.button(rect(24.0, 56.0, 90.0, 30.0), "‹ Retour", Act::Back, false);
            self.button(rect(122.0, 56.0, 150.0, 30.0), "Archiver", Act::ArchiveOne, false);
            self.button(rect(280.0, 56.0, 150.0, 30.0), "Ouvrir Gmail", Act::Web, false);
            self.text(&mail.subject, 24.0, 98.0, W - 48.0, 16.0, true, 0.97);
            self.text(&format!("{}  ·  {}", mail.from, mail.date), 24.0, 122.0, W - 48.0, 12.0, false, 0.6);
            self.g.line(24.0, 150.0, W - 24.0, 150.0, color(1.0, 1.0, 1.0, 0.12), 1.0);
            match &body {
                Some((uid, lines)) if *uid == mail.uid => {
                    for (i, l) in lines.iter().skip(self.line).take(23).enumerate() {
                        self.text(l, 24.0, 160.0 + i as f32 * 20.0, W - 48.0, 13.0, false, 0.9);
                    }
                }
                _ => self.text("Chargement…", 24.0, 170.0, 300.0, 13.0, false, 0.6),
            }
        } else {
            for (i, (name, _)) in TABS.iter().enumerate() {
                let r = rect(24.0 + i as f32 * 140.0, 56.0, 134.0, 30.0);
                self.button(r, &format!("{name}  {}", counts[i]), Act::Tab(i), self.tab == i);
            }
            self.button(rect(W - 130.0, 56.0, 106.0, 30.0), if busy { "…" } else { "Actualiser" }, Act::Refresh, false);
            if self.tab > 0 && !mails.is_empty() {
                self.button(rect(W - 316.0, 56.0, 178.0, 30.0), "Archiver tout l'onglet", Act::ArchiveAll, false);
            }
            for (i, m) in mails.iter().enumerate().skip(self.top).take(VISIBLE) {
                let r = rect(16.0, 98.0 + (i - self.top) as f32 * ROW, W - 32.0, ROW - 4.0);
                if self.over == Act::Open(i) {
                    self.g.fill(r, 11.0, color(1.0, 1.0, 1.0, 0.11));
                }
                if m.unread {
                    self.g.fill(rect(r.left + 8.0, r.top + 21.0, 8.0, 8.0), 4.0, color(0.36, 0.72, 1.0, 1.0));
                }
                self.text(&m.from, r.left + 26.0, r.top + 4.0, 500.0, 13.5, m.unread, 0.97);
                self.text(&m.date, r.right - 100.0, r.top + 4.0, 90.0, 11.5, false, 0.55);
                self.text(&m.subject, r.left + 26.0, r.top + 26.0, r.right - r.left - 50.0, 12.0, false, 0.68);
                self.hits.push((r, Act::Open(i)));
            }
            if mails.is_empty() {
                self.text(if busy { "Chargement…" } else { "Rien ici." }, 30.0, 120.0, 300.0, 13.0, false, 0.6);
            }
            self.text(&error, 24.0, H - 34.0, 600.0, 11.5, false, 0.8);
            self.button(rect(W - 130.0, H - 38.0, 106.0, 26.0), "Déconnecter", Act::Logout, false);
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

    unsafe fn click(&mut self, act: Act, hwnd: HWND) -> bool {
        match act {
            Act::Close => return true,
            Act::Minimize => {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
            Act::Field(i) => self.focus = i,
            Act::Login => self.login(),
            Act::Help => open("https://myaccount.google.com/apppasswords"),
            Act::Tab(i) => (self.tab, self.top) = (i, 0),
            Act::Open(i) => {
                let mail = self.state.lock().unwrap().lists[self.tab].get(i).cloned();
                if let Some(m) = mail {
                    let _ = self.ask.send(Ask::Read(m.uid));
                    self.reading = Some(m);
                    self.line = 0;
                }
            }
            Act::Back => self.reading = None,
            Act::Refresh => {
                let _ = self.ask.send(Ask::Refresh);
            }
            Act::ArchiveAll => {
                let ids = self.state.lock().unwrap().lists[self.tab].iter().map(|m| m.uid).collect();
                let _ = self.ask.send(Ask::Archive(ids));
            }
            Act::ArchiveOne => {
                if let Some(m) = self.reading.take() {
                    let _ = self.ask.send(Ask::Archive(vec![m.uid]));
                }
            }
            Act::Web => open("https://mail.google.com/"),
            Act::Logout => {
                let _ = std::fs::remove_file(file());
                return true;
            }
            Act::Nothing => {}
        }
        false
    }
}

/// Le code de connexion le plus récent reçu depuis hier : (code, expéditeur).
fn latest_code() -> Result<(String, String), String> {
    let (user, password) = saved().ok_or("Connecte d'abord ta boîte dans Courrier")?;
    let mut s = connect(&user, &password)?;
    let slow = |_| "Gmail n'a pas répondu, réessaie".to_string();
    let mails = list(&mut s, "newer_than:1d").map_err(slow)?;
    for mail in mails.iter().take(8) {
        // PEEK : le mail reste « non lu ».
        let fetched = s.uid_fetch(mail.uid.to_string(), "BODY.PEEK[]").map_err(slow)?;
        let text = fetched
            .iter()
            .next()
            .and_then(|f| f.body())
            .and_then(|raw| mail_parser::MessageParser::default().parse(raw).and_then(|m| m.body_text(0).map(|t| t.into_owned())))
            .unwrap_or_default();
        if let Some(code) = otp::find(&mail.subject, &text) {
            let _ = s.logout();
            return Ok((code, mail.from.clone()));
        }
    }
    let _ = s.logout();
    Err("Aucun code dans tes derniers mails".into())
}

fn main() {
    // --code : la barre demande le dernier code ; la réponse part sur la sortie, sans fenêtre.
    if std::env::args().any(|a| a == "--code") {
        match latest_code() {
            Ok((code, from)) => println!("OK\t{code}\t{}", from.replace(['\t', '\n'], " ")),
            Err(why) => println!("ERR\t{why}"),
        }
        return;
    }
    unsafe {
        let _ = run();
    }
}

unsafe fn run() -> windows::core::Result<()> {
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    OleInitialize(None)?;
    // --shot=chemin.png : contrôle de l'écran en image.
    let shot = std::env::args().find_map(|a| a.strip_prefix("--shot=").map(str::to_string));
    let inst = GetModuleHandleW(None)?;
    let class = w!("CourrierVerre");
    let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst.into(), lpszClassName: class, hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() };
    RegisterClassW(&wc);

    let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(monitor, &mut info);
    let (mut dx, mut dy) = (96u32, 96u32);
    let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
    let s = dx as f32 / 96.0;
    let m = info.rcMonitor;
    let (width, height) = ((W * s) as i32, (H * s) as i32);
    let (x, y) = (m.left + (m.right - m.left - width) / 2, m.top + (m.bottom - m.top - height) / 2);
    let hwnd = CreateWindowExW(
        WS_EX_APPWINDOW | WS_EX_NOREDIRECTIONBITMAP, class, w!("Courrier"), WS_POPUP | WS_MINIMIZEBOX,
        x, y, width, height, None, None, inst, None,
    )?;
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, (s * 1000.0) as isize);
    let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
    let mut g = Gfx::new(hwnd, RECT { left: x, top: y, right: x + width, bottom: y + height }, monitor, (m.left, m.top), s)?;
    let user = std::env::var("USERPROFILE").unwrap_or_default();
    let look = std::fs::read_to_string(format!("{user}\\Desktop\\claude code\\rustyfiles\\app\\data\\settings.toml")).unwrap_or_default();
    g.look = glass::Look::from_settings(&look);

    let state: Arc<Mutex<State>> = Default::default();
    let (ask, rx) = channel();
    let shared = state.clone();
    std::thread::spawn(move || worker(rx, shared));
    if let Some((u, p)) = saved() {
        let _ = ask.send(Ask::Login(u, p));
    }
    let mut app = App { g, state, ask, fields: Default::default(), focus: 0, tab: 0, top: 0, reading: None, line: 0, over: Act::Nothing, hits: Vec::new() };
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetForegroundWindow(hwnd);

    let start = std::time::Instant::now();
    loop {
        MsgWaitForMultipleObjects(None, false, 40, QS_ALLINPUT);
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        for e in EVENTS.with(|q| q.borrow_mut().drain(..).collect::<Vec<_>>()) {
            match e {
                Event::Move(x, y) => app.over = app.hit(x, y),
                Event::Up(x, y) => {
                    if app.click(app.hit(x, y), hwnd) {
                        return Ok(());
                    }
                }
                Event::Wheel(delta) => {
                    let step: isize = if delta > 0 { -3 } else { 3 };
                    if app.reading.is_some() {
                        app.line = app.line.saturating_add_signed(step).min(600);
                    } else {
                        let count = app.state.lock().unwrap().lists[app.tab].len();
                        app.top = app.top.saturating_add_signed(step).min(count.saturating_sub(VISIBLE));
                    }
                }
                Event::Char(c) => {
                    if app.state.lock().unwrap().connected {
                        if c == '\u{1b}' {
                            app.reading = None;
                        }
                        continue;
                    }
                    let f = app.focus;
                    match c {
                        '\u{8}' => {
                            app.fields[f].pop();
                        }
                        '\t' => app.focus = 1 - f,
                        '\r' => app.login(),
                        // Ctrl + V
                        '\u{16}' => app.fields[f].push_str(&clipboard()),
                        c if !c.is_control() => app.fields[f].push(c),
                        _ => {}
                    }
                }
                Event::Quit => return Ok(()),
            }
        }
        if IsIconic(hwnd).as_bool() {
            continue;
        }
        app.g.grab();
        if let Some(path) = shot.as_ref().filter(|_| start.elapsed().as_millis() > 900) {
            app.draw(Some(path))?;
            return Ok(());
        }
        app.draw(None)?;
    }
}

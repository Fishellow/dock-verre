//! La fenêtre de réglages : menu à gauche, pages en cartes, aperçu en direct.
use crate::gfx::{color, rect, wide, Gfx, Pane};
use crate::{metrics, Config};
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const W: f32 = 956.0;
pub const H: f32 = 720.0;
/// bord gauche et largeur de la partie de droite
const X: f32 = 220.0;
const CW: f32 = 716.0;
const PAGES: [(&str, &str); 8] = [
    ("Général", "\u{E713}"),
    ("Barre", "\u{E90E}"),
    ("Écran", "\u{E7F4}"),
    ("Claude", "\u{E8BD}"),
    ("Ajouts", "\u{E734}"),
    ("Fond animé", "\u{E91B}"),
    ("Widgets", "\u{E71D}"),
    ("Outils", "\u{E896}"),
];
/// La seule couleur de la fenêtre : boutons, interrupteurs, curseurs, choix.
const BLUE: (f32, f32, f32) = (0.29, 0.55, 1.0);
const GREEN: (f32, f32, f32) = (0.30, 0.82, 0.52);

#[derive(Clone, Copy, PartialEq)]
pub enum Flag {
    AutoHide,
    Anim,
    Shadow,
    Second,
    Reserve,
    Startup,
    Clock,
    Lang,
    Tray,
    Follow,
    Discord,
    Bubble,
    Ask,
    DropMenu,
    Capture,
    Sensors,
    Calls,
    Resume,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Act {
    Close,
    Tab(usize),
    /// 0 à 9 : afficher un widget ; 10 compacts ; 11 icônes du bureau
    DeskStyle(usize),
    Select(usize),
    SizePreset(usize),
    Skin(usize),
    SkinAll,
    City,
    Widget(usize),
    Size(usize),
    Delay(usize),
    Toggle(Flag),
    Slider(usize),
    Remove(usize),
    Earlier(usize),
    Add,
    Wallpaper,
    WallpaperOff,
    /// afficher ou non le fond animé sur cet écran
    Screen(usize),
    /// lancement avec Windows : 1 widgets, 2 fond animé
    Boot(usize),
    /// installer l'outil n
    Install(usize),
    Quit,
    /// ouvrir la discussion avec Claude
    Chat,
    /// ouvrir Courrier
    Mails,
    Nothing,
}

/// Là où tu as laissé le menu la dernière fois.
static PLACE: std::sync::Mutex<Option<(i32, i32)>> = std::sync::Mutex::new(None);

pub struct Panel {
    pub hwnd: HWND,
    pub monitor: HMONITOR,
    pub g: Gfx,
    icons: Vec<Option<ID2D1Bitmap1>>,
    hits: Vec<(D2D_RECT_F, Act)>,
    pub over: Act,
    pub drag: Option<usize>,
    pub tab: usize,
    pub widgets: crate::wconf::Conf,
    /// abscisse de la colonne de chaque curseur, telle que dessinée
    pub columns: [f32; 18],
    pub selected: usize,
    pub city: String,
    pub typing: bool,
    /// (nom Windows, place, principal)
    screens: Vec<(String, RECT, bool)>,
    no_screens: Vec<String>,
    /// widgets et fond animé lancés avec Windows
    boot: [bool; 2],
    video: String,
    tools: [bool; 6],
}

/// Valeur d'un curseur d'après la position de la souris.
pub fn slider_value(x: f32, column: f32) -> f32 {
    ((x - column - 96.0) / 200.0 * 100.0).clamp(0.0, 100.0).round()
}

impl Panel {
    pub unsafe fn open(monitor: HMONITOR, class: &[u16], c: &Config) -> windows::core::Result<Panel> {
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let s = dx as f32 / 96.0;
        let m = info.rcMonitor;
        let (w, h) = ((W * s) as i32, (H * s) as i32);
        let (x, y) = (m.left + (m.right - m.left - w) / 2, m.top + (m.bottom - m.top - h) / 2);
        let (x, y) = PLACE.lock().unwrap().unwrap_or((x, y));
        let window = RECT { left: x, top: y, right: x + w, bottom: y + h };
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            PCWSTR(class.as_ptr()), PCWSTR(wide("Réglages de la barre").as_ptr()), WS_POPUP,
            x, y, w, h, None, None, GetModuleHandleW(None)?, None,
        )?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (s * 1000.0) as isize);
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let g = Gfx::new(hwnd, window, monitor, (m.left, m.top), s)?;
        let mut p = Panel { hwnd, monitor, g, icons: Vec::new(), hits: Vec::new(), over: Act::Nothing, drag: None, tab: 0, widgets: crate::wconf::load(), columns: [24.0; 18], selected: 0, city: city_file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default().trim().to_string(), typing: false, screens: screens(), no_screens: Vec::new(), boot: [false; 2], video: String::new(), tools: [false; 6] };
        p.refresh();
        p.reload(c);
        crate::anim::open(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        Ok(p)
    }

    /// Déplace le menu avec la souris (on l'a saisi là où il n'y a pas de bouton).
    pub unsafe fn drag_window(&mut self) {
        let _ = ReleaseCapture();
        SendMessageW(self.hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
        let mut r = RECT::default();
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetWindowRect(self.hwnd, &mut r).is_ok() && GetMonitorInfoW(self.monitor, &mut info).as_bool() {
            *PLACE.lock().unwrap() = Some((r.left, r.top));
            self.g.moved(r.left - info.rcMonitor.left, r.top - info.rcMonitor.top);
        }
    }

    /// Relit ce qui est écrit sur le disque (fond choisi, écrans, démarrage).
    pub fn refresh(&mut self) {
        let read = |n: &str| std::fs::read_to_string(beside(n)).unwrap_or_default().trim().trim_start_matches('\u{feff}').to_string();
        self.video = read("fond.txt");
        self.no_screens = read("fond-ecrans.txt").lines().map(|l| l.trim().to_string()).collect();
        self.tools = std::array::from_fn(crate::tools::installed);
        self.boot = [crate::tools::starts("WidgetsVerre"), !beside("fond-manuel.txt").exists()];
    }

    /// Met ou enlève le fond animé sur un écran.
    pub fn toggle_screen(&mut self, n: usize) {
        let Some((name, ..)) = self.screens.get(n) else { return };
        match self.no_screens.iter().position(|s| s == name) {
            Some(i) => drop(self.no_screens.remove(i)),
            None => self.no_screens.push(name.clone()),
        }
        let _ = std::fs::write(beside("fond-ecrans.txt"), self.no_screens.join("\n"));
        if !self.video.is_empty() {
            let _ = std::process::Command::new(beside("fond.exe")).spawn();
        }
    }

    pub fn toggle_boot(&mut self, n: usize) {
        if n == 1 {
            crate::tools::set_starts("WidgetsVerre", "widgets.exe", !self.boot[0]);
        } else if self.boot[1] {
            let _ = std::fs::write(beside("fond-manuel.txt"), "");
            crate::tools::set_starts("FondVerre", "fond.exe", false);
        } else {
            let _ = std::fs::remove_file(beside("fond-manuel.txt"));
            if !self.video.is_empty() {
                crate::tools::set_starts("FondVerre", "fond.exe", true);
            }
        }
        self.refresh();
    }

    pub unsafe fn reload(&mut self, c: &Config) {
        self.icons = c.apps.iter().map(|a| self.g.thumbnail(&a.path, 128, true)).collect();
    }

    pub fn hit(&self, x: f32, y: f32) -> Act {
        self.hits
            .iter()
            .rev()
            .find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
            .map(|h| h.1)
            .unwrap_or(Act::Nothing)
    }

    unsafe fn text(&self, s: &str, x: f32, y: f32, w: f32, size: f32, bold: bool, alpha: f32) {
        self.g.text(s, rect(x, y, w, size + 10.0), size, bold, false, color(1.0, 1.0, 1.0, alpha));
    }

    unsafe fn title(&self, text: &str, x: f32, y: f32) {
        self.g.text(text, rect(x, y, 520.0, 24.0), 12.0, true, false, color(1.0, 1.0, 1.0, 0.55));
    }

    unsafe fn card(&self, x: f32, y: f32, w: f32, h: f32) {
        self.g.fill(rect(x, y, w, h), 16.0, color(1.0, 1.0, 1.0, 0.045));
        self.g.stroke(rect(x + 0.5, y + 0.5, w - 1.0, h - 1.0), 16.0, color(1.0, 1.0, 1.0, 0.065), 1.0);
    }

    unsafe fn line(&self, x: f32, y: f32, w: f32) {
        self.g.fill(rect(x + 16.0, y, w - 32.0, 1.0), 0.0, color(1.0, 1.0, 1.0, 0.08));
    }

    /// Un bouton ; `main` : bleu.
    unsafe fn button(&mut self, label: &str, r: D2D_RECT_F, act: Act, main: bool) {
        let hover = self.over == act;
        let fill = if main { color(BLUE.0, BLUE.1, BLUE.2, if hover { 1.0 } else { 0.88 }) } else { color(1.0, 1.0, 1.0, if hover { 0.2 } else { 0.1 }) };
        self.g.fill(r, 10.0, fill);
        self.g.text(label, r, 12.5, main, true, color(1.0, 1.0, 1.0, 0.96));
        self.hits.push((r, act));
    }

    /// Une ligne avec son interrupteur à droite (40 de haut, 48 avec une explication).
    unsafe fn row(&mut self, label: &str, more: &str, x: f32, y: f32, w: f32, on: bool, act: Act) {
        let h = if more.is_empty() { 40.0 } else { 48.0 };
        self.text(label, x + 16.0, y + if more.is_empty() { 8.0 } else { 5.0 }, w - 90.0, 13.0, false, 0.95);
        if !more.is_empty() {
            self.text(more, x + 16.0, y + 25.0, w - 90.0, 11.0, false, 0.45);
        }
        self.toggle(x + w - 58.0, y + (h - 24.0) / 2.0, on, self.over == act);
        self.hits.push((rect(x, y, w, h), act));
    }

    /// L'interrupteur seul.
    unsafe fn toggle(&self, x: f32, y: f32, on: bool, hover: bool) {
        let r = rect(x, y, 42.0, 24.0);
        let fill = if on { color(BLUE.0, BLUE.1, BLUE.2, 1.0) } else { color(1.0, 1.0, 1.0, if hover { 0.24 } else { 0.15 }) };
        self.g.fill(r, 12.0, fill);
        let kx = if on { r.right - 21.0 } else { r.left + 3.0 };
        self.g.fill(rect(kx, r.top + 3.0, 18.0, 18.0), 9.0, color(1.0, 1.0, 1.0, if on { 1.0 } else { 0.85 }));
    }

    /// Une carte par fonction : son dessin, son nom, ce qu'elle fait, et de quoi la couper.
    unsafe fn feature(&mut self, glyph: &str, name: &str, what: &str, y: f32, on: bool, flag: Flag) {
        let act = Act::Toggle(flag);
        self.card(X, y, CW, 68.0);
        if self.over == act {
            self.g.fill(rect(X, y, CW, 68.0), 16.0, color(1.0, 1.0, 1.0, 0.03));
        }
        let tile = rect(X + 14.0, y + 14.0, 40.0, 40.0);
        self.g.fill(tile, 11.0, if on { color(BLUE.0, BLUE.1, BLUE.2, 0.18) } else { color(1.0, 1.0, 1.0, 0.06) });
        self.g.glyph(glyph, tile, 17.0, if on { color(0.62, 0.76, 1.0, 1.0) } else { color(1.0, 1.0, 1.0, 0.4) });
        self.text(name, X + 70.0, y + 12.0, CW - 160.0, 14.0, true, 0.96);
        self.text(what, X + 70.0, y + 37.0, CW - 160.0, 11.5, false, 0.5);
        self.toggle(X + CW - 58.0, y + 22.0, on, self.over == act);
        self.hits.push((rect(X, y, CW, 68.0), act));
    }

    unsafe fn claude_page(&mut self, c: &Config) {
        self.feature("\u{E8BD}", "La bulle Claude", "À gauche de la barre : un clic pour discuter, clic droit pour le reste", 68.0, c.bubble, Flag::Bubble);
        self.feature("\u{E945}", "Claude sur ton texte", "Sélectionne du texte puis Ctrl + Alt + C : corriger, traduire, raccourcir", 148.0, c.ask, Flag::Ask);
        self.title("À LA DEMANDE", X + 4.0, 240.0);
        self.card(X, 266.0, CW, 112.0);
        self.text("Discussion", X + 16.0, 280.0, 400.0, 13.0, false, 0.95);
        self.button("Ouvrir", rect(X + CW - 128.0, 277.0, 112.0, 30.0), Act::Chat, true);
        self.line(X, 322.0, CW);
        self.text("Code de connexion", X + 16.0, 327.0, 400.0, 13.0, false, 0.95);
        self.text("Clic droit sur la bulle : le dernier code reçu par mail est copié", X + 16.0, 349.0, 500.0, 11.0, false, 0.45);
        self.button("Mes mails", rect(X + CW - 128.0, 335.0, 112.0, 30.0), Act::Mails, false);
        self.text("Claude utilise ton abonnement. S'il se dit déconnecté, tape « claude auth login » dans un terminal.", X + 4.0, 394.0, CW, 12.0, false, 0.45);
    }

    unsafe fn extras_page(&mut self, c: &Config) {
        let list = [
            ("\u{E898}", "Lâcher un fichier", "Sur la barre : téléphone par QR code, Discord, MP3, sans fond…", c.drop_menu, Flag::DropMenu),
            ("\u{E722}", "Captures d'écran", "La dernière attend au-dessus de la barre, prête à glisser", c.capture, Flag::Capture),
            ("\u{E720}", "Micro et caméra", "Un signe quand une appli les utilise", c.sensors, Flag::Sensors),
            ("\u{EA8F}", "Applis qui t'appellent", "Elles passent en orange et la barre sort", c.calls, Flag::Calls),
            ("\u{E81C}", "Reprendre où tu en étais", "Clic droit sur la barre : rouvre tes applis d'avant", c.resume, Flag::Resume),
        ];
        for (i, (glyph, name, what, on, flag)) in list.into_iter().enumerate() {
            self.feature(glyph, name, what, 68.0 + i as f32 * 78.0, on, flag);
        }
        self.title("DANS LA RECHERCHE DU MENU DÉMARRER", X + 4.0, 472.0);
        self.card(X, 498.0, CW, 92.0);
        for (i, (typed, does)) in [("12*3+5", "le résultat, Entrée pour copier"), ("minuteur 10", "le temps restant sous l'heure"), ("éteindre 30", "puis « annuler extinction » pour changer d'avis")].iter().enumerate() {
            let y = 508.0 + i as f32 * 24.0;
            self.text(typed, X + 16.0, y, 130.0, 12.5, true, 0.9);
            self.text(does, X + 156.0, y, 520.0, 12.0, false, 0.5);
        }
    }

    unsafe fn switch(&mut self, label: &str, x: f32, y: f32, w: f32, on: bool, flag: Flag) {
        self.row(label, "", x, y, w, on, Act::Toggle(flag));
    }

    unsafe fn choice(&mut self, x: f32, y: f32, w: f32, names: [&str; 3], selected: usize, act: fn(usize) -> Act) {
        self.g.fill(rect(x, y, w, 32.0), 9.0, color(0.0, 0.0, 0.0, 0.32));
        let step = (w - 6.0) / 3.0;
        for (i, name) in names.iter().enumerate() {
            let r = rect(x + 3.0 + i as f32 * step, y + 3.0, step, 26.0);
            if i == selected {
                self.g.fill(r, 7.0, color(1.0, 1.0, 1.0, 0.22));
            } else if self.over == act(i) {
                self.g.fill(r, 7.0, color(1.0, 1.0, 1.0, 0.08));
            }
            self.g.text(name, r, 12.5, i == selected, true, color(1.0, 1.0, 1.0, 0.95));
            self.hits.push((r, act(i)));
        }
    }

    /// Curseur dans une carte qui commence en x et fait w de large.
    unsafe fn slider(&mut self, i: usize, label: &str, x: f32, y: f32, w: f32, v: f32, shown: &str) {
        self.text(label, x + 16.0, y + 5.0, 110.0, 13.0, false, 0.95);
        let left = x + w - 266.0;
        let track = rect(left, y + 13.0, 200.0, 4.0);
        self.g.fill(track, 2.0, color(1.0, 1.0, 1.0, 0.16));
        self.g.fill(rect(left, track.top, 2.0 * v, 4.0), 2.0, color(BLUE.0, BLUE.1, BLUE.2, 1.0));
        self.columns[i] = left - 96.0;
        let grow = if self.over == Act::Slider(i) || self.drag == Some(i) { 1.0 } else { 0.0 };
        self.g.fill(rect(left + 2.0 * v - 8.0 - grow, y + 7.0 - grow, 16.0 + 2.0 * grow, 16.0 + 2.0 * grow), 9.0, color(1.0, 1.0, 1.0, 1.0));
        self.g.text(shown, rect(x + w - 58.0, y, 52.0, 30.0), 11.5, false, true, color(1.0, 1.0, 1.0, 0.6));
        self.hits.push((rect(left - 8.0, y, 216.0, 30.0), Act::Slider(i)));
    }

    /// `slide` : 0 barre visible, 1 barre partie (pour montrer la disparition).
    pub unsafe fn draw(&mut self, c: &Config, slide: f32, save: Option<&str>) -> windows::core::Result<()> {
        self.hits.clear();
        let white = |a: f32| color(1.0, 1.0, 1.0, a);
        let back = Pane { r: rect(0.0, 0.0, W, H), radius: 18.0 };
        self.g.begin(&[(&back, 1.0)], save.is_some());
        let g = &self.g;
        g.fill(back.r, 18.0, color(0.072, 0.076, 0.09, 0.965));
        g.fill(rect(10.0, 10.0, 190.0, H - 20.0), 14.0, white(0.035));
        g.stroke(rect(0.5, 0.5, W - 1.0, H - 1.0), 18.0, white(0.12), 1.0);
        g.text("dock-verre", rect(26.0, 24.0, 160.0, 26.0), 16.0, true, false, white(0.97));
        g.text("Réglages", rect(26.0, 48.0, 160.0, 18.0), 11.5, false, false, white(0.42));
        let tab = self.tab.min(PAGES.len() - 1);
        for (i, (name, glyph)) in PAGES.iter().enumerate() {
            let r = rect(18.0, 84.0 + i as f32 * 42.0, 174.0, 36.0);
            let on = i == tab;
            if on {
                self.g.fill(r, 10.0, white(0.09));
                self.g.fill(rect(r.left, r.top + 10.0, 3.0, 16.0), 1.5, color(BLUE.0, BLUE.1, BLUE.2, 1.0));
            } else if self.over == Act::Tab(i) {
                self.g.fill(r, 10.0, white(0.05));
            }
            let tint = if on { color(0.62, 0.76, 1.0, 1.0) } else { white(0.6) };
            self.g.glyph(glyph, rect(r.left + 12.0, r.top + 7.0, 22.0, 22.0), 14.0, tint);
            self.g.text(name, rect(r.left + 44.0, r.top + 7.0, 126.0, 22.0), 13.0, on, false, white(if on { 0.98 } else { 0.72 }));
            self.hits.push((r, Act::Tab(i)));
        }
        self.text(concat!("Version ", env!("CARGO_PKG_VERSION")), 26.0, H - 40.0, 160.0, 11.0, false, 0.3);
        self.text(PAGES[tab].0, X + 4.0, 18.0, 400.0, 20.0, true, 0.98);
        let close = rect(W - 46.0, 16.0, 28.0, 28.0);
        self.g.fill(close, 14.0, if self.over == Act::Close { color(0.92, 0.32, 0.34, 0.95) } else { white(0.07) });
        self.g.glyph("\u{E711}", close, 10.0, white(0.9));
        self.hits.push((close, Act::Close));

        match tab {
            0 => self.general_page(c),
            1 => self.bar_page(c, slide),
            2 => self.screen_page(c),
            3 => self.claude_page(c),
            4 => self.extras_page(c),
            5 => self.wallpaper_page(),
            6 => self.widgets_tab(),
            _ => self.tools_page(),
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

    unsafe fn general_page(&mut self, c: &Config) {
        self.title("LANCER À L'OUVERTURE DE WINDOWS", X + 4.0, 64.0);
        self.card(X, 90.0, CW, 146.0);
        self.row("La barre", "Remplace la barre des tâches", X, 90.0, CW, c.startup, Act::Toggle(Flag::Startup));
        self.line(X, 138.0, CW);
        self.row("Les widgets", "Heure, météo, musique… sur le bureau", X, 139.0, CW, self.boot[0], Act::Boot(1));
        self.line(X, 187.0, CW);
        self.row("Le fond animé", "Si un fond est choisi", X, 188.0, CW, self.boot[1], Act::Boot(2));

        self.title("PARTAGE D'ÉCRAN", X + 4.0, 260.0);
        self.card(X, 286.0, CW, 48.0);
        self.row("Visible sur Discord", "La barre apparaît dans tes streams et captures", X, 286.0, CW, c.discord, Act::Toggle(Flag::Discord));

        self.title("BARRE WINDOWS", X + 4.0, 360.0);
        self.card(X, 386.0, CW, 56.0);
        self.text("Fermer dock-verre et retrouver la barre d'origine", X + 16.0, 402.0, 440.0, 13.0, false, 0.95);
        self.button("Quitter et la remettre", rect(X + CW - 200.0, 399.0, 184.0, 30.0), Act::Quit, false);
    }

    unsafe fn bar_page(&mut self, c: &Config, slide: f32) {
        let white = |a: f32| color(1.0, 1.0, 1.0, a);
        let (icon, step, bar_h) = metrics(c.size);
        let stage = rect(X, 60.0, CW, 128.0);
        let n = c.apps.len() + 3;
        let bar_w = n as f32 * step + 26.0;
        let bar_y = stage.bottom - bar_h - 8.0 + slide * (bar_h + 12.0);
        let bar = Pane { r: rect(X + (CW - bar_w) / 2.0, bar_y, bar_w, bar_h), radius: bar_h * 0.36 };
        let g = &self.g;
        // Aperçu : un faux bas d'écran avec la barre telle qu'elle sera.
        g.fill(stage, 14.0, color(0.17, 0.2, 0.3, 1.0));
        g.text("Aperçu", rect(stage.left + 14.0, stage.top + 6.0, 80.0, 20.0), 11.0, false, false, white(0.6));
        g.dc.PushAxisAlignedClip(&stage, windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        if c.shadow {
            g.fill(rect(bar.r.left - 3.0, bar.r.top + 3.0, bar_w + 6.0, bar_h + 3.0), bar.radius + 3.0, color(0.0, 0.0, 0.0, 0.28));
        }
        g.fill(bar.r, bar.radius, color(0.12, 0.12, 0.13, 0.82));
        g.stroke(bar.r, bar.radius, white(0.25), 1.0);
        for i in 0..n {
            let r = rect(bar.r.left + 7.0 + i as f32 * step + (step - icon) / 2.0, bar.r.top + (bar_h - icon) / 2.0, icon, icon);
            if i == 0 {
                let s = icon * 0.26;
                let (cx, cy) = (r.left + icon / 2.0, r.top + icon / 2.0);
                for (dx, dy) in [(-s - 0.8, -s - 0.8), (0.8, -s - 0.8), (-s - 0.8, 0.8), (0.8, 0.8)] {
                    g.fill(rect(cx + dx, cy + dy, s, s), 1.2, color(0.4, 0.75, 1.0, 1.0));
                }
            } else if i == 1 {
                g.glyph("\u{E721}", r, icon * 0.55, white(0.95));
            } else if i == n - 1 {
                g.fill(r, icon * 0.3, color(0.18, 0.48, 0.92, 0.95));
                g.glyph("\u{E896}", r, icon * 0.55, white(1.0));
            } else if let Some(Some(b)) = self.icons.get(i - 2) {
                g.image(b, r);
            }
        }
        g.dc.PopAxisAlignedClip();

        let w = (CW - 12.0) / 2.0;
        let (l, r) = (X, X + w + 12.0);
        self.title("APPARENCE", l + 4.0, 202.0);
        self.card(l, 228.0, w, 180.0);
        self.choice(l + 16.0, 240.0, w - 32.0, ["Petite", "Moyenne", "Grande"], c.size, Act::Size);
        self.switch("Animation au survol", l, 284.0, w, c.anim, Flag::Anim);
        self.line(l, 324.0, w);
        self.switch("Ombre sous la barre", l, 325.0, w, c.shadow, Flag::Shadow);
        self.line(l, 365.0, w);
        self.switch("Même verre que rustyfiles", l, 366.0, w, c.follow, Flag::Follow);
        self.title("LE VERRE", r + 4.0, 202.0);
        self.card(r, 228.0, w, 180.0);
        if !c.follow {
            self.slider(0, "Flou", r, 246.0, w, c.frost, &format!("{}", c.frost as i32));
            self.slider(1, "Sombre", r, 284.0, w, c.tint, &format!("{}", c.tint as i32));
            self.slider(2, "Courbure", r, 322.0, w, c.refraction, &format!("{}", c.refraction as i32));
            self.slider(3, "Couleurs", r, 360.0, w, c.saturation, &format!("{}", c.saturation as i32));
        } else {
            self.text("Flou et teinte suivent ton rustyfiles.", r + 16.0, 246.0, w - 32.0, 12.0, false, 0.55);
        }

        // Les applis
        self.title("TES APPLIS  (flèche : déplacer à gauche, croix : retirer)", X + 4.0, 424.0);
        self.card(X, 450.0, CW, 86.0);
        let cell = ((CW - 84.0) / c.apps.len().max(1) as f32).min(56.0);
        for i in 0..c.apps.len() {
            let x = X + 10.0 + i as f32 * cell;
            let ic = rect(x + (cell - 32.0) / 2.0, 462.0, 32.0, 32.0);
            if let Some(Some(b)) = self.icons.get(i) {
                self.g.image(b, ic);
            }
            let left = rect(x + cell / 2.0 - 20.0, 504.0, 19.0, 18.0);
            let del = rect(x + cell / 2.0 + 1.0, 504.0, 19.0, 18.0);
            for (area, act, glyph) in [(left, Act::Earlier(i), "\u{E76B}"), (del, Act::Remove(i), "\u{E711}")] {
                self.g.fill(area, 5.0, white(if self.over == act { 0.28 } else { 0.1 }));
                self.g.glyph(glyph, area, 8.0, white(0.9));
                self.hits.push((area, act));
            }
        }
        let add = rect(X + CW - 58.0, 470.0, 44.0, 44.0);
        self.g.fill(add, 12.0, color(BLUE.0, BLUE.1, BLUE.2, if self.over == Act::Add { 1.0 } else { 0.85 }));
        self.g.glyph("\u{E710}", add, 15.0, white(1.0));
        self.hits.push((add, Act::Add));
    }

    unsafe fn screen_page(&mut self, c: &Config) {
        let comma = |t: String| t.replace('.', ",");
        self.title("PROTÉGER L'ÉCRAN OLED", X + 4.0, 64.0);
        self.card(X, 90.0, CW, 164.0);
        self.switch("Faire disparaître la barre quand tu ne t'en sers pas", X, 90.0, CW, c.autohide, Flag::AutoHide);
        self.line(X, 132.0, CW);
        self.slider(4, "Apparaît après", X, 142.0, CW, c.appear, &comma(format!("{:.1} s", c.appear / 100.0)));
        self.slider(5, "Disparaît après", X, 178.0, CW, c.hide_after, &comma(format!("{:.1} s", (c.hide_after / 10.0).max(0.2))));
        self.slider(6, "Animation", X, 214.0, CW, c.speed, &format!("{} ms", (c.speed * 5.0).max(60.0) as i32));

        self.title("AFFICHAGE", X + 4.0, 280.0);
        self.card(X, 306.0, CW, 204.0);
        let rows = [
            ("Barre sur les deux écrans", c.second, Flag::Second),
            ("Heure et date", c.clock, Flag::Clock),
            ("Langue du clavier", c.lang, Flag::Lang),
            ("Bouton des icônes cachées", c.tray, Flag::Tray),
            ("Les fenêtres s'arrêtent au-dessus de la barre", c.reserve, Flag::Reserve),
        ];
        for (i, (label, on, flag)) in rows.into_iter().enumerate() {
            let y = 306.0 + i as f32 * 41.0;
            if i > 0 {
                self.line(X, y - 1.0, CW);
            }
            self.switch(label, X, y, CW, on, flag);
        }
    }

    unsafe fn wallpaper_page(&mut self) {
        let white = |a: f32| color(1.0, 1.0, 1.0, a);
        let name = self.video.rsplit('\\').next().unwrap_or("").to_string();
        self.title("SUR QUELS ÉCRANS  (clique pour mettre ou enlever)", X + 4.0, 64.0);
        self.card(X, 90.0, CW, 300.0);
        // Les écrans dessinés à leur vraie place, les uns par rapport aux autres.
        let screens = self.screens.clone();
        let (mut a, mut b) = ((i32::MAX, i32::MAX), (i32::MIN, i32::MIN));
        for (_, r, _) in &screens {
            a = (a.0.min(r.left), a.1.min(r.top));
            b = (b.0.max(r.right), b.1.max(r.bottom));
        }
        let scale = ((CW - 80.0) / (b.0 - a.0).max(1) as f32).min(232.0 / (b.1 - a.1).max(1) as f32);
        let ox = X + (CW - (b.0 - a.0) as f32 * scale) / 2.0;
        let oy = 90.0 + (300.0 - (b.1 - a.1) as f32 * scale) / 2.0;
        for (i, (device, r, main)) in screens.iter().enumerate() {
            let area = rect(ox + (r.left - a.0) as f32 * scale + 4.0, oy + (r.top - a.1) as f32 * scale + 4.0,
                (r.right - r.left) as f32 * scale - 8.0, (r.bottom - r.top) as f32 * scale - 8.0);
            let on = !self.no_screens.contains(device) && !self.video.is_empty();
            let chosen = !self.no_screens.contains(device);
            let hover = self.over == Act::Screen(i);
            let fill = if chosen { color(BLUE.0, BLUE.1, BLUE.2, if hover { 0.62 } else { 0.45 }) } else { white(if hover { 0.14 } else { 0.06 }) };
            self.g.fill(area, 10.0, fill);
            self.g.stroke(area, 10.0, if chosen { color(BLUE.0, BLUE.1, BLUE.2, 1.0) } else { white(0.25) }, 2.0);
            let mid = (area.top + area.bottom) / 2.0;
            let width = area.right - area.left;
            self.g.text(&format!("{}", i + 1), rect(area.left, mid - 40.0, width, 34.0), 26.0, true, true, white(0.97));
            let size = format!("{} × {}{}", r.right - r.left, r.bottom - r.top, if *main { "  · principal" } else { "" });
            self.g.text(&size, rect(area.left, mid - 4.0, width, 20.0), 11.5, false, true, white(0.8));
            let state = if !chosen { "Sans fond animé" } else if on { "Fond animé" } else { "Prêt pour le fond" };
            self.g.text(state, rect(area.left, mid + 16.0, width, 20.0), 11.5, true, true, white(if chosen { 0.95 } else { 0.55 }));
            self.hits.push((area, Act::Screen(i)));
        }

        self.title("LA VIDÉO", X + 4.0, 416.0);
        self.card(X, 442.0, CW, 56.0);
        let shown = if name.is_empty() { "Aucun fond animé choisi" } else { &name };
        self.text(shown, X + 16.0, 458.0, 380.0, 13.0, false, 0.95);
        self.button("Choisir…", rect(X + CW - 250.0, 455.0, 112.0, 30.0), Act::Wallpaper, true);
        self.button("Arrêter", rect(X + CW - 128.0, 455.0, 112.0, 30.0), Act::WallpaperOff, false);
        self.card(X, 512.0, CW, 48.0);
        self.row("Lancer avec Windows", "Le fond revient tout seul après un redémarrage", X, 512.0, CW, self.boot[1], Act::Boot(2));
        if !self.tools[1] {
            self.text("Il manque mpv, le lecteur gratuit du fond animé : page Outils.", X + 4.0, 576.0, CW, 12.0, false, 0.7);
        }
    }

    unsafe fn tools_page(&mut self) {
        self.title("CE QU'IL FAUT POUR QUE TOUT MARCHE", X + 4.0, 64.0);
        self.card(X, 90.0, CW, 6.0 * 62.0);
        for (i, (name, what)) in crate::tools::LIST.iter().enumerate() {
            let y = 90.0 + i as f32 * 62.0;
            if i > 0 {
                self.line(X, y, CW);
            }
            self.text(name, X + 16.0, y + 11.0, 420.0, 14.0, true, 0.96);
            self.text(what, X + 16.0, y + 34.0, 480.0, 11.5, false, 0.5);
            let r = rect(X + CW - 128.0, y + 16.0, 112.0, 30.0);
            if self.tools[i] {
                self.g.text("✓  Installé", r, 12.5, true, true, color(GREEN.0, GREEN.1, GREEN.2, 1.0));
            } else {
                self.button("Installer", r, Act::Install(i), true);
            }
        }
        self.text("Une fenêtre s'ouvre pour montrer l'installation. Windows peut demander ton accord.", X + 4.0, 476.0, CW, 12.0, false, 0.55);
        self.text("Après une installation, ferme puis relance la barre.", X + 4.0, 498.0, CW, 12.0, false, 0.55);
    }

    unsafe fn widget_switch(&mut self, label: &str, x: f32, y: f32, on: bool, n: usize) {
        // même interrupteur que les autres, avec sa propre action
        let over = self.over;
        if over == Act::Widget(n) {
            self.over = Act::Toggle(Flag::Anim);
        }
        self.switch(label, x, y, 352.0, on, Flag::Anim);
        self.over = over;
        if let Some(last) = self.hits.last_mut() {
            last.1 = Act::Widget(n);
        }
    }

    /// L'image du widget, telle que widgets.exe l'a dessinée.
    unsafe fn preview(&self, n: usize, area: D2D_RECT_F) {
        let file = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(format!("apercu-{n}.bin"))));
        let Some(data) = file.and_then(|f| std::fs::read(f).ok()) else { return };
        let number = |a: usize| data.get(a..a + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let (Some(w), Some(h)) = (number(0), number(4)) else { return };
        if w == 0 || h == 0 || data.len() < 8 + (w * h * 4) as usize {
            return;
        }
        if let Some(b) = self.g.bitmap(w, h, &data[8..]) {
            self.g.image(&b, area);
        }
    }

    unsafe fn widgets_tab(&mut self) {
        const O: f32 = X - 24.0;
        const NAMES: [&str; 10] = ["Heure", "Claude", "Musique", "Bureau", "Météo", "Calendrier", "PC", "Notes", "Tâches", "Minuteur"];
        let w = self.widgets.clone();
        let white = |a: f32| color(1.0, 1.0, 1.0, a);
        let accent = |a: f32| color(BLUE.0, BLUE.1, BLUE.2, a);
        // La galerie : un clic choisit le widget, la pastille l'affiche ou le cache.
        for (n, name) in NAMES.iter().enumerate() {
            let card = rect(X + (n % 5) as f32 * 144.0, 68.0 + (n / 5) as f32 * 142.0, 136.0, 132.0);
            let chosen = self.selected == n;
            let hover = self.over == Act::Select(n);
            self.g.fill(card, 12.0, white(if chosen { 0.11 } else if hover { 0.08 } else { 0.045 }));
            if chosen {
                self.g.stroke(card, 12.0, accent(0.9), 1.5);
            }
            self.preview(n, rect(card.left + 8.0, card.top + 10.0, 120.0, 82.0));
            self.g.text(name, rect(card.left + 10.0, card.bottom - 32.0, 90.0, 24.0), 12.5, chosen, false, white(if w.show[n] { 0.97 } else { 0.5 }));
            self.hits.push((card, Act::Select(n)));
            let dot = rect(card.right - 30.0, card.bottom - 30.0, 20.0, 20.0);
            self.g.fill(dot, 10.0, if w.show[n] { accent(1.0) } else { white(if self.over == Act::Widget(n) { 0.3 } else { 0.14 }) });
            if w.show[n] {
                self.g.glyph("\u{E73E}", dot, 10.0, white(1.0));
            }
            self.hits.push((dot, Act::Widget(n)));
        }

        // Le widget choisi
        let n = self.selected.min(9);
        let big = rect(X, 362.0, 340.0, 196.0);
        self.g.fill(big, 14.0, color(0.0, 0.0, 0.0, 0.45));
        self.preview(n, rect(big.left + 14.0, big.top + 14.0, 312.0, 168.0));
        let r = O + 388.0;
        self.g.text(NAMES[n], rect(r, 362.0, 250.0, 30.0), 18.0, true, false, white(0.97));
        self.widget_switch("Afficher sur le bureau", r - 16.0, 390.0, w.show[n], n);
        self.widget_switch("Verrouillé à sa place", r - 16.0, 428.0, w.lock[n], 20 + n);
        self.title("TAILLE", r, 468.0);
        let size = if w.size[n] < 80.0 { 0 } else if w.size[n] < 105.0 { 1 } else { 2 };
        self.choice(r, 492.0, 336.0, ["Petit", "Moyen", "Grand"], size, Act::SizePreset);
        if n == 3 {
            self.title("AFFICHAGE", r, 530.0);
            self.choice(r, 552.0, 336.0, ["Étiquette", "Icônes", "Liste"], w.desk, Act::DeskStyle);
        } else if n == 4 {
            self.title("VILLE  (Entrée pour enregistrer)", r, 530.0);
            let field = rect(r, 552.0, 336.0, 32.0);
            self.g.fill(field, 10.0, white(if self.typing { 0.16 } else { 0.08 }));
            if self.typing {
                self.g.stroke(field, 10.0, accent(0.8), 1.0);
            }
            let shown = if self.typing { format!("{}|", self.city) } else if self.city.is_empty() { "Clique et écris ta ville".into() } else { self.city.clone() };
            self.g.text(&shown, rect(field.left + 12.0, field.top, 312.0, 32.0), 13.0, false, false, white(if self.city.is_empty() && !self.typing { 0.5 } else { 0.97 }));
            self.hits.push((field, Act::City));
        }

        // Style du widget choisi
        self.title("STYLE DE CE WIDGET", X, 576.0);
        let step = 712.0 / crate::wconf::STYLES.len() as f32;
        self.g.fill(rect(X, 600.0, 712.0, 32.0), 10.0, white(0.08));
        for (i, name) in crate::wconf::STYLES.iter().enumerate() {
            let chip = rect(X + 3.0 + i as f32 * step, 603.0, step - 6.0, 26.0);
            let on = w.skin[n] == i;
            if on {
                self.g.fill(chip, 8.0, accent(1.0));
            } else if self.over == Act::Skin(i) {
                self.g.fill(chip, 8.0, white(0.12));
            }
            self.g.text(name, chip, 12.5, on, true, if on { white(1.0) } else { white(0.95) });
            self.hits.push((chip, Act::Skin(i)));
        }
        let all = rect(X, 658.0, 200.0, 30.0);
        self.g.fill(all, 10.0, white(if self.over == Act::SkinAll { 0.2 } else { 0.09 }));
        self.g.text("Mettre ce style partout", all, 12.5, false, true, white(0.95));
        self.hits.push((all, Act::SkinAll));
        self.widget_switch("Versions compactes", r - 16.0, 640.0, w.compact, 10);
        self.widget_switch("Icônes Windows sur le bureau", r - 16.0, 676.0, w.icons, 11);
    }

    /// Une touche tapée dans le champ de la ville.
    pub fn typed(&mut self, c: char) {
        if !self.typing {
            return;
        }
        match c {
            '\r' => self.keep_city(),
            '\u{8}' => {
                self.city.pop();
            }
            c if !c.is_control() && self.city.chars().count() < 40 => self.city.push(c),
            _ => {}
        }
    }

    /// La ville reste enregistrée ; les widgets la relisent tout seuls.
    pub fn keep_city(&mut self) {
        if !self.typing {
            return;
        }
        self.typing = false;
        self.city = self.city.trim().to_string();
        if let Some(path) = city_file() {
            let _ = std::fs::write(path, &self.city);
        }
    }
}

fn city_file() -> Option<std::path::PathBuf> {
    std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("ville.txt")))
}

fn beside(name: &str) -> std::path::PathBuf {
    std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(name))).unwrap_or_default()
}

/// Les écrans branchés, de gauche à droite.
unsafe fn screens() -> Vec<(String, RECT, bool)> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> BOOL {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(m, &mut info.monitorInfo).as_bool() {
            let n = info.szDevice.iter().position(|&c| c == 0).unwrap_or(0);
            let main = info.monitorInfo.dwFlags & 1 != 0;
            (*(l.0 as *mut Vec<(String, RECT, bool)>)).push((String::from_utf16_lossy(&info.szDevice[..n]), info.monitorInfo.rcMonitor, main));
        }
        true.into()
    }
    let mut v: Vec<(String, RECT, bool)> = Vec::new();
    let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut v as *mut _ as isize));
    v.sort_by_key(|s| (s.1.left, s.1.top));
    v
}

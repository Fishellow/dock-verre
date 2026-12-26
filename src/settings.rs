//! La fenêtre de réglages : panneau en verre avec un aperçu en direct.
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

pub const W: f32 = 760.0;
pub const H: f32 = 756.0;
const CREAM: (f32, f32, f32) = (0.91, 0.89, 0.85);
const INK: (f32, f32, f32) = (0.07, 0.06, 0.055);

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
    Follow, Discord }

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
    Quit,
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
}

/// Valeur d'un curseur d'après la position de la souris.
pub fn slider_value(x: f32, column: f32) -> f32 {
    ((x - column - 96.0) / 200.0 * 100.0).clamp(0.0, 100.0).round()
}

pub const RIGHT: f32 = 396.0;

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
        let mut p = Panel { hwnd, monitor, g, icons: Vec::new(), hits: Vec::new(), over: Act::Nothing, drag: None, tab: 0, widgets: crate::wconf::load(), columns: [24.0; 18], selected: 0, city: city_file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default().trim().to_string(), typing: false };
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

    unsafe fn label(&self, text: &str, x: f32, y: f32) {
        self.g.text(text, rect(x, y, 260.0, 30.0), 13.0, false, false, color(1.0, 1.0, 1.0, 0.93));
    }

    unsafe fn title(&self, text: &str, x: f32, y: f32) {
        self.g.text(text, rect(x, y, 520.0, 24.0), 12.0, true, false, color(CREAM.0, CREAM.1, CREAM.2, 0.7));
    }

    unsafe fn switch(&mut self, label: &str, x: f32, y: f32, on: bool, flag: Flag) {
        self.label(label, x, y);
        let r = rect(x + 296.0, y + 5.0, 40.0, 21.0);
        let hover = self.over == Act::Toggle(flag);
        let fill = if on { color(CREAM.0, CREAM.1, CREAM.2, 1.0) } else { color(1.0, 1.0, 1.0, if hover { 0.24 } else { 0.16 }) };
        self.g.fill(r, 10.5, fill);
        let kx = if on { r.right - 19.0 } else { r.left + 3.0 };
        self.g.fill(rect(kx, r.top + 2.5, 16.0, 16.0), 8.0, if on { color(INK.0, INK.1, INK.2, 1.0) } else { color(1.0, 1.0, 1.0, 0.98) });
        self.hits.push((rect(x, y, 340.0, 30.0), Act::Toggle(flag)));
    }

    unsafe fn choice(&mut self, x: f32, y: f32, names: [&str; 3], selected: usize, act: fn(usize) -> Act) {
        self.g.fill(rect(x, y, 336.0, 32.0), 10.0, color(1.0, 1.0, 1.0, 0.08));
        for (i, name) in names.iter().enumerate() {
            let r = rect(x + 3.0 + i as f32 * 110.0, y + 3.0, 110.0, 26.0);
            if i == selected {
                self.g.fill(r, 8.0, color(CREAM.0, CREAM.1, CREAM.2, 1.0));
            } else if self.over == act(i) {
                self.g.fill(r, 8.0, color(1.0, 1.0, 1.0, 0.12));
            }
            self.g.text(name, r, 12.5, i == selected, true, if i == selected { color(INK.0, INK.1, INK.2, 1.0) } else { color(1.0, 1.0, 1.0, 0.95) });
            self.hits.push((r, act(i)));
        }
    }

    unsafe fn slider(&mut self, i: usize, label: &str, x: f32, y: f32, v: f32, shown: &str) {
        self.label(label, x, y);
        let track = rect(x + 96.0, y + 13.0, 200.0, 4.0);
        self.g.fill(track, 2.0, color(1.0, 1.0, 1.0, 0.16));
        self.g.fill(rect(track.left, track.top, 2.0 * v, 4.0), 2.0, color(CREAM.0, CREAM.1, CREAM.2, 1.0));
        self.columns[i] = x;
        let grow = if self.over == Act::Slider(i) || self.drag == Some(i) { 1.0 } else { 0.0 };
        self.g.fill(rect(track.left + 2.0 * v - 7.0 - grow, y + 8.0 - grow, 14.0 + 2.0 * grow, 14.0 + 2.0 * grow), 8.0, color(1.0, 1.0, 1.0, 1.0));
        self.g.text(shown, rect(x + 300.0, y, 56.0, 30.0), 11.5, false, true, color(1.0, 1.0, 1.0, 0.65));
        self.hits.push((rect(track.left - 8.0, y, 216.0, 30.0), Act::Slider(i)));
    }

    /// `slide` : 0 barre visible, 1 barre partie (pour montrer la disparition).
    pub unsafe fn draw(&mut self, c: &Config, slide: f32, save: Option<&str>) -> windows::core::Result<()> {
        self.hits.clear();
        let white = |a: f32| color(1.0, 1.0, 1.0, a);
        let back = Pane { r: rect(0.0, 0.0, W, H), radius: 20.0 };
        self.g.begin(&[(&back, 1.0)], save.is_some());
        let g = &self.g;
        g.fill(back.r, 20.0, color(0.05, 0.045, 0.04, 0.84));
        g.stroke(rect(0.5, 0.5, W - 1.0, H - 1.0), 20.0, color(CREAM.0, CREAM.1, CREAM.2, 0.28), 1.0);
        g.text("Réglages", rect(24.0, 14.0, 200.0, 30.0), 18.0, true, false, white(0.97));
        let close = rect(W - 46.0, 14.0, 30.0, 30.0);
        if self.over == Act::Close {
            g.fill(close, 8.0, color(0.85, 0.27, 0.3, 0.9));
        }
        g.glyph("\u{E711}", close, 11.0, white(0.95));
        self.hits.push((close, Act::Close));
        self.choice(212.0, 13.0, ["Barre", "Écran", "Widgets"], self.tab, Act::Tab);

        match self.tab {
            0 => self.bar_tab(c, slide),
            1 => self.screen_tab(c),
            _ => self.widgets_tab(),
        }

        let footer = [
            (Act::Wallpaper, "Choisir un fond animé…", 24.0, 180.0),
            (Act::WallpaperOff, "Arrêter le fond animé", 212.0, 170.0),
            (Act::Quit, "Quitter et remettre la barre Windows", W - 264.0, 240.0),
        ];
        for (act, label, x, w) in footer {
            let r = rect(x, H - 42.0, w, 28.0);
            self.g.fill(r, 8.0, white(if self.over == act { 0.18 } else { 0.07 }));
            self.g.text(label, r, 12.0, false, true, white(0.85));
            self.hits.push((r, act));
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

    unsafe fn bar_tab(&mut self, c: &Config, slide: f32) {
        let white = |a: f32| color(1.0, 1.0, 1.0, a);
        let (icon, step, bar_h) = metrics(c.size);
        let stage = rect(24.0, 64.0, W - 48.0, 128.0);
        let n = c.apps.len() + 3;
        let bar_w = n as f32 * step + 26.0;
        let bar_y = stage.bottom - bar_h - 8.0 + slide * (bar_h + 12.0);
        let bar = Pane { r: rect((W - bar_w) / 2.0, bar_y, bar_w, bar_h), radius: bar_h * 0.36 };
        let g = &self.g;
        // Aperçu : un faux bas d'écran avec la barre telle qu'elle sera.
        g.fill(stage, 14.0, color(0.13, 0.12, 0.11, 1.0));
        g.text("Aperçu", rect(stage.left + 12.0, stage.top + 4.0, 80.0, 20.0), 11.0, false, false, white(0.6));
        g.dc.PushAxisAlignedClip(&stage, windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        if c.shadow {
            g.fill(rect(bar.r.left - 3.0, bar.r.top + 3.0, bar_w + 6.0, bar_h + 3.0), bar.radius + 3.0, color(0.0, 0.0, 0.0, 0.28));
        }
        g.fill(bar.r, bar.radius, color(0.22, 0.21, 0.20, 0.85));
        g.stroke(bar.r, bar.radius, white(0.25), 1.0);
        for i in 0..n {
            let r = rect(bar.r.left + 7.0 + i as f32 * step + (step - icon) / 2.0, bar.r.top + (bar_h - icon) / 2.0, icon, icon);
            if i == 0 {
                let s = icon * 0.26;
                let (cx, cy) = (r.left + icon / 2.0, r.top + icon / 2.0);
                for (dx, dy) in [(-s - 0.8, -s - 0.8), (0.8, -s - 0.8), (-s - 0.8, 0.8), (0.8, 0.8)] {
                    g.fill(rect(cx + dx, cy + dy, s, s), 1.2, color(CREAM.0, CREAM.1, CREAM.2, 1.0));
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

        let (l, r) = (24.0, RIGHT);
        self.title("APPARENCE", l, 210.0);
        self.choice(l, 238.0, ["Petite", "Moyenne", "Grande"], c.size, Act::Size);
        self.switch("Petite animation au survol", l, 282.0, c.anim, Flag::Anim);
        self.switch("Ombre sous la barre", l, 314.0, c.shadow, Flag::Shadow);
        self.switch("Même verre que rustyfiles", l, 346.0, c.follow, Flag::Follow);
        self.title("LE VERRE", r, 210.0);
        if !c.follow {
            self.slider(0, "Flou", r, 238.0, c.frost, &format!("{}", c.frost as i32));
            self.slider(1, "Sombre", r, 274.0, c.tint, &format!("{}", c.tint as i32));
            self.slider(2, "Courbure", r, 310.0, c.refraction, &format!("{}", c.refraction as i32));
            self.slider(3, "Couleurs", r, 346.0, c.saturation, &format!("{}", c.saturation as i32));
        } else {
            self.g.text("Flou et teinte suivent ton rustyfiles.", rect(r, 238.0, 330.0, 24.0), 11.5, false, false, white(0.55));
        }

        // Les applis
        self.title("TES APPLIS  (flèche : déplacer à gauche, croix : retirer)", l, 450.0);
        let cell = ((W - 110.0) / c.apps.len().max(1) as f32).min(56.0);
        for i in 0..c.apps.len() {
            let x = l + i as f32 * cell;
            let ic = rect(x + (cell - 30.0) / 2.0, 480.0, 30.0, 30.0);
            if let Some(Some(b)) = self.icons.get(i) {
                self.g.image(b, ic);
            }
            let left = rect(x + cell / 2.0 - 20.0, 514.0, 19.0, 17.0);
            let del = rect(x + cell / 2.0 + 1.0, 514.0, 19.0, 17.0);
            for (area, act, glyph) in [(left, Act::Earlier(i), "\u{E76B}"), (del, Act::Remove(i), "\u{E711}")] {
                self.g.fill(area, 5.0, white(if self.over == act { 0.28 } else { 0.1 }));
                self.g.glyph(glyph, area, 8.0, white(0.9));
                self.hits.push((area, act));
            }
        }
        let add = rect(W - 66.0, 480.0, 42.0, 42.0);
        self.g.fill(add, 12.0, white(if self.over == Act::Add { 0.24 } else { 0.11 }));
        self.g.glyph("\u{E710}", add, 14.0, white(0.95));
        self.hits.push((add, Act::Add));
    }

    unsafe fn screen_tab(&mut self, c: &Config) {
        let comma = |t: String| t.replace('.', ",");
        let (l, r) = (24.0, RIGHT);
        self.title("PROTÉGER L'ÉCRAN OLED", l, 76.0);
        self.switch("Faire disparaître la barre", l, 104.0, c.autohide, Flag::AutoHide);
        self.slider(4, "Apparaît après", l, 142.0, c.appear, &comma(format!("{:.1} s", c.appear / 100.0)));
        self.slider(5, "Disparaît après", l, 178.0, c.hide_after, &comma(format!("{:.1} s", (c.hide_after / 10.0).max(0.2))));
        self.slider(6, "Animation", l, 214.0, c.speed, &format!("{} ms", (c.speed * 5.0).max(60.0) as i32));
        self.title("AFFICHAGE", r, 76.0);
        self.switch("Sur les deux écrans", r, 104.0, c.second, Flag::Second);
        self.switch("Heure et date", r, 140.0, c.clock, Flag::Clock);
        self.switch("Langue du clavier", r, 176.0, c.lang, Flag::Lang);
        self.switch("Bouton des icônes cachées", r, 212.0, c.tray, Flag::Tray);
        self.switch("Les fenêtres s'arrêtent au-dessus", r, 248.0, c.reserve, Flag::Reserve);
        self.switch("Lancer avec Windows", r, 284.0, c.startup, Flag::Startup);
        self.switch("Visible sur Discord", r, 320.0, c.discord, Flag::Discord);
    }

    unsafe fn widget_switch(&mut self, label: &str, x: f32, y: f32, on: bool, n: usize) {
        // même interrupteur que les autres, avec sa propre action
        let over = self.over;
        if over == Act::Widget(n) {
            self.over = Act::Toggle(Flag::Anim);
        }
        self.switch(label, x, y, on, Flag::Anim);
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
        const NAMES: [&str; 10] = ["Heure", "Claude", "Musique", "Bureau", "Météo", "Calendrier", "PC", "Notes", "Tâches", "Minuteur"];
        let w = self.widgets.clone();
        let white = |a: f32| color(1.0, 1.0, 1.0, a);
        let cream = |a: f32| color(CREAM.0, CREAM.1, CREAM.2, a);
        // La galerie : un clic choisit le widget, la pastille l'affiche ou le cache.
        for (n, name) in NAMES.iter().enumerate() {
            let card = rect(24.0 + (n % 5) as f32 * 144.0, 68.0 + (n / 5) as f32 * 142.0, 136.0, 132.0);
            let chosen = self.selected == n;
            let hover = self.over == Act::Select(n);
            self.g.fill(card, 12.0, white(if chosen { 0.11 } else if hover { 0.08 } else { 0.045 }));
            if chosen {
                self.g.stroke(card, 12.0, cream(0.9), 1.5);
            }
            self.preview(n, rect(card.left + 8.0, card.top + 10.0, 120.0, 82.0));
            self.g.text(name, rect(card.left + 10.0, card.bottom - 32.0, 90.0, 24.0), 12.5, chosen, false, white(if w.show[n] { 0.97 } else { 0.5 }));
            self.hits.push((card, Act::Select(n)));
            let dot = rect(card.right - 30.0, card.bottom - 30.0, 20.0, 20.0);
            self.g.fill(dot, 10.0, if w.show[n] { cream(1.0) } else { white(if self.over == Act::Widget(n) { 0.3 } else { 0.14 }) });
            if w.show[n] {
                self.g.glyph("\u{E73E}", dot, 10.0, color(INK.0, INK.1, INK.2, 1.0));
            }
            self.hits.push((dot, Act::Widget(n)));
        }

        // Le widget choisi
        let n = self.selected.min(9);
        let big = rect(24.0, 362.0, 340.0, 196.0);
        self.g.fill(big, 14.0, color(0.0, 0.0, 0.0, 0.45));
        self.preview(n, rect(big.left + 14.0, big.top + 14.0, 312.0, 168.0));
        let r = RIGHT - 8.0;
        self.g.text(NAMES[n], rect(r, 362.0, 250.0, 30.0), 18.0, true, false, white(0.97));
        self.widget_switch("Afficher sur le bureau", r, 398.0, w.show[n], n);
        self.widget_switch("Verrouillé à sa place", r, 430.0, w.lock[n], 20 + n);
        self.title("TAILLE", r, 468.0);
        let size = if w.size[n] < 80.0 { 0 } else if w.size[n] < 105.0 { 1 } else { 2 };
        self.choice(r, 492.0, ["Petit", "Moyen", "Grand"], size, Act::SizePreset);
        if n == 3 {
            self.title("AFFICHAGE", r, 530.0);
            self.choice(r, 552.0, ["Étiquette", "Icônes", "Liste"], w.desk, Act::DeskStyle);
        } else if n == 4 {
            self.title("VILLE  (Entrée pour enregistrer)", r, 530.0);
            let field = rect(r, 552.0, 336.0, 32.0);
            self.g.fill(field, 10.0, white(if self.typing { 0.16 } else { 0.08 }));
            if self.typing {
                self.g.stroke(field, 10.0, cream(0.8), 1.0);
            }
            let shown = if self.typing { format!("{}|", self.city) } else if self.city.is_empty() { "Clique et écris ta ville".into() } else { self.city.clone() };
            self.g.text(&shown, rect(field.left + 12.0, field.top, 312.0, 32.0), 13.0, false, false, white(if self.city.is_empty() && !self.typing { 0.5 } else { 0.97 }));
            self.hits.push((field, Act::City));
        }

        // Style du widget choisi
        self.title("STYLE DE CE WIDGET", 24.0, 576.0);
        let step = (W - 48.0) / crate::wconf::STYLES.len() as f32;
        self.g.fill(rect(24.0, 600.0, W - 48.0, 32.0), 10.0, white(0.08));
        for (i, name) in crate::wconf::STYLES.iter().enumerate() {
            let chip = rect(27.0 + i as f32 * step, 603.0, step - 6.0, 26.0);
            let on = w.skin[n] == i;
            if on {
                self.g.fill(chip, 8.0, cream(1.0));
            } else if self.over == Act::Skin(i) {
                self.g.fill(chip, 8.0, white(0.12));
            }
            self.g.text(name, chip, 12.5, on, true, if on { color(INK.0, INK.1, INK.2, 1.0) } else { white(0.95) });
            self.hits.push((chip, Act::Skin(i)));
        }
        let all = rect(24.0, 650.0, 200.0, 30.0);
        self.g.fill(all, 10.0, white(if self.over == Act::SkinAll { 0.2 } else { 0.09 }));
        self.g.text("Mettre ce style partout", all, 12.5, false, true, white(0.95));
        self.hits.push((all, Act::SkinAll));
        self.widget_switch("Versions compactes", r, 642.0, w.compact, 10);
        self.widget_switch("Icônes Windows sur le bureau", r, 670.0, w.icons, 11);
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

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
use windows::Win32::UI::WindowsAndMessaging::*;

pub const W: f32 = 760.0;
pub const H: f32 = 768.0;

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

pub struct Panel {
    pub hwnd: HWND,
    pub monitor: HMONITOR,
    pub g: Gfx,
    icons: Vec<Option<ID2D1Bitmap1>>,
    hits: Vec<(D2D_RECT_F, Act)>,
    pub over: Act,
    pub drag: Option<usize>,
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
        let window = RECT { left: x, top: y, right: x + w, bottom: y + h };
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            PCWSTR(class.as_ptr()), PCWSTR(wide("Réglages de la barre").as_ptr()), WS_POPUP,
            x, y, w, h, None, None, GetModuleHandleW(None)?, None,
        )?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (s * 1000.0) as isize);
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let g = Gfx::new(hwnd, window, monitor, (m.left, m.top), s)?;
        let mut p = Panel { hwnd, monitor, g, icons: Vec::new(), hits: Vec::new(), over: Act::Nothing, drag: None };
        p.reload(c);
        crate::anim::open(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        Ok(p)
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
        self.g.text(text, rect(x, y, 520.0, 24.0), 12.0, true, false, color(0.55, 0.76, 1.0, 1.0));
    }

    unsafe fn switch(&mut self, label: &str, x: f32, y: f32, on: bool, flag: Flag) {
        self.label(label, x, y);
        let r = rect(x + 296.0, y + 5.0, 40.0, 21.0);
        let hover = self.over == Act::Toggle(flag);
        let fill = if on { color(0.22, 0.54, 0.95, 1.0) } else { color(1.0, 1.0, 1.0, if hover { 0.24 } else { 0.16 }) };
        self.g.fill(r, 10.5, fill);
        let kx = if on { r.right - 19.0 } else { r.left + 3.0 };
        self.g.fill(rect(kx, r.top + 2.5, 16.0, 16.0), 8.0, color(1.0, 1.0, 1.0, 0.98));
        self.hits.push((rect(x, y, 340.0, 30.0), Act::Toggle(flag)));
    }

    unsafe fn choice(&mut self, x: f32, y: f32, names: [&str; 3], selected: usize, act: fn(usize) -> Act) {
        self.g.fill(rect(x, y, 336.0, 32.0), 10.0, color(1.0, 1.0, 1.0, 0.08));
        for (i, name) in names.iter().enumerate() {
            let r = rect(x + 3.0 + i as f32 * 110.0, y + 3.0, 110.0, 26.0);
            if i == selected {
                self.g.fill(r, 8.0, color(0.22, 0.54, 0.95, 0.95));
            } else if self.over == act(i) {
                self.g.fill(r, 8.0, color(1.0, 1.0, 1.0, 0.12));
            }
            self.g.text(name, r, 12.5, i == selected, true, color(1.0, 1.0, 1.0, 0.95));
            self.hits.push((r, act(i)));
        }
    }

    unsafe fn slider(&mut self, i: usize, label: &str, x: f32, y: f32, v: f32, shown: &str) {
        self.label(label, x, y);
        let track = rect(x + 96.0, y + 13.0, 200.0, 4.0);
        self.g.fill(track, 2.0, color(1.0, 1.0, 1.0, 0.16));
        self.g.fill(rect(track.left, track.top, 2.0 * v, 4.0), 2.0, color(0.36, 0.66, 0.95, 1.0));
        let grow = if self.over == Act::Slider(i) || self.drag == Some(i) { 1.0 } else { 0.0 };
        self.g.fill(rect(track.left + 2.0 * v - 7.0 - grow, y + 8.0 - grow, 14.0 + 2.0 * grow, 14.0 + 2.0 * grow), 8.0, color(1.0, 1.0, 1.0, 1.0));
        self.g.text(shown, rect(x + 300.0, y, 56.0, 30.0), 11.5, false, true, color(1.0, 1.0, 1.0, 0.65));
        self.hits.push((rect(track.left - 8.0, y, 216.0, 30.0), Act::Slider(i)));
    }

    /// `slide` : 0 barre visible, 1 barre partie (pour montrer la disparition).
    pub unsafe fn draw(&mut self, c: &Config, slide: f32, save: Option<&str>) -> windows::core::Result<()> {
        self.hits.clear();
        let white = |a: f32| color(1.0, 1.0, 1.0, a);
        let (icon, step, bar_h) = metrics(c.size);
        let stage = rect(20.0, 52.0, W - 40.0, 128.0);
        let n = c.apps.len() + 3;
        let bar_w = n as f32 * step + 26.0;
        let bar_y = stage.bottom - bar_h - 8.0 + slide * (bar_h + 12.0);
        let bar = Pane { r: rect((W - bar_w) / 2.0, bar_y, bar_w, bar_h), radius: bar_h * 0.36 };
        let back = Pane { r: rect(0.0, 0.0, W, H), radius: 20.0 };
        self.g.begin(&[(&back, 1.0)], save.is_some());
        let g = &self.g;
        g.fill(back.r, 20.0, color(0.07, 0.08, 0.11, 0.66));
        g.stroke(rect(0.5, 0.5, W - 1.0, H - 1.0), 20.0, white(0.14), 1.0);
        g.text("Réglages de la barre", rect(22.0, 12.0, 300.0, 30.0), 17.0, true, false, white(0.97));
        let close = rect(W - 46.0, 12.0, 30.0, 30.0);
        if self.over == Act::Close {
            g.fill(close, 8.0, color(0.85, 0.27, 0.3, 0.9));
        }
        g.glyph("\u{E711}", close, 11.0, white(0.95));
        self.hits.push((close, Act::Close));

        // Aperçu : un faux bas d'écran avec la barre telle qu'elle sera.
        g.fill(stage, 14.0, color(0.10, 0.16, 0.30, 1.0));
        g.fill(rect(stage.left + 40.0, stage.top + 22.0, 180.0, 70.0), 8.0, color(0.20, 0.33, 0.55, 1.0));
        g.fill(rect(stage.right - 260.0, stage.top + 34.0, 210.0, 56.0), 8.0, color(0.45, 0.30, 0.45, 1.0));
        g.text("Aperçu", rect(stage.left + 12.0, stage.top + 4.0, 80.0, 20.0), 11.0, false, false, white(0.6));
        g.dc.PushAxisAlignedClip(&stage, windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        if c.shadow {
            g.fill(rect(bar.r.left - 3.0, bar.r.top + 3.0, bar_w + 6.0, bar_h + 3.0), bar.radius + 3.0, color(0.0, 0.0, 0.0, 0.28));
        }
        g.fill(bar.r, bar.radius, color(0.10, 0.11, 0.15, 0.62));
        g.stroke(bar.r, bar.radius, white(0.25), 1.0);
        for i in 0..n {
            let r = rect(bar.r.left + 7.0 + i as f32 * step + (step - icon) / 2.0, bar.r.top + (bar_h - icon) / 2.0, icon, icon);
            if i == 0 {
                let s = icon * 0.26;
                let (cx, cy) = (r.left + icon / 2.0, r.top + icon / 2.0);
                for (dx, dy) in [(-s - 0.8, -s - 0.8), (0.8, -s - 0.8), (-s - 0.8, 0.8), (0.8, 0.8)] {
                    g.fill(rect(cx + dx, cy + dy, s, s), 1.2, color(0.36, 0.72, 1.0, 1.0));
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

        // Colonne de gauche : l'apparence
        let l = 24.0;
        self.title("APPARENCE", l, 192.0);
        self.choice(l, 218.0, ["Petite", "Moyenne", "Grande"], c.size, Act::Size);
        self.switch("Petite animation au survol", l, 258.0, c.anim, Flag::Anim);
        self.switch("Ombre sous la barre", l, 290.0, c.shadow, Flag::Shadow);
        self.switch("Même verre que rustyfiles", l, 322.0, c.follow, Flag::Follow);
        if !c.follow {
            self.slider(0, "Flou", l, 356.0, c.frost, &format!("{}", c.frost as i32));
            self.slider(1, "Sombre", l, 388.0, c.tint, &format!("{}", c.tint as i32));
            self.slider(2, "Courbure", l, 420.0, c.refraction, &format!("{}", c.refraction as i32));
            self.slider(3, "Couleurs", l, 452.0, c.saturation, &format!("{}", c.saturation as i32));
        } else {
            self.g.text("Flou et teinte suivent ton rustyfiles.", rect(l, 356.0, 330.0, 24.0), 11.5, false, false, white(0.55));
        }

        // Colonne de droite : le comportement
        let r = RIGHT;
        self.title("PROTÉGER L'ÉCRAN OLED", r, 192.0);
        self.switch("Faire disparaître la barre", r, 216.0, c.autohide, Flag::AutoHide);
        let comma = |t: String| t.replace('.', ",");
        self.slider(4, "Apparaît après", r, 248.0, c.appear, &comma(format!("{:.1} s", c.appear / 100.0)));
        self.slider(5, "Disparaît après", r, 280.0, c.hide_after, &comma(format!("{:.1} s", (c.hide_after / 10.0).max(0.2))));
        self.slider(6, "Animation", r, 312.0, c.speed, &format!("{} ms", (c.speed * 5.0).max(60.0) as i32));
        self.title("AFFICHAGE", r, 354.0);
        self.switch("Sur les deux écrans", r, 378.0, c.second, Flag::Second);
        self.switch("Heure et date", r, 410.0, c.clock, Flag::Clock);
        self.switch("Langue du clavier", r, 442.0, c.lang, Flag::Lang);
        self.switch("Bouton des icônes cachées", r, 474.0, c.tray, Flag::Tray);
        self.switch("Les fenêtres s'arrêtent au-dessus", r, 506.0, c.reserve, Flag::Reserve);
        self.switch("Lancer avec Windows", r, 538.0, c.startup, Flag::Startup);
        self.switch("Visible sur Discord", r, 570.0, c.discord, Flag::Discord);

        // Les applis
        self.title("TES APPLIS  (flèche : déplacer à gauche, croix : retirer)", l, 646.0);
        let cell = ((W - 110.0) / c.apps.len().max(1) as f32).min(56.0);
        for i in 0..c.apps.len() {
            let x = l + i as f32 * cell;
            let ic = rect(x + (cell - 30.0) / 2.0, 672.0, 30.0, 30.0);
            if let Some(Some(b)) = self.icons.get(i) {
                self.g.image(b, ic);
            }
            let left = rect(x + cell / 2.0 - 20.0, 704.0, 19.0, 17.0);
            let del = rect(x + cell / 2.0 + 1.0, 704.0, 19.0, 17.0);
            for (area, act, glyph) in [(left, Act::Earlier(i), "\u{E76B}"), (del, Act::Remove(i), "\u{E711}")] {
                self.g.fill(area, 5.0, white(if self.over == act { 0.28 } else { 0.1 }));
                self.g.glyph(glyph, area, 8.0, white(0.9));
                self.hits.push((area, act));
            }
        }
        let add = rect(W - 66.0, 672.0, 42.0, 42.0);
        self.g.fill(add, 12.0, white(if self.over == Act::Add { 0.24 } else { 0.11 }));
        self.g.glyph("\u{E710}", add, 14.0, white(0.95));
        self.hits.push((add, Act::Add));

        let footer = [
            (Act::Wallpaper, "Choisir un fond animé…", 24.0, 180.0),
            (Act::WallpaperOff, "Arrêter le fond animé", 212.0, 170.0),
            (Act::Quit, "Quitter et remettre la barre Windows", W - 264.0, 240.0),
        ];
        for (act, label, x, w) in footer {
            let r = rect(x, 730.0, w, 28.0);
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
}

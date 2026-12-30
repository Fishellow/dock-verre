//! Nos petits menus en verre : le clic droit et les icônes cachées.
use crate::gfx::{color, inside, rect, screen, wide, Gfx, Pane};
use crate::mixer;
use crate::tray;
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const ITEM: f32 = 36.0;
const CELL: f32 = 46.0;
const COLS: usize = 5;

pub struct Choice {
    pub id: usize,
    pub glyph: &'static str,
    pub text: String,
}

pub enum Kind {
    Menu(Vec<Choice>),
    Tray(Vec<tray::Icon>),
    Mixer(mixer::Mixer),
    /// Une capture d'écran qui attend qu'on la glisse quelque part.
    Shot(std::path::PathBuf),
    /// Ce qu'on peut faire des fichiers lâchés sur la barre.
    Offer(Vec<Choice>, Vec<std::path::PathBuf>),
    /// Le QR code à scanner avec le téléphone.
    Phone(crate::phone::Share, crate::qr::Code),
    /// Un petit mot au-dessus de la barre.
    Note(String),
    /// La discussion avec Claude.
    Chat(crate::chat::Chat),
}

pub struct Popup {
    pub hwnd: HWND,
    pub monitor: HMONITOR,
    pub g: Gfx,
    pub close: bool,
    pub kind: Kind,
    /// Point d'ancrage, en pixels : le menu s'ouvre au-dessus, centré.
    pub anchor: POINT,
    icons: Vec<Option<ID2D1Bitmap1>>,
    size: (f32, f32),
    hits: Vec<(D2D_RECT_F, usize)>,
    pub over: Option<usize>,
    pub opened: std::time::Instant,
}

fn measure(kind: &Kind) -> (f32, f32) {
    match kind {
        Kind::Menu(items) | Kind::Offer(items, _) => {
            let widest = items.iter().map(|c| c.text.chars().count()).max().unwrap_or(10) as f32;
            ((widest * 7.2 + 66.0).clamp(210.0, 380.0), items.len() as f32 * ITEM + 12.0)
        }
        Kind::Tray(icons) => {
            let rows = icons.len().div_ceil(COLS).max(1) as f32;
            (COLS as f32 * CELL + 16.0, rows * CELL + 44.0)
        }
        Kind::Mixer(m) => (mixer::WIDTH, m.height()),
        Kind::Chat(_) => (crate::chat::WIDTH, crate::chat::HEIGHT),
        Kind::Shot(_) => (264.0, 188.0),
        Kind::Phone(..) => (272.0, 344.0),
        Kind::Note(text) => ((text.chars().count() as f32 * 7.2 + 52.0).clamp(220.0, 460.0), 46.0),
    }
}

impl Popup {
    pub unsafe fn open(monitor: HMONITOR, class: &[u16], anchor: POINT, kind: Kind) -> windows::core::Result<Popup> {
        let (monitor, info) = screen(monitor, anchor);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let s = dx as f32 / 96.0;
        let m = info.rcMonitor;
        let size = measure(&kind);
        let (w, h) = ((size.0 * s) as i32, (size.1 * s) as i32);
        let x = inside(anchor.x - w / 2, m.left + 8, m.right - w - 8);
        let y = inside(anchor.y - h, m.top + 8, m.bottom - h - 8);
        // La capture arrive toute seule : elle ne doit pas prendre le clavier à ce que tu fais.
        let quiet = matches!(kind, Kind::Shot(_) | Kind::Phone(..) | Kind::Note(_));
        let extra = if quiet { WS_EX_NOACTIVATE } else { WINDOW_EX_STYLE(0) };
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP | extra,
            PCWSTR(class.as_ptr()), PCWSTR(wide("Menu de la barre").as_ptr()), WS_POPUP,
            x, y, w, h, None, None, GetModuleHandleW(None)?, None,
        )?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (s * 1000.0) as isize);
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let g = Gfx::new(hwnd, RECT { left: x, top: y, right: x + w, bottom: y + h }, monitor, (m.left, m.top), s)?;
        let icons = match &kind {
            Kind::Tray(list) => list.iter().map(|i| g.bitmap(i.width, i.height, &i.pixels)).collect(),
            Kind::Menu(_) | Kind::Mixer(_) | Kind::Offer(..) | Kind::Phone(..) | Kind::Note(_) | Kind::Chat(_) => Vec::new(),
            Kind::Shot(path) => vec![g.thumbnail(&path.to_string_lossy(), 512, false)],
        };
        if matches!(kind, Kind::Chat(_)) {
            windows::Win32::UI::Shell::DragAcceptFiles(hwnd, true);
        }
        crate::anim::open(hwnd);
        if quiet {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
            // La discussion attend qu'on tape : elle doit avoir le clavier pour de bon.
            if matches!(kind, Kind::Chat(_)) {
                crate::start::focus(hwnd);
            } else {
                let _ = SetForegroundWindow(hwnd);
            }
        }
        Ok(Popup { hwnd, monitor, g, close: false, kind, anchor, icons, size, hits: Vec::new(), over: None, opened: std::time::Instant::now() })
    }

    /// Mêmes icônes en nombre, mais relues : on change les images sans rouvrir le menu.
    pub unsafe fn retouch(&mut self, list: Vec<tray::Icon>) {
        self.icons = list.iter().map(|i| self.g.bitmap(i.width, i.height, &i.pixels)).collect();
        self.kind = Kind::Tray(list);
    }

    /// Numéro de la ligne (menu) ou de l'icône sous la souris.
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.hits.iter().find(|(r, _)| x >= r.left && x < r.right && y >= r.top && y < r.bottom).map(|h| h.1)
    }

    pub unsafe fn draw(&mut self, save: Option<&str>) -> windows::core::Result<()> {
        let (w, h) = self.size;
        let back = Pane { r: rect(0.0, 0.0, w, h), radius: 14.0 };
        self.g.begin(&[(&back, 1.0)], save.is_some());
        self.hits.clear();
        let white = |a: f32| color(1.0, 1.0, 1.0, a);
        let g = &self.g;
        g.fill(back.r, 14.0, color(0.07, 0.08, 0.11, 0.70));
        g.stroke(rect(0.5, 0.5, w - 1.0, h - 1.0), 14.0, white(0.14), 1.0);
        match &mut self.kind {
            Kind::Mixer(m) => m.draw(g),
            Kind::Chat(chat) => {
                // Plus opaque que les menus : on y lit du texte.
                g.fill(back.r, 14.0, color(0.035, 0.037, 0.047, 0.9));
                chat.draw(g, self.over, &mut self.hits);
                chat.beam(self.hwnd.0 as isize);
            }
            Kind::Shot(_) => {
                let picture = rect(10.0, 10.0, w - 20.0, h - 42.0);
                if let Some(Some(b)) = self.icons.first() {
                    g.image(b, picture);
                }
                let close = rect(w - 34.0, 8.0, 26.0, 26.0);
                g.fill(close, 13.0, color(0.05, 0.05, 0.07, if self.over == Some(1) { 0.95 } else { 0.72 }));
                g.glyph("\u{E711}", close, 10.0, white(0.96));
                g.text("Glisse-la, ou clique pour l'ouvrir", rect(6.0, h - 30.0, w - 12.0, 24.0), 11.5, false, true, white(0.8));
                // La croix d'abord : elle est posée sur l'image.
                self.hits.push((close, 1));
                self.hits.push((rect(0.0, 0.0, w, h), 0));
            }
            Kind::Note(text) => {
                g.glyph("\u{E945}", rect(14.0, 0.0, 22.0, h), 13.0, color(0.93, 0.6, 0.42, 1.0));
                g.text(text, rect(40.0, 0.0, w - 48.0, h), 12.5, false, false, white(0.96));
                self.hits.push((rect(0.0, 0.0, w, h), 0));
            }
            Kind::Phone(share, code) => {
                g.text("Envoyer au téléphone", rect(16.0, 10.0, w - 60.0, 26.0), 13.5, true, false, white(0.97));
                let close = rect(w - 34.0, 10.0, 24.0, 24.0);
                if self.over == Some(1) {
                    g.fill(close, 12.0, white(0.14));
                }
                g.glyph("\u{E711}", close, 10.0, white(0.85));
                self.hits.push((close, 1));
                // Noir sur blanc, avec la marge que les appareils photo attendent.
                let side = 232.0;
                let board = rect((w - side) / 2.0, 44.0, side, side);
                g.fill(board, 14.0, white(1.0));
                let cell = side / (code.side + 6) as f32;
                let black = color(0.0, 0.0, 0.0, 1.0);
                for y in 0..code.side {
                    let mut x = 0;
                    while x < code.side {
                        let start = x;
                        while x < code.side && code.dark(x, y) {
                            x += 1;
                        }
                        if x > start {
                            g.fill(rect(board.left + (start + 3) as f32 * cell, board.top + (y + 3) as f32 * cell, (x - start) as f32 * cell + 0.3, cell + 0.3), 0.0, black);
                        }
                        x += 1;
                    }
                }
                let what = match share.files.len() {
                    1 => crate::phone::name(&share.files[0]).chars().take(36).collect(),
                    n => format!("{n} fichiers"),
                };
                g.text(&what, rect(8.0, board.bottom + 8.0, w - 16.0, 22.0), 12.0, false, true, white(0.92));
                let (hint, tint) = if share.received.load(std::sync::atomic::Ordering::SeqCst) {
                    ("Reçu sur le téléphone", color(0.35, 0.88, 0.5, 1.0))
                } else {
                    ("Scanne avec l'appareil photo, même Wi-Fi", white(0.6))
                };
                g.text(hint, rect(8.0, board.bottom + 30.0, w - 16.0, 22.0), 11.5, false, true, tint);
            }
            Kind::Menu(items) | Kind::Offer(items, _) => {
                for (i, c) in items.iter().enumerate() {
                    let r = rect(6.0, 6.0 + i as f32 * ITEM, w - 12.0, ITEM - 2.0);
                    if self.over == Some(i) {
                        g.fill(r, 9.0, white(0.13));
                    }
                    g.glyph(c.glyph, rect(r.left + 6.0, r.top, 24.0, ITEM - 2.0), 13.0, white(0.85));
                    g.text(&c.text, rect(r.left + 40.0, r.top, r.right - r.left - 46.0, ITEM - 2.0), 13.0, false, false, white(0.96));
                    self.hits.push((r, i));
                }
            }
            Kind::Tray(list) => {
                for i in 0..list.len() {
                    let r = rect(8.0 + (i % COLS) as f32 * CELL, 8.0 + (i / COLS) as f32 * CELL, CELL - 2.0, CELL - 2.0);
                    if self.over == Some(i) {
                        g.fill(r, 10.0, white(0.14));
                    }
                    if let Some(b) = &self.icons[i] {
                        g.image(b, rect(r.left + 11.0, r.top + 11.0, 22.0, 22.0));
                    }
                    self.hits.push((r, i));
                }
                let label = match self.over.and_then(|i| list.get(i)) {
                    Some(i) => i.name.chars().take(34).collect(),
                    None if list.is_empty() => "Lecture des icônes…".to_string(),
                    None => String::new(),
                };
                g.text(&label, rect(6.0, h - 34.0, w - 12.0, 26.0), 11.5, false, true, white(0.8));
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

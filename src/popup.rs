//! Nos petits menus en verre : le clic droit et les icônes cachées.
use crate::gfx::{color, rect, wide, Gfx, Pane};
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
        Kind::Menu(items) => {
            let widest = items.iter().map(|c| c.text.chars().count()).max().unwrap_or(10) as f32;
            ((widest * 7.2 + 66.0).clamp(210.0, 380.0), items.len() as f32 * ITEM + 12.0)
        }
        Kind::Tray(icons) => {
            let rows = icons.len().div_ceil(COLS).max(1) as f32;
            (COLS as f32 * CELL + 16.0, rows * CELL + 44.0)
        }
        Kind::Mixer(m) => (mixer::WIDTH, m.height()),
    }
}

impl Popup {
    pub unsafe fn open(monitor: HMONITOR, class: &[u16], anchor: POINT, kind: Kind) -> windows::core::Result<Popup> {
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let s = dx as f32 / 96.0;
        let m = info.rcMonitor;
        let size = measure(&kind);
        let (w, h) = ((size.0 * s) as i32, (size.1 * s) as i32);
        let x = (anchor.x - w / 2).clamp(m.left + 8, m.right - w - 8);
        let y = (anchor.y - h).clamp(m.top + 8, m.bottom - h - 8);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            PCWSTR(class.as_ptr()), PCWSTR(wide("Menu de la barre").as_ptr()), WS_POPUP,
            x, y, w, h, None, None, GetModuleHandleW(None)?, None,
        )?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (s * 1000.0) as isize);
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let g = Gfx::new(hwnd, RECT { left: x, top: y, right: x + w, bottom: y + h }, monitor, (m.left, m.top), s)?;
        let icons = match &kind {
            Kind::Tray(list) => list.iter().map(|i| g.bitmap(i.width, i.height, &i.pixels)).collect(),
            Kind::Menu(_) | Kind::Mixer(_) => Vec::new(),
        };
        crate::anim::open(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        Ok(Popup { hwnd, monitor, g, close: false, kind, anchor, icons, size, hits: Vec::new(), over: None, opened: std::time::Instant::now() })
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
            Kind::Menu(items) => {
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

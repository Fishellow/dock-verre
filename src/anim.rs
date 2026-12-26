//! Ouverture et fermeture en douceur de nos fenêtres : fondu et petite glissade.
use std::any::Any;
use std::cell::RefCell;
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const IN: f32 = 0.18;
const OUT: f32 = 0.11;
const RISE: f32 = 26.0;

struct Anim {
    hwnd: HWND,
    start: Instant,
    /// Place finale de la fenêtre.
    x: i32,
    y: i32,
    /// En fermeture : ce qu'il faut garder en vie jusqu'à la fin.
    keep: Option<Box<dyn Any>>,
}

/// La barre et ses menus doivent apparaître sur les partages d'écran.
pub static VISIBLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

thread_local!(static LIST: RefCell<Vec<Anim>> = RefCell::new(Vec::new()));

pub fn active() -> bool {
    LIST.with(|l| !l.borrow().is_empty())
}

fn place(hwnd: HWND, x: i32, y: i32, alpha: f32) {
    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), (alpha.clamp(0.0, 1.0) * 255.0) as u8, LWA_ALPHA);
        let _ = SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// À appeler juste avant d'afficher la fenêtre.
pub fn open(hwnd: HWND) {
    unsafe {
        if VISIBLE.load(std::sync::atomic::Ordering::Relaxed) {
            let _ = SetWindowDisplayAffinity(hwnd, WDA_NONE);
        }
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        SetWindowLongW(hwnd, GWL_EXSTYLE, style | WS_EX_LAYERED.0 as i32);
        let mut r = RECT::default();
        let _ = GetWindowRect(hwnd, &mut r);
        place(hwnd, r.left, r.top + RISE as i32, 0.0);
        LIST.with(|l| l.borrow_mut().push(Anim { hwnd, start: Instant::now(), x: r.left, y: r.top, keep: None }));
    }
}

/// Affiche tout de suite, sans animation (fenêtre remplacée sur place).
pub fn skip(hwnd: HWND) {
    let found = LIST.with(|l| {
        let mut list = l.borrow_mut();
        list.iter().position(|a| a.hwnd == hwnd).map(|i| list.remove(i))
    });
    if let Some(a) = found {
        place(hwnd, a.x, a.y, 1.0);
    }
}

/// Fait disparaître la fenêtre puis la détruit.
pub fn close(hwnd: HWND, keep: Box<dyn Any>) {
    let mut r = RECT::default();
    let _ = unsafe { GetWindowRect(hwnd, &mut r) };
    LIST.with(|l| {
        let mut list = l.borrow_mut();
        let (x, y) = match list.iter().position(|a| a.hwnd == hwnd) {
            Some(i) => {
                let a = list.remove(i);
                (a.x, a.y)
            }
            None => (r.left, r.top),
        };
        list.push(Anim { hwnd, start: Instant::now(), x, y, keep: Some(keep) });
    });
    // Elle ne doit plus prendre les clics pendant qu'elle s'efface.
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        SetWindowLongW(hwnd, GWL_EXSTYLE, style | (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) as i32);
    }
}

/// Avance toutes les animations d'une image.
pub fn tick() {
    let mut done = Vec::new();
    LIST.with(|l| {
        l.borrow_mut().retain_mut(|a| {
            let t = a.start.elapsed().as_secs_f32();
            match a.keep {
                None => {
                    // Un léger rebond à l'arrivée.
                    let p = (t / IN).min(1.0) - 1.0;
                    let e = 1.0 + 2.0 * p * p * p + 1.0 * p * p;
                    place(a.hwnd, a.x, a.y + (RISE * (1.0 - e)).round() as i32, (t / IN * 1.8).min(1.0));
                    t < IN
                }
                Some(_) => {
                    let p = (t / OUT).min(1.0);
                    place(a.hwnd, a.x, a.y + (RISE * 0.6 * p * p).round() as i32, 1.0 - p);
                    if p >= 1.0 {
                        done.push((a.hwnd, a.keep.take()));
                    }
                    p < 1.0
                }
            }
        })
    });
    // Détruites hors de l'emprunt : Windows peut rappeler nos fonctions.
    for (hwnd, keep) in done {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        drop(keep);
    }
}

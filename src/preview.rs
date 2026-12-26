//! Aperçu en direct des fenêtres d'une appli, au survol de son icône (vignettes de Windows).
use std::cell::RefCell;
use windows::core::w;
use windows::Media::Control::{GlobalSystemMediaTransportControlsSessionManager as Manager, GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Hauteur de la vignette ; la largeur de chaque case suit la forme de sa fenêtre.
const THUMB: f32 = 150.0;
const HEIGHT: f32 = THUMB + 48.0;
const BAND: f32 = 58.0;

/// Ce que joue une appli, d'après les commandes multimédia de Windows.
#[derive(Clone)]
struct Media {
    source: String,
    title: String,
    playing: bool,
}

/// `action` : 0 précédent, 1 lecture/pause, 2 suivant, None pour seulement lire.
fn media(wanted: &str, action: Option<usize>) -> Option<Media> {
    let wanted = wanted.to_lowercase();
    std::thread::spawn(move || -> windows::core::Result<Option<Media>> {
        let manager = Manager::RequestAsync()?.get()?;
        for session in manager.GetSessions()? {
            let source = session.SourceAppUserModelId()?.to_string();
            if !source.to_lowercase().contains(&wanted) {
                continue;
            }
            if let Some(a) = action {
                let done = match a {
                    0 => session.TrySkipPreviousAsync()?.get()?,
                    1 => session.TryTogglePlayPauseAsync()?.get()?,
                    _ => session.TrySkipNextAsync()?.get()?,
                };
                if done {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
            }
            let playing = session.GetPlaybackInfo()?.PlaybackStatus()? == Status::Playing;
            let info = session.TryGetMediaPropertiesAsync()?.get()?;
            let (title, artist) = (info.Title()?.to_string(), info.Artist()?.to_string());
            let title = if artist.is_empty() { title } else { format!("{title}  ·  {artist}") };
            return Ok(Some(Media { source, title, playing }));
        }
        Ok(None)
    })
    .join()
    .ok()?
    .ok()?
}

struct Card {
    target: HWND,
    title: String,
    thumb: isize,
    /// Place de la case (unités logiques).
    x: f32,
    w: f32,
}

struct State {
    window: HWND,
    scale: f32,
    cards: Vec<Card>,
    /// (carte, sur la croix)
    over: Option<(usize, bool)>,
    /// Vignette sur laquelle la souris s'attarde.
    dwell: Option<(usize, std::time::Instant)>,
    zooming: bool,
    media: Option<Media>,
    /// Bouton de musique sous la souris.
    button: Option<usize>,
}

thread_local!(static STATE: RefCell<Option<State>> = RefCell::new(None));

pub fn open() -> bool {
    STATE.with(|s| s.borrow().is_some())
}

/// Le point (pixels) est-il sur l'aperçu, ou juste en dessous (le temps d'y aller) ?
pub fn contains(p: POINT) -> bool {
    STATE.with(|s| {
        s.borrow().as_ref().is_some_and(|st| {
            let mut r = RECT::default();
            let _ = unsafe { GetWindowRect(st.window, &mut r) };
            p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom + (16.0 * st.scale) as i32
        })
    })
}

pub fn hide() {
    let old = STATE.with(|s| s.borrow_mut().take());
    if let Some(st) = old {
        crate::anim::close(st.window, Box::new(()));
    }
}

/// `anchor` : milieu de l'icône, en haut de la barre (pixels écran).
pub unsafe fn show(targets: &[HWND], anchor: POINT, scale: f32, app: &str) {
    hide();
    let targets = &targets[..targets.len().min(5)];
    if targets.is_empty() {
        return;
    }
    static REGISTER: std::sync::Once = std::sync::Once::new();
    let Ok(inst) = GetModuleHandleW(None) else { return };
    REGISTER.call_once(|| {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: inst.into(),
            lpszClassName: w!("ApercuVerre"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
    });
    let px = |v: f32| (v * scale) as i32;
    let playing = media(app, None);
    // Forme de chaque fenêtre (une fenêtre réduite garde celle qu'elle avait).
    let shapes: Vec<f32> = targets
        .iter()
        .map(|&t| {
            let mut r = RECT::default();
            if IsIconic(t).as_bool() {
                let mut p = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                let _ = GetWindowPlacement(t, &mut p);
                r = p.rcNormalPosition;
            } else {
                let _ = GetWindowRect(t, &mut r);
            }
            ((r.right - r.left) as f32 / (r.bottom - r.top).max(1) as f32).clamp(0.3, 4.0)
        })
        .collect();
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST), &mut info);
    let m = info.rcMonitor;
    let mut sizes: Vec<(f32, f32)> = shapes.iter().map(|k| (THUMB * k, THUMB)).collect();
    // Tout doit tenir sur l'écran.
    let room = (m.right - m.left - 16) as f32 / scale - 8.0 - 16.0 * sizes.len() as f32;
    let shrink = (room / sizes.iter().map(|s| s.0.max(150.0)).sum::<f32>()).min(1.0);
    for s in &mut sizes {
        *s = (s.0 * shrink, s.1 * shrink);
    }
    let widths: Vec<f32> = sizes.iter().map(|s| s.0.max(150.0 * shrink) + 16.0).collect();
    let cards_wide = widths.iter().sum::<f32>() + 8.0;
    let (width, height) = (px(cards_wide), px(HEIGHT + if playing.is_some() { BAND } else { 0.0 }));
    let x = (anchor.x - width / 2).clamp(m.left + 8, (m.right - width - 8).max(m.left + 8));
    let Ok(window) = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("ApercuVerre"), w!("Aperçu"), WS_POPUP,
        x, anchor.y - height, width, height, None, None, inst, None,
    ) else { return };
    let round = DWMWCP_ROUND;
    let _ = DwmSetWindowAttribute(window, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as *const _, 4);

    let cards = targets
        .iter()
        .enumerate()
        .filter_map(|(i, &target)| {
            let mut text = [0u16; 160];
            let n = GetWindowTextW(target, &mut text) as usize;
            let thumb = DwmRegisterThumbnail(window, target).ok()?;
            let x = 4.0 + widths[..i].iter().sum::<f32>();
            let (tw, th) = sizes[i];
            let left = x + (widths[i] - tw) / 2.0;
            let top = 38.0 + (THUMB - th) / 2.0;
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE,
                rcDestination: RECT { left: px(left), top: px(top), right: px(left + tw), bottom: px(top + th) },
                fVisible: true.into(),
                ..Default::default()
            };
            let _ = DwmUpdateThumbnailProperties(thumb, &props);
            Some(Card { target, title: String::from_utf16_lossy(&text[..n]), thumb, x, w: widths[i] })
        })
        .collect();
    crate::anim::open(window);
    STATE.with(|s| *s.borrow_mut() = Some(State { window, scale, cards, over: None, dwell: None, zooming: false, media: playing, button: None }));
    let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
}

unsafe fn paint(h: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let screen = BeginPaint(h, &mut ps);
    if !STATE.with(|s| s.borrow().is_some()) {
        let _ = EndPaint(h, &ps);
        return;
    }
    let mut client = RECT::default();
    let _ = GetClientRect(h, &mut client);
    // Dessin en mémoire puis recopie : aucun clignotement.
    let dc = CreateCompatibleDC(screen);
    let bitmap = CreateCompatibleBitmap(screen, client.right, client.bottom);
    let old = SelectObject(dc, bitmap);
    STATE.with(|s| {
        let borrowed = s.borrow();
        let Some(st) = borrowed.as_ref() else { return };
        let px = |v: f32| (v * st.scale) as i32;
        let fill = |r: RECT, rgb: u32, radius: i32| {
            let brush = CreateSolidBrush(COLORREF(rgb));
            let (ob, op) = (SelectObject(dc, brush), SelectObject(dc, GetStockObject(NULL_PEN)));
            let _ = RoundRect(dc, r.left, r.top, r.right + 1, r.bottom + 1, radius, radius);
            SelectObject(dc, ob);
            SelectObject(dc, op);
            let _ = DeleteObject(brush);
        };
        fill(RECT { left: -1, top: -1, right: client.right + 1, bottom: client.bottom + 1 }, 0x001F1A18, 0);
        let font = CreateFontW(-px(12.5), 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
        let old_font = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT);
        let cards: &[Card] = if st.zooming { &[] } else { &st.cards };
        for (i, c) in cards.iter().enumerate() {
            let (x, wide) = (c.x, c.w);
            if st.over.is_some_and(|o| o.0 == i) {
                fill(RECT { left: px(x + 2.0), top: px(4.0), right: px(x + wide - 2.0), bottom: px(HEIGHT - 4.0) }, 0x0038302C, px(12.0));
            }
            SetTextColor(dc, COLORREF(0x00F2EEEC));
            let mut title: Vec<u16> = c.title.encode_utf16().collect();
            let mut r = RECT { left: px(x + 12.0), top: px(10.0), right: px(x + wide - 38.0), bottom: px(34.0) };
            DrawTextW(dc, &mut title, &mut r, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);
            if let Some((o, on_cross)) = st.over {
                if o == i {
                    let area = RECT { left: px(x + wide - 34.0), top: px(11.0), right: px(x + wide - 10.0), bottom: px(33.0) };
                    if on_cross {
                        fill(area, 0x004A40D0, px(8.0));
                    }
                    let mut cross: Vec<u16> = "✕".encode_utf16().collect();
                    let mut a = area;
                    DrawTextW(dc, &mut cross, &mut a, DT_SINGLELINE | DT_VCENTER | DT_CENTER);
                }
            }
        }
        if let Some((i, since)) = st.dwell.filter(|_| !st.zooming) {
            let p = ((since.elapsed().as_secs_f32() - WAIT) / TRACE).clamp(0.0, 1.0);
            if let Some(c) = st.cards.get(i).filter(|_| p > 0.0) {
                trace(dc, (c.x + 3.0, 5.0, c.x + c.w - 3.0, HEIGHT - 5.0), st.scale, p);
            }
        }
        if let Some(m) = &st.media {
            SetTextColor(dc, COLORREF(0x00F2EEEC));
            let width = client.right;
            let mut title: Vec<u16> = m.title.encode_utf16().collect();
            let mut r = RECT { left: px(10.0), top: px(HEIGHT - 4.0), right: width - px(10.0), bottom: px(HEIGHT + 18.0) };
            DrawTextW(dc, &mut title, &mut r, DT_SINGLELINE | DT_CENTER | DT_END_ELLIPSIS | DT_NOPREFIX);
            let glyphs = CreateFontW(-px(14.0), 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe Fluent Icons"));
            SelectObject(dc, glyphs);
            for (i, glyph) in ["\u{E892}", if m.playing { "\u{E769}" } else { "\u{E768}" }, "\u{E893}"].iter().enumerate() {
                let left = width / 2 + px(-66.0 + i as f32 * 46.0);
                let area = RECT { left, top: px(HEIGHT + 22.0), right: left + px(40.0), bottom: px(HEIGHT + 50.0) };
                fill(area, if st.button == Some(i) { 0x00F28C3A } else { 0x0038302C }, px(10.0));
                let mut text: Vec<u16> = glyph.encode_utf16().collect();
                let mut a = area;
                DrawTextW(dc, &mut text, &mut a, DT_SINGLELINE | DT_VCENTER | DT_CENTER);
            }
            SelectObject(dc, old_font);
            let _ = DeleteObject(glyphs);
        }
        SelectObject(dc, old_font);
        let _ = DeleteObject(font);
    });
    let _ = BitBlt(screen, 0, 0, client.right, client.bottom, dc, 0, 0, SRCCOPY);
    SelectObject(dc, old);
    let _ = DeleteObject(bitmap);
    let _ = DeleteDC(dc);
    let _ = EndPaint(h, &ps);
}

/// Attente avant le trait, puis durée de son tour.
const WAIT: f32 = 0.45;
const TRACE: f32 = 0.85;

/// Trait lumineux qui part en haut à gauche et fait le tour ; `p` va de 0 à 1.
unsafe fn trace(dc: HDC, r: (f32, f32, f32, f32), scale: f32, p: f32) {
    let (left, top, right, bottom) = r;
    let round = 12.0;
    let mut path: Vec<(f32, f32)> = vec![(left + round, top)];
    let corners = [(right - round, top + round, -90.0f32), (right - round, bottom - round, 0.0), (left + round, bottom - round, 90.0), (left + round, top + round, 180.0)];
    for (cx, cy, start) in corners {
        for k in 0..=8 {
            let a = (start + k as f32 * 11.25).to_radians();
            path.push((cx + round * a.cos(), cy + round * a.sin()));
        }
    }
    let lengths: Vec<f32> = path.windows(2).map(|s| (s[1].0 - s[0].0).hypot(s[1].1 - s[0].1)).collect();
    let mut left_over = lengths.iter().sum::<f32>() * p;
    let px = |v: (f32, f32)| POINT { x: (v.0 * scale) as i32, y: (v.1 * scale) as i32 };
    let mut drawn = vec![px(path[0])];
    let mut head = path[0];
    for (s, length) in path.windows(2).zip(lengths) {
        let k = (left_over / length.max(0.001)).min(1.0);
        head = (s[0].0 + (s[1].0 - s[0].0) * k, s[0].1 + (s[1].1 - s[0].1) * k);
        drawn.push(px(head));
        left_over -= length;
        if left_over <= 0.0 {
            break;
        }
    }
    // Halo, puis cœur clair (couleurs en bleu-vert-rouge).
    for (width, rgb) in [(6.0, 0x005A3A24), (3.5, 0x00D88A3C), (1.5, 0x00FFF0D8)] {
        let pen = CreatePen(PS_SOLID, (width * scale) as i32, COLORREF(rgb));
        let old = SelectObject(dc, pen);
        let _ = Polyline(dc, &drawn);
        SelectObject(dc, old);
        let _ = DeleteObject(pen);
    }
    let brush = CreateSolidBrush(COLORREF(0x00FFFFFF));
    let (ob, op) = (SelectObject(dc, brush), SelectObject(dc, GetStockObject(NULL_PEN)));
    let h = px(head);
    let d = (3.5 * scale) as i32;
    let _ = Ellipse(dc, h.x - d, h.y - d, h.x + d + 1, h.y + d + 1);
    SelectObject(dc, ob);
    SelectObject(dc, op);
    let _ = DeleteObject(brush);
}

/// La vignette grandit jusqu'à la place de la fenêtre, puis la vraie fenêtre prend le relais.
unsafe fn zoom(h: HWND, i: usize) {
    let Some((target, thumb, others, from)) = STATE.with(|s| {
        let mut borrowed = s.borrow_mut();
        let st = borrowed.as_mut()?;
        let c = st.cards.get(i)?;
        let mut r = RECT::default();
        let _ = GetWindowRect(st.window, &mut r);
        let k = st.scale;
        let from = RECT {
            left: r.left + ((c.x + 6.0) * k) as i32,
            top: r.top + (38.0 * k) as i32,
            right: r.left + ((c.x + c.w - 6.0) * k) as i32,
            bottom: r.top + ((38.0 + THUMB) * k) as i32,
        };
        let others: Vec<isize> = st.cards.iter().enumerate().filter(|(n, _)| *n != i).map(|(_, c)| c.thumb).collect();
        let found = (c.target, c.thumb, others, from);
        st.zooming = true;
        st.dwell = None;
        Some(found)
    }) else {
        return;
    };
    for t in others {
        let _ = DwmUnregisterThumbnail(t);
    }
    let mut to = RECT::default();
    let mut p = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    let _ = GetWindowPlacement(target, &mut p);
    if IsIconic(target).as_bool() && p.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0 {
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut info);
        to = info.rcWork;
    } else if IsIconic(target).as_bool() {
        to = p.rcNormalPosition;
    } else {
        let _ = GetWindowRect(target, &mut to);
    }
    let start = std::time::Instant::now();
    loop {
        let t = (start.elapsed().as_secs_f32() / 0.2).min(1.0);
        let e = 1.0 - (1.0 - t).powi(3);
        let mix = |a: i32, b: i32| a + ((b - a) as f32 * e) as i32;
        let (x, y) = (mix(from.left, to.left), mix(from.top, to.top));
        let (w, hgt) = (mix(from.right, to.right) - x, mix(from.bottom, to.bottom) - y);
        let _ = SetWindowPos(h, HWND_TOPMOST, x, y, w, hgt, SWP_NOACTIVATE);
        let props = DWM_THUMBNAIL_PROPERTIES { dwFlags: DWM_TNP_RECTDESTINATION, rcDestination: RECT { left: 0, top: 0, right: w, bottom: hgt }, ..Default::default() };
        let _ = DwmUpdateThumbnailProperties(thumb, &props);
        let _ = InvalidateRect(h, None, false);
        let _ = UpdateWindow(h);
        let _ = DwmFlush();
        if t >= 1.0 {
            break;
        }
    }
    if IsIconic(target).as_bool() {
        let _ = ShowWindow(target, SW_RESTORE);
    }
    let _ = SetForegroundWindow(target);
    hide();
}

fn set_dwell(h: HWND, card: Option<usize>) {
    let started = STATE.with(|s| {
        let mut borrowed = s.borrow_mut();
        let Some(st) = borrowed.as_mut() else { return false };
        if st.dwell.map(|d| d.0) == card {
            return false;
        }
        st.dwell = card.map(|i| (i, std::time::Instant::now()));
        true
    });
    if started {
        unsafe {
            if card.is_some() {
                SetTimer(h, 1, 15, None);
            } else {
                let _ = KillTimer(h, 1);
            }
            let _ = InvalidateRect(h, None, false);
        }
    }
}

fn media_hit(h: HWND, l: LPARAM) -> Option<usize> {
    let x = (l.0 & 0xffff) as i16 as f32;
    let y = ((l.0 >> 16) & 0xffff) as i16 as f32;
    let mut client = RECT::default();
    let _ = unsafe { GetClientRect(h, &mut client) };
    STATE.with(|s| {
        let borrowed = s.borrow();
        let st = borrowed.as_ref()?;
        st.media.as_ref()?;
        let (x, y) = ((x - client.right as f32 / 2.0) / st.scale + 66.0, y / st.scale - HEIGHT);
        let i = (x / 46.0).floor();
        (y >= 22.0 && y < 50.0 && (0.0..3.0).contains(&i)).then_some(i as usize)
    })
}

fn set_button(h: HWND, button: Option<usize>) {
    let changed = STATE.with(|s| s.borrow_mut().as_mut().is_some_and(|st| std::mem::replace(&mut st.button, button) != button));
    if changed {
        let _ = unsafe { InvalidateRect(h, None, false) };
    }
}

fn hit(l: LPARAM) -> Option<(usize, bool)> {
    let x = (l.0 & 0xffff) as i16 as f32;
    let y = ((l.0 >> 16) & 0xffff) as i16 as f32;
    STATE.with(|s| {
        let borrowed = s.borrow();
        let st = borrowed.as_ref()?;
        let (x, y) = (x / st.scale, y / st.scale);
        let i = st.cards.iter().position(|c| x >= c.x && x < c.x + c.w)?;
        let c = &st.cards[i];
        (y < HEIGHT).then(|| (i, x > c.x + c.w - 34.0 && y < 34.0))
    })
}

fn set_over(h: HWND, over: Option<(usize, bool)>) {
    let changed = STATE.with(|s| s.borrow_mut().as_mut().is_some_and(|st| std::mem::replace(&mut st.over, over) != over));
    if changed {
        let _ = unsafe { InvalidateRect(h, None, false) };
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => paint(h),
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            let _ = TrackMouseEvent(&mut t);
            set_over(h, hit(l));
            set_button(h, media_hit(h, l));
            // Sur la vignette elle-même (ni le titre, ni la croix, ni les boutons).
            let y = ((l.0 >> 16) & 0xffff) as i16 as f32;
            let scale = STATE.with(|s| s.borrow().as_ref().map(|st| st.scale)).unwrap_or(1.0);
            set_dwell(h, hit(l).filter(|o| !o.1 && y / scale >= 36.0).map(|o| o.0));
        }
        WM_MOUSELEAVE => {
            set_over(h, None);
            set_button(h, None);
            set_dwell(h, None);
        }
        WM_TIMER => {
            let now = STATE.with(|s| s.borrow().as_ref().and_then(|st| st.dwell));
            if let Some((i, since)) = now {
                if since.elapsed().as_secs_f32() >= WAIT + TRACE {
                    let _ = KillTimer(h, 1);
                    zoom(h, i);
                } else {
                    let _ = InvalidateRect(h, None, false);
                }
            }
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONUP => {
            if let Some(i) = media_hit(h, l) {
                let source = STATE.with(|s| s.borrow().as_ref().and_then(|st| st.media.as_ref().map(|m| m.source.clone())));
                if let Some(now) = source.and_then(|s| media(&s, Some(i))) {
                    STATE.with(|s| s.borrow_mut().as_mut().map(|st| st.media = Some(now)));
                    let _ = InvalidateRect(h, None, false);
                }
                return LRESULT(0);
            }
            if let Some((i, close)) = hit(l) {
                let target = STATE.with(|s| s.borrow().as_ref().and_then(|st| st.cards.get(i).map(|c| c.target)));
                if let Some(t) = target {
                    if close {
                        let _ = PostMessageW(t, WM_CLOSE, WPARAM(0), LPARAM(0));
                    } else {
                        if IsIconic(t).as_bool() {
                            let _ = ShowWindow(t, SW_RESTORE);
                        }
                        let _ = SetForegroundWindow(t);
                    }
                    hide();
                }
            }
        }
        _ => return DefWindowProcW(h, msg, wp, l),
    }
    LRESULT(0)
}

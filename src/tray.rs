//! Les icônes de Windows, lues dans sa barre (cachée) pour les montrer dans la nôtre.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone)]
pub struct Icon {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// BGRA prémultiplié
    pub pixels: Vec<u8>,
}

/// Vrai tant qu'on se sert de la barre Windows (invisible) : ne pas la recacher.
pub static OPEN: AtomicBool = AtomicBool::new(false);
/// Vrai quand la liste des icônes vient d'être relue.
pub static FRESH: AtomicBool = AtomicBool::new(false);
pub static ICONS: Mutex<Vec<Icon>> = Mutex::new(Vec::new());
pub static BATTERY: Mutex<String> = Mutex::new(String::new());
pub static HEADSET: Mutex<String> = Mutex::new(String::new());

fn background(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        f();
        CoUninitialize();
    });
}

/// Les boutons de la barre Windows ou de son sous-menu.
unsafe fn elements(window: HWND) -> windows::core::Result<Vec<IUIAutomationElement>> {
    let ui: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
    let all = ui.ElementFromHandle(window)?.FindAll(TreeScope_Descendants, &ui.CreateTrueCondition()?)?;
    (0..all.Length()?).map(|i| all.GetElement(i)).collect()
}

fn id(e: &IUIAutomationElement) -> String {
    unsafe { e.CurrentAutomationId().map(|s| s.to_string()).unwrap_or_default() }
}

fn name(e: &IUIAutomationElement) -> String {
    let full = unsafe { e.CurrentName().map(|s| s.to_string()).unwrap_or_default() };
    full.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string()
}

unsafe fn bridge() -> windows::core::Result<HWND> {
    let bar = FindWindowW(w!("Shell_TrayWnd"), None)?;
    FindWindowExW(bar, None, w!("Windows.UI.Composition.DesktopWindowContentBridge"), None)
}

/// (classe, texte entier, bord gauche) d'un bouton de la barre Windows.
fn button(e: &IUIAutomationElement) -> (String, String, i32) {
    unsafe {
        (
            e.CurrentClassName().map(|s| s.to_string()).unwrap_or_default(),
            e.CurrentName().map(|s| s.to_string()).unwrap_or_default(),
            e.CurrentBoundingRectangle().map(|r| r.left).unwrap_or(i32::MAX),
        )
    }
}

/// La flèche des icônes cachées. Le micro, la langue, le réseau, l'heure… portent le même
/// identifiant qu'elle, dans un ordre qui change : cliquer sur le micro ouvre les Paramètres.
/// Elle est un bouton ordinaire, au texte d'une seule ligne (la langue en a plusieurs), le plus à gauche.
fn arrow(buttons: &[(String, String, i32)]) -> Option<usize> {
    let lines = |t: &str| t.lines().filter(|l| !l.trim().is_empty()).count();
    let plain = |b: &(String, String, i32)| b.0 == "SystemTray.NormalButton" && lines(&b.1) == 1;
    (0..buttons.len()).filter(|&i| plain(&buttons[i])).min_by_key(|&i| buttons[i].2)
}

/// Le pourcentage écrit dans le nom d'une icône : « Souris — 90 % » donne « 90 % ».
fn percent(name: &str) -> Option<String> {
    let before = name.split_once('%')?.0.trim_end();
    let digits = &before[before.trim_end_matches(|c: char| c.is_ascii_digit()).len()..];
    (!digits.is_empty()).then(|| format!("{digits} %"))
}

fn is_headset(name: &str) -> bool {
    let name = name.to_lowercase();
    ["casque", "écouteur", "headset", "headphone", "earbud"].iter().any(|k| name.contains(k))
}

/// (souris ou autre périphérique, casque) : vide quand aucune icône ne donne le niveau.
fn levels(names: &[String]) -> (String, String) {
    let find = |headset: bool| names.iter().filter(|n| is_headset(n) == headset).find_map(|n| percent(n)).unwrap_or_default();
    (find(false), find(true))
}

/// Les pourcentages de batterie affichés par les icônes (souris, casque…), s'il y en a.
pub fn read_battery() {
    background(|| unsafe {
        let Ok(found) = bridge().and_then(|b| elements(b)) else { return };
        let names: Vec<String> = found.iter().filter(|e| id(e) == "NotifyItemIcon").map(name).collect();
        let (mouse, headset) = levels(&names);
        *BATTERY.lock().unwrap() = mouse;
        *HEADSET.lock().unwrap() = headset;
    });
}

/// Les icônes du sous-menu et leur case, dans la fenêtre.
unsafe fn cells(menu: HWND) -> Vec<(String, RECT)> {
    let mut o = RECT::default();
    let _ = GetWindowRect(menu, &mut o);
    let found = elements(menu).unwrap_or_default();
    let case = |e: &IUIAutomationElement| {
        let r = e.CurrentBoundingRectangle().ok()?;
        Some((name(e), RECT { left: r.left - o.left, top: r.top - o.top, right: r.right - o.left, bottom: r.bottom - o.top }))
    };
    found.iter().filter(|e| id(e) == "NotifyItemIcon").filter_map(case).collect()
}

/// Mêmes cases aux mêmes endroits : le sous-menu ne glisse plus.
fn still(a: &[(String, RECT)], b: &[(String, RECT)]) -> bool {
    !a.is_empty() && a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.1 == b.1)
}

/// Attend la fin de l'animation d'ouverture : plus ou moins longue selon la charge du PC.
unsafe fn settle(menu: HWND) {
    let start = Instant::now();
    let mut before = cells(menu);
    while start.elapsed() < Duration::from_millis(600) {
        std::thread::sleep(Duration::from_millis(30));
        let now = cells(menu);
        if still(&before, &now) {
            return;
        }
        before = now;
    }
}

/// Lit les icônes sur une photo prise menu immobile. Rien si le menu bouge ou se referme :
/// mieux vaut garder les icônes d'avant que d'en montrer des coupées.
unsafe fn capture(menu: HWND) -> Option<Vec<Icon>> {
    let start = Instant::now();
    let mut last: Option<Vec<u8>> = None;
    loop {
        let before = cells(menu);
        let (w, h, shot) = photo(menu)?;
        let late = start.elapsed() > Duration::from_millis(500);
        let inside = |r: &RECT| r.left >= 0 && r.top >= 0 && r.right <= w && r.bottom <= h;
        if still(&before, &cells(menu)) && before.iter().all(|(_, r)| inside(r)) {
            // Deux photos pareilles, sauf si une icône est animée : on ne l'attend pas sans fin.
            if late || last.as_ref() == Some(&shot) {
                let icon = |(name, area): (String, RECT)| {
                    let (width, height, pixels) = cut(&shot, w, h, area);
                    Icon { name, width, height, pixels }
                };
                return Some(before.into_iter().map(icon).collect());
            }
            last = Some(shot);
        } else if late {
            return None;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// Ouvre le sous-menu de Windows hors de l'écran, fait `f`, et rend la barre invisible à nouveau.
unsafe fn with_overflow(keep_open: bool, f: impl FnOnce(HWND)) -> windows::core::Result<()> {
    let front = GetForegroundWindow();
    let bar = FindWindowW(w!("Shell_TrayWnd"), None)?;
    let style = GetWindowLongW(bar, GWL_EXSTYLE);
    SetWindowLongW(bar, GWL_EXSTYLE, style | WS_EX_LAYERED.0 as i32);
    let _ = SetLayeredWindowAttributes(bar, COLORREF(0), 1, LWA_ALPHA);
    let _ = ShowWindow(bar, SW_SHOWNA);
    std::thread::sleep(Duration::from_millis(120));
    let result = (|| {
        let all: Vec<_> = elements(bridge()?)?.into_iter().filter(|e| id(e) == "SystemTrayIcon").collect();
        let seen: Vec<_> = all.iter().map(button).collect();
        let chevron = &all[arrow(&seen).ok_or_else(|| windows::core::Error::from(E_FAIL))?];
        let button: IUIAutomationInvokePattern = chevron.GetCurrentPatternAs(UIA_InvokePatternId)?;
        // Déjà créé mais caché : on le rend invisible avant qu'il apparaisse.
        let ghost = FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), None).ok().map(|m| {
            let old = GetWindowLongW(m, GWL_EXSTYLE);
            SetWindowLongW(m, GWL_EXSTYLE, old | WS_EX_LAYERED.0 as i32);
            let _ = SetLayeredWindowAttributes(m, COLORREF(0), 1, LWA_ALPHA);
            (m, old)
        });
        button.Invoke()?;
        let start = Instant::now();
        let menu = loop {
            match FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), None) {
                Ok(m) if IsWindowVisible(m).as_bool() => break m,
                _ if start.elapsed() > Duration::from_millis(800) => return Err(windows::core::Error::from_win32()),
                _ => std::thread::sleep(Duration::from_millis(15)),
            }
        };
        let _ = SetWindowPos(menu, None, -32000, -32000, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        std::thread::sleep(Duration::from_millis(150));
        settle(menu);
        f(menu);
        if !keep_open && IsWindowVisible(menu).as_bool() {
            let _ = button.Invoke();
            std::thread::sleep(Duration::from_millis(80));
        }
        if let Some((m, old)) = ghost {
            SetWindowLongW(m, GWL_EXSTYLE, old);
        }
        Ok(())
    })();
    let _ = ShowWindow(bar, SW_HIDE);
    SetWindowLongW(bar, GWL_EXSTYLE, style);
    if !keep_open && !front.0.is_null() {
        let _ = SetForegroundWindow(front);
    }
    result
}

/// Photographie la fenêtre : (largeur, hauteur, pixels BGRA).
unsafe fn photo(window: HWND) -> Option<(i32, i32, Vec<u8>)> {
    let mut r = RECT::default();
    GetWindowRect(window, &mut r).ok()?;
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let screen = GetDC(None);
    let dc = CreateCompatibleDC(screen);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let bitmap = CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    let old = SelectObject(dc, bitmap);
    let ok = PrintWindow(window, dc, PRINT_WINDOW_FLAGS(2)).as_bool();
    let pixels = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec();
    SelectObject(dc, old);
    let _ = DeleteObject(bitmap);
    let _ = DeleteDC(dc);
    ReleaseDC(None, screen);
    ok.then_some((w, h, pixels))
}

/// Découpe une icône et rend transparent le fond uni autour.
fn cut(shot: &[u8], width: i32, height: i32, area: RECT) -> (u32, u32, Vec<u8>) {
    let (w, h) = (area.right - area.left, area.bottom - area.top);
    let at = |x: i32, y: i32| -> [u8; 3] {
        let i = ((y.clamp(0, height - 1) * width + x.clamp(0, width - 1)) * 4) as usize;
        [shot[i], shot[i + 1], shot[i + 2]]
    };
    let ground = at(area.left + 3, area.top + h / 2);
    // Où est vraiment le dessin ? Selon le PC, l'icône peut être plus grande que prévu ou
    // décalée : on la cherche dans la case (sans ses bords arrondis) pour ne jamais la couper.
    let edge = w.min(h) / 10;
    let (mut left, mut top, mut right, mut bottom) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for y in area.top + edge..area.bottom - edge {
        for x in area.left + edge..area.right - edge {
            let p = at(x, y);
            if (0..3).any(|k| (p[k] as i32 - ground[k] as i32).abs() > 24) {
                (left, top, right, bottom) = (left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1));
            }
        }
    }
    // L'icône normale garde le même cadrage qu'avant : 6/10 de la case.
    let usual = (w.min(h) * 6 / 10).max(1);
    let (mut side, mut x0, mut y0) = (usual, area.left + (w - usual) / 2, area.top + (h - usual) / 2);
    if right > left && (left < x0 || top < y0 || right > x0 + usual || bottom > y0 + usual) {
        side = usual.max((right - left).max(bottom - top) + 2);
        (x0, y0) = ((left + right - side) / 2, (top + bottom - side) / 2);
    }
    let mut out = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            let p = at(x0 + x, y0 + y);
            let far = (0..3).map(|k| (p[k] as i32 - ground[k] as i32).abs()).max().unwrap_or(0);
            let alpha = ((far as f32 - 9.0) / 36.0).clamp(0.0, 1.0);
            // Retire la part de fond mélangée dans les bords.
            for k in 0..3 {
                out.push((p[k] as f32 - ground[k] as f32 * (1.0 - alpha)).clamp(0.0, 255.0 * alpha) as u8);
            }
            out.push((alpha * 255.0) as u8);
        }
    }
    (side as u32, side as u32, out)
}

pub fn refresh() {
    if OPEN.swap(true, Ordering::SeqCst) {
        return;
    }
    background(|| unsafe {
        let _ = with_overflow(false, |menu| {
            let Some(icons) = capture(menu) else { return };
            if !icons.is_empty() {
                *ICONS.lock().unwrap() = icons;
                FRESH.store(true, Ordering::SeqCst);
            }
        });
        OPEN.store(false, Ordering::SeqCst);
    });
}

/// Transmet ton clic à l'icône : le sous-menu (hors écran) est amené pile sous la souris.
pub fn press(wanted: String, right: bool) {
    if OPEN.swap(true, Ordering::SeqCst) {
        return;
    }
    background(move || unsafe {
        let front = GetForegroundWindow();
        let mut mouse = POINT::default();
        let _ = GetCursorPos(&mut mouse);
        let _ = with_overflow(true, |menu| {
            let Some(e) = elements(menu).ok().and_then(|v| v.into_iter().find(|e| name(e) == wanted)) else { return };
            let (Ok(r), mut origin) = (e.CurrentBoundingRectangle(), RECT::default()) else { return };
            let _ = GetWindowRect(menu, &mut origin);
            let style = GetWindowLongW(menu, GWL_EXSTYLE);
            SetWindowLongW(menu, GWL_EXSTYLE, style | WS_EX_LAYERED.0 as i32);
            let _ = SetLayeredWindowAttributes(menu, COLORREF(0), 1, LWA_ALPHA);
            let x = origin.left + mouse.x - (r.left + r.right) / 2;
            let y = origin.top + mouse.y - (r.top + r.bottom) / 2;
            let _ = SetWindowPos(menu, HWND_TOPMOST, x, y, 0, 0, SWP_NOSIZE);
            std::thread::sleep(Duration::from_millis(60));
            let (down, up) = if right { (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP) } else { (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP) };
            let click = |flags| INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: flags, ..Default::default() } } };
            SendInput(&[click(down), click(up)], std::mem::size_of::<INPUT>() as i32);
            if right {
                // Le menu de l'icône doit rester : on ne range le sous-menu qu'une fois ce menu fermé.
                // Entre-temps il laisse passer la souris.
                SetWindowLongW(menu, GWL_EXSTYLE, style | (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) as i32);
                std::thread::sleep(Duration::from_millis(400));
                let owner = GetForegroundWindow();
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(60) {
                    let classic = FindWindowW(w!("#32768"), None).is_ok_and(|m| IsWindowVisible(m).as_bool());
                    let own = owner != menu && owner != front && !owner.0.is_null() && IsWindowVisible(owner).as_bool() && GetForegroundWindow() == owner;
                    if !classic && !own {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            } else {
                std::thread::sleep(Duration::from_millis(250));
            }
            let _ = SetWindowPos(menu, None, -32000, -32000, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            SetWindowLongW(menu, GWL_EXSTYLE, style);
        });
        OPEN.store(false, Ordering::SeqCst);
    });
}

#[cfg(test)]
mod decoupe {
    use super::*;

    /// Une case 40×40 grise avec un carré blanc de `size` points, posé à (x, y).
    fn cell(x: i32, y: i32, size: i32) -> Vec<u8> {
        let mut shot = vec![40u8; 40 * 40 * 4];
        for row in y..y + size {
            for col in x..x + size {
                let i = ((row * 40 + col) * 4) as usize;
                shot[i..i + 3].fill(255);
            }
        }
        shot
    }

    fn whites(x: i32, y: i32, size: i32) -> usize {
        let area = RECT { left: 0, top: 0, right: 40, bottom: 40 };
        cut(&cell(x, y, size), 40, 40, area).2.chunks(4).filter(|p| p[0] == 255).count()
    }

    #[test]
    fn une_icone_plus_grande_ou_decentree_reste_entiere() {
        assert_eq!(whites(12, 12, 16), 256); // l'icône normale
        assert_eq!(whites(4, 4, 32), 1024); // plus grande que prévu
        assert_eq!(whites(20, 6, 16), 256); // pas au milieu
    }

    #[test]
    fn une_icone_normale_garde_sa_taille() {
        let area = RECT { left: 0, top: 0, right: 40, bottom: 40 };
        assert_eq!(cut(&cell(12, 12, 16), 40, 40, area).0, 24);
    }
}

#[cfg(test)]
mod tests {
    use super::{arrow, levels};

    #[test]
    fn la_fleche_n_est_pas_confondue_avec_le_micro() {
        let b = |class: &str, name: &str, x| (format!("SystemTray.{class}"), name.to_string(), x);
        let mut bar = vec![
            b("AccentText", "Confidentialité\nMicrophone utilisé par : Discord", 1694),
            b("NormalButton", "Indicateur d’entrée\nAnglais (États-Unis)", 1726),
            b("AccentButton", "Réseau\nAccès Internet", 1774),
            b("OmniButton", "Horloge 00:34", 1834),
            b("ShowDesktopButton", "Afficher le Bureau", 1908),
            b("NormalButton", "Afficher les icônes cachées", 1566),
        ];
        assert_eq!(arrow(&bar), Some(5));
        // Pas de flèche : on ne clique sur rien d'autre.
        bar.pop();
        assert_eq!(arrow(&bar), None);
    }

    /// À lancer à la main, ne clique sur rien : montre les boutons de la vraie barre et celui choisi.
    #[test]
    #[ignore]
    fn la_fleche_de_la_vraie_barre() {
        unsafe {
            let _ = super::CoInitializeEx(None, super::COINIT_MULTITHREADED);
            let all = super::elements(super::bridge().unwrap()).unwrap();
            let seen: Vec<_> = all.iter().filter(|e| super::id(e) == "SystemTrayIcon").map(super::button).collect();
            println!("{seen:#?}");
            println!("choisi : {:?}", seen[arrow(&seen).unwrap()]);
        }
    }

    fn read(names: &[&str]) -> (String, String) {
        levels(&names.iter().map(|n| n.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn souris_et_casque_ne_se_melangent_pas() {
        let both = ("90 %".to_string(), "59 %".to_string());
        assert_eq!(read(&["Casque PRO X — 59 %", "Souris Scyrox — 90 %"]), both);
        assert_eq!(read(&["Souris Scyrox — 90 %", "Casque PRO X — 59 %, en charge"]), both);
    }

    #[test]
    fn un_casque_eteint_ne_montre_rien() {
        assert_eq!(read(&["Casque PRO X — éteint ou hors de portée", "Souris Scyrox — 90 %"]), ("90 %".into(), String::new()));
        assert_eq!(read(&["Son", "100 % de rien"]), ("100 %".into(), String::new()));
        assert_eq!(read(&["Réseau", "%"]), (String::new(), String::new()));
    }
}

#[cfg(test)]
mod ouverture {
    use super::*;

    #[test]
    fn un_menu_qui_glisse_n_est_pas_immobile() {
        let at = |top| vec![("Son".to_string(), RECT { left: 17, top, right: 57, bottom: top + 40 })];
        assert!(still(&at(17), &at(17)));
        assert!(!still(&at(21), &at(17)));
        assert!(!still(&at(17), &[]));
        assert!(!still(&[], &[]));
    }

    /// À lancer à la main : ouvre plusieurs fois le vrai sous-menu, les icônes doivent être les mêmes.
    #[test]
    #[ignore]
    fn les_icones_sont_les_memes_a_chaque_ouverture() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let mut turns: Vec<Vec<Icon>> = Vec::new();
            for turn in 0..8 {
                let start = Instant::now();
                with_overflow(false, |menu| {
                    let icons = capture(menu);
                    println!("tour {turn} : {:?} icônes en {} ms", icons.as_ref().map(Vec::len), start.elapsed().as_millis());
                    turns.extend(icons);
                })
                .unwrap();
                std::thread::sleep(Duration::from_millis(500));
            }
            assert!(turns.len() >= 7, "{} lectures réussies", turns.len());
            for t in &turns[1..] {
                assert_eq!(t.len(), turns[0].len());
                let changed: Vec<_> = t.iter().zip(&turns[0]).filter(|(a, b)| a.pixels != b.pixels).map(|(a, _)| &a.name).collect();
                println!("différentes du tour 0 : {changed:?}");
                assert!(changed.len() <= 2, "{changed:?}");
            }
        }
    }
}

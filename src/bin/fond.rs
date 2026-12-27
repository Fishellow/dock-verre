#![windows_subsystem = "windows"]
//! Fond d'écran animé : mpv joue la vidéo derrière les icônes, en pause dès qu'une fenêtre couvre l'écran.
use std::io::Write;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Instant, SystemTime};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// mpv à côté du programme, là où les installateurs le rangent, ou dans le PATH.
fn mpv() -> Option<PathBuf> {
    let var = |v: &str| std::env::var(v).unwrap_or_default();
    let near = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("mpv.exe")));
    let known = [
        (var("USERPROFILE"), "Desktop\\claude code\\mpv\\app\\mpv.exe"),
        (var("ProgramFiles"), "MPV Player\\mpv.exe"),
        (var("ProgramFiles"), "mpv\\mpv.exe"),
        (var("LOCALAPPDATA"), "Programs\\mpv\\mpv.exe"),
        (var("LOCALAPPDATA"), "Microsoft\\WinGet\\Links\\mpv.exe"),
        (var("USERPROFILE"), "scoop\\apps\\mpv\\current\\mpv.exe"),
    ];
    let path = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).map(|d| d.join("mpv.exe")).collect::<Vec<_>>()).unwrap_or_default();
    near.into_iter().chain(known.into_iter().map(|(root, rest)| PathBuf::from(root).join(rest))).chain(path).find(|p| p.is_file())
}

/// Sans lecteur vidéo il n'y a pas de fond animé : on propose de l'installer.
unsafe fn need_mpv() -> bool {
    if mpv().is_some() {
        return true;
    }
    let oui = MessageBoxW(
        HWND::default(),
        w!("Il manque mpv, le lecteur gratuit qui affiche le fond animé.\n\nL'installer maintenant ? (Windows demandera une autorisation)"),
        w!("dock-verre"),
        MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND,
    );
    if oui == IDYES {
        // fenêtre visible : on voit le téléchargement avancer
        let _ = Command::new("winget.exe").args(["install", "-e", "--id", "shinchiro.mpv", "--accept-source-agreements", "--accept-package-agreements"]).status();
        if mpv().is_none() {
            MessageBoxW(HWND::default(), w!("mpv n'a pas pu être installé. Télécharge-le sur mpv.io puis choisis à nouveau le fond."), w!("dock-verre"), MB_OK | MB_SETFOREGROUND);
        }
    }
    mpv().is_some()
}

struct Screen {
    monitor: HMONITOR,
    area: RECT,
    host: HWND,
    mpv: Child,
    pipe: String,
    paused: bool,
}

fn list() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("fond.txt"))).unwrap_or_default()
}

fn video() -> String {
    std::fs::read_to_string(list()).unwrap_or_default().trim().trim_start_matches('\u{feff}').to_string()
}

fn stamp() -> (Option<SystemTime>, Vec<String>) {
    (std::fs::metadata(list()).and_then(|m| m.modified()).ok(), excluded())
}

/// Fichier à côté du programme.
fn beside(name: &str) -> PathBuf {
    list().with_file_name(name)
}

/// Les écrans où tu ne veux pas de fond animé (un nom par ligne).
fn excluded() -> Vec<String> {
    std::fs::read_to_string(beside("fond-ecrans.txt")).unwrap_or_default().lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()
}

/// Les écrans qui doivent avoir le fond.
unsafe fn wanted() -> Vec<(HMONITOR, RECT)> {
    let no = excluded();
    monitors()
        .into_iter()
        .filter(|(m, _)| {
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            let _ = GetMonitorInfoW(*m, &mut info.monitorInfo);
            let n = info.szDevice.iter().position(|&c| c == 0).unwrap_or(0);
            !no.contains(&String::from_utf16_lossy(&info.szDevice[..n]))
        })
        .collect()
}

/// Lancement avec Windows tant qu'un fond est choisi, sauf si tu l'as désactivé dans les réglages.
fn startup(on: bool) {
    let on = on && !beside("fond-manuel.txt").exists();
    let exe = std::env::current_exe().map(|p| format!("\"{}\"", p.display())).unwrap_or_default();
    let key = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    let mut c = Command::new("reg.exe");
    if on {
        c.args(["add", key, "/v", "FondVerre", "/t", "REG_SZ", "/d", &exe, "/f"]);
    } else {
        c.args(["delete", key, "/v", "FondVerre", "/f"]);
    }
    let _ = c.creation_flags(0x0800_0000).status();
}

fn send(pipe: &str, command: &str) -> bool {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(pipe)
        .and_then(|mut f| f.write_all(format!("{command}\n").as_bytes()))
        .is_ok()
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(h, m, w, l)
}

unsafe fn monitors() -> Vec<(HMONITOR, RECT)> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, r: *mut RECT, l: LPARAM) -> BOOL {
        (*(l.0 as *mut Vec<(HMONITOR, RECT)>)).push((m, *r));
        true.into()
    }
    let mut v: Vec<(HMONITOR, RECT)> = Vec::new();
    let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut v as *mut _ as isize));
    v
}

/// Le bureau : la fenêtre parente, et celle derrière laquelle se glisser (les icônes).
unsafe fn desktop() -> Option<(HWND, HWND)> {
    let progman = FindWindowW(w!("Progman"), None).ok()?;
    let mut r = 0usize;
    SendMessageTimeoutW(progman, 0x052C, WPARAM(0xD), LPARAM(1), SMTO_NORMAL, 1000, Some(&mut r));
    // Windows 11 récent : les icônes sont un enfant direct du bureau.
    if let Ok(icons) = FindWindowExW(progman, None, w!("SHELLDLL_DefView"), None) {
        return Some((progman, icons));
    }
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        if FindWindowExW(h, None, w!("SHELLDLL_DefView"), None).is_ok() {
            if let Ok(next) = FindWindowExW(None, h, w!("WorkerW"), None) {
                *(l.0 as *mut HWND) = next;
            }
        }
        true.into()
    }
    let mut worker = HWND::default();
    let _ = EnumWindows(Some(each), LPARAM(&mut worker as *mut _ as isize));
    (!worker.0.is_null()).then_some((worker, HWND_TOP))
}

unsafe fn start(job: HANDLE, path: &str) -> Vec<Screen> {
    let Some((parent, behind)) = desktop() else { return Vec::new() };
    let inst = GetModuleHandleW(None).unwrap_or_default();
    let mut screens = Vec::new();
    for (n, (monitor, area)) in wanted().into_iter().enumerate() {
        let mut corner = [POINT { x: area.left, y: area.top }];
        MapWindowPoints(None, parent, &mut corner);
        let (w, h) = (area.right - area.left, area.bottom - area.top);
        // Fenêtre créée à part puis rattachée au bureau.
        let Ok(host) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("FondVerre"), w!("Fond"), WS_POPUP,
            area.left, area.top, w, h, None, None, inst, None,
        ) else { continue };
        SetWindowLongW(host, GWL_STYLE, (WS_CHILD | WS_CLIPCHILDREN).0 as i32);
        let _ = SetParent(host, parent);
        let _ = SetLayeredWindowAttributes(host, COLORREF(0), 255, LWA_ALPHA);
        let _ = SetWindowPos(host, behind, corner[0].x, corner[0].y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let pipe = format!("\\\\.\\pipe\\fondverre-{}-{n}", std::process::id());
        let child = Command::new(mpv().unwrap_or_else(|| "mpv.exe".into()))
            .arg(format!("--wid={}", host.0 as usize))
            .arg(format!("--input-ipc-server={pipe}"))
            .args([
                "--no-config", "--load-scripts=no", "--no-audio", "--loop-file=inf", "--image-display-duration=inf",
                "--hwdec=auto-safe", "--profile=fast", "--panscan=1.0", "--osc=no", "--osd-level=0",
                "--input-default-bindings=no", "--input-vo-keyboard=no", "--cursor-autohide=no",
                "--stop-screensaver=no", "--demuxer-max-bytes=16MiB", "--demuxer-max-back-bytes=4MiB",
                "--media-controls=no", "--",
            ])
            .arg(path)
            .creation_flags(0x0800_0000)
            .spawn();
        match child {
            Ok(mpv) => {
                // mpv s'arrête avec ce programme, quoi qu'il arrive.
                let _ = AssignProcessToJobObject(job, HANDLE(mpv.as_raw_handle() as _));
                screens.push(Screen { monitor, area, host, mpv, pipe, paused: false });
            }
            Err(_) => {
                let _ = DestroyWindow(host);
            }
        }
    }
    screens
}

unsafe fn stop(screens: &mut Vec<Screen>) {
    for s in screens.iter_mut() {
        let _ = s.mpv.kill();
        let _ = s.mpv.wait();
        let _ = DestroyWindow(s.host);
    }
    screens.clear();
}

/// Les écrans entièrement recouverts par une fenêtre agrandie ou en plein écran.
unsafe fn covered() -> Vec<isize> {
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        let out = &mut *(l.0 as *mut Vec<isize>);
        if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() {
            return true.into();
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
        let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        if cloaked != 0 || ex & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0) != 0 {
            return true.into();
        }
        let mut class = [0u16; 32];
        let n = GetClassNameW(h, &mut class) as usize;
        if matches!(String::from_utf16_lossy(&class[..n]).as_str(), "Progman" | "WorkerW") {
            return true.into();
        }
        let m = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mut r = RECT::default();
        if !GetMonitorInfoW(m, &mut info).as_bool() || GetWindowRect(h, &mut r).is_err() {
            return true.into();
        }
        let a = info.rcMonitor;
        if IsZoomed(h).as_bool() || (r.left <= a.left && r.top <= a.top && r.right >= a.right && r.bottom >= a.bottom) {
            out.push(m.0 as isize);
        }
        true.into()
    }
    let mut v: Vec<isize> = Vec::new();
    let _ = EnumWindows(Some(each), LPARAM(&mut v as *mut _ as isize));
    v
}

fn main() {
    unsafe {
        let _one = CreateMutexW(None, true, w!("FondVerreUnique"));
        if GetLastError() == ERROR_ALREADY_EXISTS || video().is_empty() {
            return;
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let Ok(inst) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: inst.into(),
            lpszClassName: w!("FondVerre"),
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let Ok(job) = CreateJobObjectW(None, PCWSTR::null()) else { return };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let _ = SetInformationJobObject(
            job, JobObjectExtendedLimitInformation, &limits as *const _ as *const _,
            std::mem::size_of_val(&limits) as u32,
        );
        if !need_mpv() {
            return;
        }
        startup(true);
        let mut seen = stamp();
        let mut screens = start(job, &video());
        let mut born = Instant::now();
        loop {
            MsgWaitForMultipleObjects(None, false, 500, QS_ALLINPUT);
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if stamp() != seen {
                seen = stamp();
                let path = video();
                if path.is_empty() {
                    break;
                }
                stop(&mut screens);
                screens = start(job, &path);
                born = Instant::now();
            }
            // Explorateur relancé, écran branché, mpv fermé : on reconstruit.
            let broken = screens.len() != wanted().len()
                || screens.iter_mut().any(|s| !IsWindow(s.host).as_bool() || !matches!(s.mpv.try_wait(), Ok(None)));
            if broken && born.elapsed().as_secs() > 10 {
                stop(&mut screens);
                screens = start(job, &video());
                born = Instant::now();
            }
            let full = covered();
            for s in &mut screens {
                let pause = full.contains(&(s.monitor.0 as isize));
                let _ = s.area;
                if pause != s.paused && send(&s.pipe, &format!("{{\"command\":[\"set_property\",\"pause\",{pause}]}}")) {
                    s.paused = pause;
                }
            }
        }
        stop(&mut screens);
        startup(false);
    }
}

//! La touche Windows ouvre notre menu. Win+E, Win+D, etc. restent à Windows.
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::SeqCst};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// La touche Windows vient d'être pressée seule.
pub static PRESSED: AtomicBool = AtomicBool::new(false);
static HELD: AtomicBool = AtomicBool::new(false);
static ALONE: AtomicBool = AtomicBool::new(false);
static WAKE: AtomicIsize = AtomicIsize::new(0);
static TYPING: AtomicBool = AtomicBool::new(false);
static QUEUE: std::sync::Mutex<Vec<Typed>> = std::sync::Mutex::new(Vec::new());

pub enum Typed {
    Char(char),
    Key(u16),
}

/// Notre menu est ouvert : ce qu'on tape lui revient, quelle que soit la fenêtre qui a le clavier.
pub fn typing(on: bool) {
    TYPING.store(on, SeqCst);
}

pub fn take() -> Vec<Typed> {
    std::mem::take(&mut *QUEUE.lock().unwrap())
}

/// Vrai si la touche a été prise pour le menu.
unsafe fn catch(vk: u32, scan: u32) -> bool {
    let down = |v: VIRTUAL_KEY| GetAsyncKeyState(v.0 as i32) < 0;
    if down(VK_CONTROL) || down(VK_MENU) || down(VK_LWIN) || down(VK_RWIN) {
        return false;
    }
    let vk16 = vk as u16;
    let typed = if matches!(vk16, 0x0D | 0x1B | 0x21 | 0x22 | 0x25..=0x28) {
        Typed::Key(vk16)
    } else if vk16 == VK_BACK.0 {
        Typed::Char('\u{8}')
    } else {
        let mut state = [0u8; 256];
        if down(VK_SHIFT) {
            state[VK_SHIFT.0 as usize] = 0x80;
        }
        state[VK_CAPITAL.0 as usize] = (GetKeyState(VK_CAPITAL.0 as i32) & 1) as u8;
        let layout = GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), None));
        let mut out = [0u16; 4];
        if ToUnicodeEx(vk, scan, &state, &mut out, 4, layout) != 1 {
            return false;
        }
        match char::from_u32(out[0] as u32) {
            Some(c) if !c.is_control() => Typed::Char(c),
            _ => return false,
        }
    };
    QUEUE.lock().unwrap().push(typed);
    let _ = PostMessageW(HWND(WAKE.load(SeqCst) as *mut _), WM_NULL, WPARAM(0), LPARAM(0));
    true
}

fn key(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: flags, ..Default::default() } } }
}

unsafe extern "system" fn hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        let k = &*(l.0 as *const KBDLLHOOKSTRUCT);
        if k.flags.0 & LLKHF_INJECTED.0 == 0 {
            let win = k.vkCode == VK_LWIN.0 as u32 || k.vkCode == VK_RWIN.0 as u32;
            let down = w.0 as u32 == WM_KEYDOWN || w.0 as u32 == WM_SYSKEYDOWN;
            if win && down {
                if !HELD.swap(true, SeqCst) {
                    let other = [VK_SHIFT, VK_CONTROL, VK_MENU].iter().any(|v| GetAsyncKeyState(v.0 as i32) < 0);
                    ALONE.store(!other, SeqCst);
                }
            } else if down {
                ALONE.store(false, SeqCst);
                if TYPING.load(SeqCst) && catch(k.vkCode, k.scanCode) {
                    return LRESULT(1);
                }
            } else if win {
                HELD.store(false, SeqCst);
                if ALONE.swap(false, SeqCst) {
                    // Une touche sans effet avant le relâchement : Windows n'ouvre pas son menu.
                    let mask = VIRTUAL_KEY(0xE8);
                    let release = key(VIRTUAL_KEY(k.vkCode as u16), KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY);
                    SendInput(&[key(mask, KEYBD_EVENT_FLAGS(0)), key(mask, KEYEVENTF_KEYUP), release], std::mem::size_of::<INPUT>() as i32);
                    PRESSED.store(true, SeqCst);
                    let _ = PostMessageW(HWND(WAKE.load(SeqCst) as *mut _), WM_NULL, WPARAM(0), LPARAM(0));
                    return LRESULT(1);
                }
            }
        }
    }
    CallNextHookEx(None, code, w, l)
}

/// Dans son propre fil, pour répondre tout de suite même quand la barre travaille.
pub fn install(wake: HWND) {
    WAKE.store(wake.0 as isize, SeqCst);
    std::thread::spawn(|| unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        if SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), module, 0).is_err() {
            return;
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {}
    });
}

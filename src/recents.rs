//! Les fichiers récents d'une appli, ceux de la « liste de raccourcis » de Windows.

use crate::gfx::wide;
use windows::core::{Interface, PCWSTR, PWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::UI::Shell::Common::IObjectArray;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow, PROPERTYKEY};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Combien de fichiers dans le menu.
const MOST: usize = 6;

pub struct Recent {
    pub name: String,
    path: String,
}

/// Le nom que Windows donne à une appli pour ranger ses fichiers récents.
const APP_ID: PROPERTYKEY = PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5 };

unsafe fn take(p: PWSTR) -> String {
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as *const _));
    s
}

unsafe fn id_of(store: &IPropertyStore) -> Option<String> {
    let value = store.GetValue(&APP_ID).ok()?;
    let id = take(PropVariantToStringAlloc(&value).ok()?);
    (!id.is_empty()).then_some(id)
}

/// Une appli du magasin affichée par un navigateur (Netflix dans Edge…) : son vrai chemin.
pub unsafe fn web_app(hwnd: HWND, exe: &str) -> Option<String> {
    if exe != "msedge.exe" && exe != "chrome.exe" {
        return None;
    }
    let store = SHGetPropertyStoreForWindow::<_, IPropertyStore>(hwnd).ok()?;
    store_path(&id_of(&store)?)
}

/// Seules les applis du magasin ont un « ! » dans leur nom ; Edge et Chrome eux-mêmes n'en ont pas.
fn store_path(id: &str) -> Option<String> {
    let (package, _) = id.split_once('!')?;
    (!package.to_lowercase().starts_with("microsoft.microsoftedge")).then(|| format!("shell:AppsFolder\\{id}"))
}

/// Le nom affiché d'une appli du magasin.
pub unsafe fn store_name(path: &str) -> Option<String> {
    let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide(path).as_ptr()), None).ok()?;
    let name = take(item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?);
    (!name.is_empty()).then_some(name)
}

/// Un programme installé « normalement » est connu par son dossier standard suivi de la suite du chemin.
unsafe fn known_folder_id(exe: &str) -> Option<String> {
    for folder in [FOLDERID_ProgramFilesX64, FOLDERID_ProgramFilesX86, FOLDERID_System, FOLDERID_Windows] {
        let Ok(base) = SHGetKnownFolderPath(&folder, KF_FLAG_DEFAULT, None) else { continue };
        let base = take(base);
        if exe.len() > base.len() && exe.is_char_boundary(base.len()) && exe[..base.len()].eq_ignore_ascii_case(&base) && exe[base.len()..].starts_with('\\') {
            return Some(format!("{{{folder:?}}}{}", &exe[base.len()..]));
        }
    }
    None
}

/// Tous les noms possibles de l'appli, du plus sûr au moins sûr.
unsafe fn ids(path: &str, windows_of_app: &[(HWND, String)]) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(id) = path.strip_prefix("shell:AppsFolder\\") {
        out.push(id.to_string());
    }
    for (hwnd, _) in windows_of_app {
        if let Ok(store) = SHGetPropertyStoreForWindow::<_, IPropertyStore>(*hwnd) {
            out.extend(id_of(&store));
        }
    }
    let mut programs: Vec<String> = windows_of_app.iter().map(|w| w.1.clone()).collect();
    let lower = path.to_lowercase();
    if lower.ends_with(".lnk") {
        if let Ok(link) = CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER) {
            let file = wide(path);
            if link.cast::<IPersistFile>().and_then(|f| f.Load(PCWSTR(file.as_ptr()), STGM_READ)).is_ok() {
                if let Ok(store) = link.cast::<IPropertyStore>() {
                    out.extend(id_of(&store));
                }
                let mut target = [0u16; 520];
                if link.GetPath(&mut target, std::ptr::null_mut(), 0).is_ok() {
                    let len = target.iter().position(|&c| c == 0).unwrap_or(0);
                    programs.push(String::from_utf16_lossy(&target[..len]));
                }
            }
        }
    } else if lower.ends_with(".exe") {
        programs.push(path.to_string());
    }
    for program in programs.iter().filter(|p| !p.is_empty()) {
        out.extend(known_folder_id(program));
        out.push(program.clone());
    }
    out.dedup();
    out
}

unsafe fn entry(items: &IObjectArray, n: u32) -> Option<Recent> {
    // Un fichier, ou un raccourci (certaines applis rangent leurs dossiers ainsi).
    let path = if let Ok(item) = items.GetAt::<IShellItem>(n) {
        take(item.GetDisplayName(SIGDN_FILESYSPATH).ok()?)
    } else {
        let link: IShellLinkW = items.GetAt(n).ok()?;
        let mut target = [0u16; 520];
        link.GetArguments(&mut target).ok()?;
        let len = target.iter().position(|&c| c == 0).unwrap_or(0);
        String::from_utf16_lossy(&target[..len]).trim_matches('"').to_string()
    };
    if !std::path::Path::new(&path).exists() {
        return None;
    }
    let mut name = path.rsplit('\\').next().unwrap_or(&path).to_string();
    if name.chars().count() > 40 {
        name = name.chars().take(39).chain(['…']).collect();
    }
    Some(Recent { name, path })
}

unsafe fn list(id: &str) -> Vec<Recent> {
    let Ok(lists) = CoCreateInstance::<_, IApplicationDocumentLists>(&ApplicationDocumentLists, None, CLSCTX_INPROC_SERVER) else { return Vec::new() };
    let id = wide(id);
    if lists.SetAppID(PCWSTR(id.as_ptr())).is_err() {
        return Vec::new();
    }
    let Ok(items) = lists.GetList::<IObjectArray>(ADLT_RECENT, 20) else { return Vec::new() };
    let count = items.GetCount().unwrap_or(0);
    (0..count).filter_map(|n| entry(&items, n)).take(MOST).collect()
}

/// `windows_of_app` : les fenêtres ouvertes de l'appli, avec le chemin de leur programme.
pub unsafe fn of(path: &str, windows_of_app: &[(HWND, String)]) -> Vec<Recent> {
    ids(path, windows_of_app).iter().map(|id| list(id)).find(|l| !l.is_empty()).unwrap_or_default()
}

/// Ouvre le fichier avec l'appli dont on a fait le clic droit.
pub unsafe fn open(file: &Recent, app: &str) {
    let (verb, target) = (wide("open"), wide(&file.path));
    let lower = app.to_lowercase();
    if lower.ends_with(".exe") || lower.ends_with(".lnk") {
        let (program, argument) = (wide(app), wide(&format!("\"{}\"", file.path)));
        ShellExecuteW(None, PCWSTR(verb.as_ptr()), PCWSTR(program.as_ptr()), PCWSTR(argument.as_ptr()), None, SW_SHOWNORMAL);
    } else {
        ShellExecuteW(None, PCWSTR(verb.as_ptr()), PCWSTR(target.as_ptr()), None, None, SW_SHOWNORMAL);
    }
}

#[cfg(test)]
mod essais {
    use super::*;

    /// Sur ce PC : `cargo test --release --bin dock-verre recents_de_mes_applis -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn recents_de_mes_applis() {
        unsafe {
            let _ = windows::Win32::System::Ole::OleInitialize(None);
            let text = std::fs::read_to_string("app/dock.json").unwrap();
            let config: serde_json::Value = serde_json::from_str(&text).unwrap();
            for app in config["apps"].as_array().unwrap() {
                let path = app["path"].as_str().unwrap_or_default();
                let found = of(path, &[]);
                println!("{} ({path}) : {} fichiers {:?}", app["name"], found.len(), ids(path, &[]));
            }
        }
    }
}

#[cfg(test)]
mod applis_web {
    #[test]
    fn netflix_n_est_pas_edge() {
        let netflix = "4DF9E0F8.Netflix_mcm4njqhnhss8!Netflix.App";
        assert_eq!(super::store_path(netflix).as_deref(), Some(r"shell:AppsFolder\4DF9E0F8.Netflix_mcm4njqhnhss8!Netflix.App"));
        // les fenêtres normales des navigateurs restent aux navigateurs
        assert_eq!(super::store_path("MSEdge"), None);
        assert_eq!(super::store_path("Helium.L6TWYRZC5M6WEELJHLQRNKGU.UserData.Profile1"), None);
        assert_eq!(super::store_path("Microsoft.MicrosoftEdge.Stable_8wekyb3d8bbwe!App"), None);
    }
}

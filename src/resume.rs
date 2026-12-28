//! « Reprendre où tu en étais » : la barre note les applis ouvertes ; après une coupure (PC éteint
//! ou en veille), un clic rouvre celles d'avant, avec leur projet quand on le reconnaît.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Open {
    /// le programme
    pub app: String,
    /// le titre de sa fenêtre, pour retrouver le fichier ouvert
    pub title: String,
}

#[derive(Serialize, Deserialize, Default)]
struct Saved {
    /// secondes depuis 1970, à la dernière note
    at: u64,
    now: Vec<Open>,
    /// ce qui était ouvert avant la dernière coupure
    before: Vec<Open>,
}

/// Au-delà de ce silence, ce qui était noté appartient à « la dernière fois ».
const GAP: u64 = 45 * 60;

fn read(file: &Path) -> Saved {
    std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn step(mut saved: Saved, open: Vec<Open>, at: u64) -> Saved {
    if at.saturating_sub(saved.at) > GAP && !saved.now.is_empty() {
        saved.before = std::mem::take(&mut saved.now);
    }
    saved.now = open;
    saved.at = at;
    saved
}

/// Note ce qui est ouvert ; à appeler de temps en temps (toutes les minutes).
pub fn note(file: &Path, open: Vec<Open>) {
    let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO).as_secs();
    let saved = step(read(file), open, at);
    if let Ok(text) = serde_json::to_string(&saved) {
        let _ = std::fs::write(file, text);
    }
}

pub fn before(file: &Path) -> Vec<Open> {
    read(file).before
}

/// Les programmes qu'on ne rouvre pas : ceux de Windows et ceux qui démarrent tout seuls.
pub fn worth(exe: &str) -> bool {
    ![
        "explorer.exe", "applicationframehost.exe", "textinputhost.exe", "systemsettings.exe", "shellexperiencehost.exe", "searchhost.exe", "startmenuexperiencehost.exe",
        "lockapp.exe", "dock-verre.exe", "widgets.exe", "courrier.exe", "fond.exe", "installer.exe", "taskmgr.exe", "mpv.exe",
    ]
    .contains(&exe)
}

/// Le fichier récent dont le nom apparaît dans le titre de la fenêtre.
pub fn project<'a>(title: &str, recent: impl IntoIterator<Item = &'a str>) -> Option<usize> {
    let title = title.to_lowercase();
    recent.into_iter().position(|name| {
        let file = PathBuf::from(name);
        let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or(name).to_lowercase();
        stem.len() >= 3 && title.contains(&stem)
    })
}

#[cfg(test)]
mod essais {
    use super::*;

    fn open(app: &str) -> Vec<Open> {
        vec![Open { app: app.into(), title: String::new() }]
    }

    #[test]
    fn apres_une_coupure_on_garde_la_derniere_fois() {
        let s = step(Saved::default(), open("a"), 1000);
        assert!(s.before.is_empty());
        let s = step(s, open("b"), 1060);
        assert!(s.before.is_empty());
        let s = step(s, open("c"), 1060 + GAP + 1);
        assert_eq!(s.before, open("b"));
        assert_eq!(step(s, open("d"), 1060 + GAP + 61).before, open("b"));
    }

    #[test]
    fn le_projet_vient_du_titre() {
        let recent = ["beat 12.flp", "a.txt", "morceau.flp"];
        assert_eq!(project("morceau.flp - FL Studio 21", recent), Some(2));
        assert_eq!(project("FL Studio 21", recent), None);
    }
}

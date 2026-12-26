//! Réglages des widgets, partagés entre la barre (qui les change) et widgets.exe (qui les applique).
use std::path::PathBuf;

#[derive(Clone, PartialEq)]
pub struct Conf {
    /// dans l'ordre de KEYS
    pub show: [bool; N],
    /// verrouillé : la souris ne le déplace plus
    pub lock: [bool; N],
    pub compact: bool,
    /// taille de chaque widget, en pourcent (50 à 160)
    pub size: [f32; N],
    /// style de chaque widget, dans l'ordre de STYLES
    pub skin: [usize; N],
    pub icons: bool,
    /// bureau compact : 0 étiquette, 1 icônes, 2 liste
    pub desk: usize,
}

pub const N: usize = 10;
#[allow(dead_code)]
pub const STYLES: [&str; 7] = ["Sans fond", "Papier", "Collage", "Aero", "Noir", "Blanc", "Verre"];
const KEYS: [&str; N] = ["heure", "claude", "musique", "bureau", "meteo", "calendrier", "pc", "notes", "taches", "minuteur"];

pub fn path() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("widgets-reglages.txt"))).unwrap_or_default()
}

pub fn load() -> Conf {
    let mut c = Conf { show: [true, true, true, true, true, false, false, true, true, false], compact: true, size: [90.0; N], skin: [0; N], icons: false, desk: 0, lock: [false; N] };
        // Le widget Claude n'a de sens que si Claude Code est utilisé sur ce PC.
        c.show[1] &= std::env::var("USERPROFILE").is_ok_and(|u| std::path::Path::new(&u).join(".claude").is_dir());
    for line in std::fs::read_to_string(path()).unwrap_or_default().lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let Ok(n) = v.trim().parse::<f32>() else { continue };
        match k {
            "compact" => c.compact = n == 1.0,
            "taille" => c.size = [n.clamp(50.0, 160.0); N],
            // ancien réglage commun : devient le style de départ
            "fond" => c.skin = [usize::from(n >= 20.0); N],
            "icones" => c.icons = n == 1.0,
            "style_bureau" => c.desk = (n as usize).min(2),
            _ => {
                if let Some(i) = k.strip_prefix("peau_").and_then(|k| KEYS.iter().position(|x| *x == k)) {
                    c.skin[i] = (n.max(0.0) as usize).min(STYLES.len() - 1);
                }
                if let Some(i) = k.strip_prefix("pin_").and_then(|k| KEYS.iter().position(|x| *x == k)) {
                    c.lock[i] = n == 1.0;
                }
                if let Some(i) = k.strip_prefix("taille_").and_then(|k| KEYS.iter().position(|x| *x == k)) {
                    c.size[i] = n.clamp(50.0, 160.0);
                }
                if let Some(i) = KEYS.iter().position(|x| *x == k) {
                    c.show[i] = n == 1.0;
                }
            }
        }
    }
    c
}

pub fn save(c: &Conf) {
    let mut t = format!("compact={}\nicones={}\nstyle_bureau={}\n", c.compact as i32, c.icons as i32, c.desk);
    for (k, v) in KEYS.iter().zip(c.show) {
        t += &format!("{k}={}\n", v as i32);
    }
    for (k, v) in KEYS.iter().zip(c.skin) {
        t += &format!("peau_{k}={v}\n");
    }
    for (k, v) in KEYS.iter().zip(c.lock) {
        t += &format!("pin_{k}={}\n", v as i32);
    }
    for (k, v) in KEYS.iter().zip(c.size) {
        t += &format!("taille_{k}={}\n", v.round());
    }
    let _ = std::fs::write(path(), t);
}

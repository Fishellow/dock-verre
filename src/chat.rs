//! La discussion qui s'ouvre depuis la bulle : on écrit, on parle, on envoie des photos,
//! et Claude répond ou agit (avec l'abonnement). Les discussions sont gardées sur ce PC.

use crate::field::Field;
use crate::gfx::{color, rect, Gfx};
use crate::voice::{Ear, Mic};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap1, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE};

pub const WIDTH: f32 = 420.0;
pub const HEIGHT: f32 = 580.0;
/// numéros des zones cliquables
pub const CLOSE: usize = 1;
pub const NEW: usize = 2;
pub const SEND: usize = 3;
pub const MIC: usize = 4;
pub const LIST: usize = 5;
pub const ALLOW: usize = 6;
pub const DENY: usize = 7;
pub const ALWAYS: usize = 8;
/// ajouter une photo : la barre ouvre la fenêtre de choix
pub const ADD: usize = 9;
pub const STOP: usize = 10;
/// + rang de la photo à retirer, du message, de la discussion, de sa corbeille
pub const UNPHOTO: usize = 50;
pub const MESSAGE: usize = 100;
pub const PICK: usize = 100_000;
pub const TRASH: usize = 200_000;

const SIZE: f32 = 14.0;
const BUBBLE: f32 = 290.0;
const ROW: f32 = 40.0;
/// le bleu d'iMessage
const BLUE: (f32, f32, f32) = (0.04, 0.52, 1.0);
/// le clignotement du curseur
const BLINK: u128 = 530;

/// Le champ d'écriture à l'écran : la souris y devient un trait.
static BEAM: Mutex<(isize, [f32; 4])> = Mutex::new((0, [0.0; 4]));

pub fn over_text(window: isize, x: f32, y: f32) -> bool {
    let (w, [left, top, right, bottom]) = *BEAM.lock().unwrap();
    w == window && x >= left && x < right && y >= top && y < bottom
}

#[derive(Serialize, Deserialize, Default)]
pub struct Line {
    pub mine: bool,
    pub text: String,
    /// une petite ligne « Modifie chat.rs » : ce que Claude est en train de faire
    #[serde(default)]
    pub activity: bool,
    #[serde(default)]
    pub photo: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Talk {
    pub id: u64,
    pub lines: Vec<Line>,
    /// la conversation côté Claude Code, pour qu'il se souvienne de tout
    #[serde(default)]
    pub session: Option<String>,
    #[serde(skip)]
    pub waiting: bool,
}

impl Talk {
    fn title(&self) -> String {
        match self.lines.iter().find(|l| l.mine && !l.text.is_empty()) {
            Some(first) => {
                let text = first.text.replace('\n', " ");
                let short: String = text.chars().take(34).collect();
                if short.len() < text.len() { format!("{}…", short.trim_end()) } else { short }
            }
            None if self.lines.is_empty() => "Nouvelle discussion".into(),
            None => "Photo".into(),
        }
    }
}

/// Toutes les discussions ; il y en a toujours au moins une.
#[derive(Serialize, Deserialize)]
pub struct Store {
    pub talks: Vec<Talk>,
    pub current: usize,
    /// change à chaque modification : sert à savoir s'il faut redessiner
    #[serde(skip)]
    pub change: u64,
}

fn file() -> PathBuf {
    std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("discussions.json"))).unwrap_or_default()
}

pub static STORE: LazyLock<Mutex<Store>> = LazyLock::new(|| {
    let read = if cfg!(test) { None } else { std::fs::read_to_string(file()).ok().and_then(|s| serde_json::from_str::<Store>(&s).ok()) };
    Mutex::new(read.filter(|s| !s.talks.is_empty()).unwrap_or_else(|| Store { talks: vec![Talk { id: 1, ..Default::default() }], current: 0, change: 0 }))
});

/// Claude Code a donné le nom de la conversation.
pub fn session(id: u64, session: &str) {
    let mut store = STORE.lock().unwrap();
    store.with(id, |t| t.session = Some(session.to_string()));
}

/// Sans les signes de mise en forme, que la bulle afficherait tels quels.
fn plain(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(|l| l.trim_start_matches('#').trim_end()).collect();
    lines.join("\n").replace("**", "").replace('`', "").trim().to_string()
}

/// Claude a écrit quelque chose.
pub fn said(id: u64, text: &str) {
    STORE.lock().unwrap().with(id, |t| t.lines.push(Line { text: plain(text), ..Default::default() }));
}

/// Claude fait quelque chose.
pub fn did(id: u64, what: &str) {
    STORE.lock().unwrap().with(id, |t| t.lines.push(Line { text: what.to_string(), activity: true, ..Default::default() }));
}

/// Claude a fini ; `problem` : pourquoi il n'a pas pu.
pub fn done(id: u64, problem: Option<String>, resumed: bool) {
    STORE.lock().unwrap().with(id, |t| {
        t.waiting = false;
        if let Some(why) = problem {
            t.lines.push(Line { text: why, ..Default::default() });
            // L'ancienne conversation n'existe peut-être plus : la prochaine repart de zéro.
            if resumed {
                t.session = None;
            }
        }
    });
}

impl Store {
    pub fn talk(&mut self) -> &mut Talk {
        self.current = self.current.min(self.talks.len() - 1);
        &mut self.talks[self.current]
    }

    fn save(&mut self) {
        self.change += 1;
        if cfg!(test) {
            return;
        }
        if let Ok(s) = serde_json::to_string(self) {
            let _ = std::fs::write(file(), s);
        }
    }

    /// Change une discussion, même si une autre est à l'écran.
    fn with(&mut self, id: u64, change: impl FnOnce(&mut Talk)) {
        let Some(talk) = self.talks.iter_mut().find(|t| t.id == id) else { return };
        change(talk);
        self.save();
    }

    /// Une discussion vide devant les autres (on réutilise celle qui l'est déjà).
    fn new_talk(&mut self) {
        match self.talks.iter().position(|t| t.lines.is_empty()) {
            Some(i) => self.current = i,
            None => {
                let id = self.talks.iter().map(|t| t.id).max().unwrap_or(0) + 1;
                self.talks.insert(0, Talk { id, ..Default::default() });
                self.talks.truncate(30);
                self.current = 0;
            }
        }
        self.save();
    }

    /// Rend le numéro de la discussion effacée.
    fn remove(&mut self, i: usize) -> Option<u64> {
        if i >= self.talks.len() {
            return None;
        }
        let gone = self.talks.remove(i).id;
        if self.talks.is_empty() {
            self.current = 0;
            self.talks.push(Talk { id: gone + 1, ..Default::default() });
        } else if self.current > i {
            self.current -= 1;
        }
        self.current = self.current.min(self.talks.len() - 1);
        self.save();
        Some(gone)
    }

    /// Ajoute mon message ; rend (discussion, conversation à reprendre, texte pour Claude).
    fn ask(&mut self, text: &str, photos: &[PathBuf]) -> Option<(u64, Option<String>, String)> {
        let talk = self.talk();
        if talk.waiting {
            return None;
        }
        for photo in photos {
            talk.lines.push(Line { mine: true, photo: Some(photo.to_string_lossy().into_owned()), ..Default::default() });
        }
        if !text.is_empty() {
            talk.lines.push(Line { mine: true, text: text.to_string(), ..Default::default() });
        }
        talk.waiting = true;
        let mut sent = if text.is_empty() { "Regarde cette photo.".to_string() } else { text.to_string() };
        // Sans conversation à reprendre, on redonne les messages d'avant.
        if talk.session.is_none() {
            let before = &talk.lines[..talk.lines.len() - photos.len() - usize::from(!text.is_empty())];
            if before.iter().any(|l| !l.activity && !l.text.is_empty()) {
                sent = format!("Voici le début de notre discussion :\n{}\n\nMon nouveau message : {sent}", transcript(before));
            }
        }
        let asked = (talk.id, talk.session.clone(), sent);
        self.save();
        Some(asked)
    }
}

/// Les derniers messages, dans l'ordre.
fn transcript(lines: &[Line]) -> String {
    let said: Vec<&Line> = lines.iter().filter(|l| !l.activity && !l.text.is_empty()).collect();
    let from = said.len().saturating_sub(12);
    said[from..].iter().map(|l| format!("{} : {}", if l.mine { "Moi" } else { "Claude" }, l.text)).collect::<Vec<_>>().join("\n\n")
}

/// Ce qui est à l'écran : on ne redessine que si ça change.
#[derive(PartialEq)]
struct Stamp {
    text: String,
    caret: (usize, usize, bool),
    photos: usize,
    change: u64,
    scroll: (i32, i32),
    over: Option<usize>,
    copied: Option<usize>,
    listing: bool,
    doomed: Option<usize>,
    mic: Option<u32>,
    hearing: bool,
    note: String,
    ask: Option<String>,
}

#[derive(Default)]
pub struct Chat {
    pub field: Field,
    /// les photos prêtes à partir
    pub photos: Vec<PathBuf>,
    /// de combien on a fait défiler
    scroll: f32,
    copied: Option<usize>,
    /// la liste des discussions est ouverte
    listing: bool,
    /// corbeille cliquée une fois : la deuxième efface
    doomed: Option<usize>,
    ear: Option<Ear>,
    mic: Option<Mic>,
    /// le son est parti, on attend le texte
    hearing: bool,
    note: String,
    drawn: Option<Stamp>,
    // La saisie : où le texte est posé, et la sélection à la souris.
    text_at: (D2D_RECT_F, f32),
    text_up: f32,
    dragging: bool,
    clicked: Option<(Instant, usize)>,
    typed_at: Option<Instant>,
    // La demande d'accord.
    ask: Option<String>,
    asked_at: Option<Instant>,
    ask_scroll: f32,
    ask_at: (f32, f32),
    /// la fenêtre de choix des photos vient de se fermer
    pub picked: Option<Instant>,
    thumbs: HashMap<String, Option<ID2D1Bitmap1>>,
    // Les animations : ce qui est apparu quand.
    face: Option<ID2D1Bitmap1>,
    talk: u64,
    born: Vec<Option<Instant>>,
    switched: Option<Instant>,
    dots: Option<Instant>,
    opened: Option<Instant>,
    popped: Option<Instant>,
    shown_at: Option<Instant>,
    arrow: bool,
    /// le défilement affiché, qui rejoint `scroll`
    glide: f32,
    wave: Vec<u32>,
    busy: bool,
    /// les trois points sautent
    dotting: bool,
}

/// Ce qui n'est pas encore parti survit à la fermeture de la fenêtre.
static DRAFT: Mutex<(String, Vec<PathBuf>)> = Mutex::new((String::new(), Vec::new()));

impl Drop for Chat {
    fn drop(&mut self) {
        if let Ok(mut draft) = DRAFT.lock() {
            *draft = (std::mem::take(&mut self.field.text), std::mem::take(&mut self.photos));
        }
    }
}

impl Chat {
    pub fn open() -> Chat {
        let mut chat = Chat::default();
        let (text, photos) = std::mem::take(&mut *DRAFT.lock().unwrap());
        chat.field.set(text);
        chat.photos = photos;
        chat.typed_at = Some(Instant::now());
        chat
    }

    /// À chaque tour : ramasse ce que le micro a compris, et dit s'il faut redessiner.
    pub fn changed(&mut self, over: Option<usize>) -> bool {
        if self.mic.as_ref().is_some_and(Mic::finished) {
            self.mic = None;
            self.hearing = true;
        }
        if let Some(heard) = self.ear.as_ref().and_then(Ear::heard) {
            self.hearing = false;
            match heard {
                Ok(text) if !text.is_empty() => {
                    let written = self.field.text.trim().to_string();
                    self.field.set(if written.is_empty() { text } else { format!("{written} {text}") });
                    self.send();
                }
                Ok(_) => self.note = "Je n'ai rien entendu".into(),
                Err(why) => self.note = why,
            }
        }
        let (talk, change) = {
            let mut store = STORE.lock().unwrap();
            (store.talk().id, store.change)
        };
        let now = Stamp {
            text: self.field.text.clone(),
            caret: (self.field.cursor, self.field.anchor, self.caret_on()),
            photos: self.photos.len(),
            change,
            scroll: (self.scroll as i32, self.ask_scroll as i32),
            over,
            copied: self.copied,
            listing: self.listing,
            doomed: self.doomed,
            mic: self.mic.as_ref().map(Mic::level),
            hearing: self.hearing,
            note: self.note.clone(),
            ask: crate::agent::waiting(talk).map(|a| a.id),
        };
        let new = self.busy || self.dotting || self.drawn.as_ref() != Some(&now);
        self.drawn = Some(now);
        new
    }

    /// Le curseur est allumé ou éteint ; il reste allumé pendant qu'on tape.
    fn caret_on(&self) -> bool {
        self.typed_at.is_none_or(|t| (t.elapsed().as_millis() / BLINK) % 2 == 0)
    }

    /// Après une touche ou un clic dans le champ.
    fn awake(&mut self) {
        self.typed_at = Some(Instant::now());
        self.note.clear();
    }

    pub fn typed(&mut self, c: char, shift: bool) {
        self.awake();
        match c {
            '\r' if shift => self.field.insert("\n"),
            '\r' => self.send(),
            '\u{8}' => self.field.backspace(false),
            // Ctrl + Retour arrière
            '\u{7f}' => self.field.backspace(true),
            // Ctrl + A, C, X, V
            '\u{1}' => self.field.select_all(),
            '\u{3}' => self.copy(),
            '\u{18}' => {
                self.copy();
                self.field.insert("");
            }
            '\u{16}' => self.paste(),
            c if !c.is_control() => self.field.insert(c.encode_utf8(&mut [0; 4])),
            _ => {}
        }
    }

    /// Les flèches, début, fin, Suppr.
    pub unsafe fn key(&mut self, g: &Gfx, key: u16, shift: bool, ctrl: bool) {
        self.awake();
        match key {
            0x25 => self.field.left(shift, ctrl),
            0x27 => self.field.right(shift, ctrl),
            0x24 => self.field.move_to(0, shift),
            0x23 => self.field.move_to(self.field.text.len(), shift),
            0x2E => self.field.delete(ctrl),
            // Haut et bas : la ligne d'à côté.
            0x26 | 0x28 => {
                let width = self.text_at.1;
                if width > 0.0 {
                    let (x, y, tall) = g.spot(&self.field.text, width, SIZE, self.field.cursor);
                    let to = if key == 0x26 { y - tall / 2.0 } else { y + tall * 1.5 };
                    self.field.move_to(g.index_at(&self.field.text, width, SIZE, x, to.max(0.0)), shift);
                }
            }
            _ => {}
        }
    }

    fn copy(&self) {
        if !self.field.selected().is_empty() {
            unsafe { crate::claude::write_clipboard(&self.field.selected().replace('\n', "\r\n")) };
        }
    }

    /// Une photo copiée devient une pièce jointe ; sinon on colle le texte.
    fn paste(&mut self) {
        let photos = unsafe { crate::photos::from_clipboard() };
        if photos.is_empty() {
            let pasted = unsafe { crate::claude::read_clipboard() };
            self.field.insert(&pasted.replace("\r\n", "\n").replace('\t', " "));
        } else {
            self.add(photos);
        }
    }

    /// Des fichiers à joindre : les photos en miniature, le reste par son chemin.
    pub fn add(&mut self, files: Vec<PathBuf>) {
        self.listing = false;
        self.note.clear();
        for file in files {
            if !crate::photos::is_photo(&file) {
                self.field.insert(&format!("\"{}\" ", file.display()));
            } else if crate::photos::too_heavy(&file) {
                self.note = "Photo trop lourde (5 Mo au plus)".into();
            } else if self.photos.len() < 4 && !self.photos.contains(&file) {
                self.photos.push(file);
            }
        }
    }

    pub fn send(&mut self) {
        let text = self.field.text.trim().to_string();
        if text.is_empty() && self.photos.is_empty() {
            return;
        }
        let Some((id, session, sent)) = STORE.lock().unwrap().ask(&text, &self.photos) else { return };
        let photos = std::mem::take(&mut self.photos);
        self.field.clear();
        self.scroll = 0.0;
        self.listing = false;
        if !cfg!(test) {
            crate::agent::start(id, session, sent, photos);
        }
    }

    fn talk_to_mic(&mut self) {
        if let Some(mic) = &self.mic {
            mic.stop();
            return;
        }
        if self.hearing {
            return;
        }
        match crate::voice::python() {
            Some(python) => {
                if !self.ear.as_mut().is_some_and(Ear::alive) {
                    self.ear = Ear::start(&python);
                }
                match &self.ear {
                    Some(ear) => self.mic = Some(ear.listen()),
                    None => self.note = "La reconnaissance vocale ne démarre pas".into(),
                }
            }
            // Sans Whisper : la dictée de Windows.
            None => unsafe { crate::claude::dictation() },
        }
    }

    pub fn click(&mut self, id: usize) {
        self.note.clear();
        if id < TRASH {
            self.doomed = None;
        }
        let talk = STORE.lock().unwrap().talk().id;
        match id {
            SEND => self.send(),
            MIC => self.talk_to_mic(),
            // Un instant de sécurité : un clic qui tombe quand la carte apparaît n'autorise rien.
            ALLOW | ALWAYS | DENY => {
                if self.asked_at.is_some_and(|t| t.elapsed() > Duration::from_millis(600)) {
                    crate::agent::answer(talk, id != DENY, id == ALWAYS);
                    self.asked_at = None;
                    self.ask = None;
                }
            }
            STOP => {
                crate::agent::stop(talk);
                did(talk, "Arrêté");
                done(talk, None, false);
            }
            LIST => {
                self.listing = !self.listing;
                self.opened = Some(Instant::now());
                self.scroll = 0.0;
                self.glide = 0.0;
                if !self.listing {
                    self.switched = Some(Instant::now());
                }
            }
            NEW => {
                STORE.lock().unwrap().new_talk();
                self.listing = false;
                self.scroll = 0.0;
                self.copied = None;
            }
            id if id >= TRASH => {
                if self.doomed == Some(id - TRASH) {
                    let gone = STORE.lock().unwrap().remove(id - TRASH);
                    if let Some(gone) = gone {
                        crate::agent::stop(gone);
                    }
                    self.doomed = None;
                } else {
                    self.doomed = Some(id - TRASH);
                }
            }
            id if id >= PICK => {
                let mut store = STORE.lock().unwrap();
                store.current = id - PICK;
                store.save();
                self.listing = false;
                self.scroll = 0.0;
                self.copied = None;
            }
            id if id >= MESSAGE => {
                let text = STORE.lock().unwrap().talk().lines.get(id - MESSAGE).map(|l| l.text.replace('\n', "\r\n"));
                if text.is_some_and(|t| unsafe { crate::claude::write_clipboard(&t) }) {
                    self.copied = Some(id - MESSAGE);
                }
            }
            id if id >= UNPHOTO && id - UNPHOTO < self.photos.len() => {
                self.photos.remove(id - UNPHOTO);
            }
            _ => {}
        }
    }

    /// Le bouton de la souris s'enfonce : dans le texte, il pose le curseur.
    pub unsafe fn press(&mut self, g: &Gfx, x: f32, y: f32, shift: bool) {
        let (area, width) = self.text_at;
        if self.mic.is_some() || width <= 0.0 || x < area.left - 6.0 || x > area.right || y < area.top - 8.0 || y > area.bottom + 8.0 {
            return;
        }
        let at = g.index_at(&self.field.text, width, SIZE, x - area.left, y - area.top + self.text_up);
        let twice = self.clicked.is_some_and(|(t, i)| t.elapsed() < Duration::from_millis(400) && i == at);
        if twice {
            // Double clic : le mot.
            self.field.move_to(at, false);
            self.field.left(false, true);
            self.field.right(true, true);
        } else {
            self.field.move_to(at, shift);
            self.dragging = true;
        }
        self.clicked = Some((Instant::now(), at));
        self.awake();
    }

    pub unsafe fn drag(&mut self, g: &Gfx, x: f32, y: f32) {
        if self.dragging {
            let (area, width) = self.text_at;
            self.field.move_to(g.index_at(&self.field.text, width, SIZE, x - area.left, (y - area.top + self.text_up).max(0.0)), true);
            self.typed_at = Some(Instant::now());
        }
    }

    /// Vrai si le clic servait à sélectionner : rien d'autre à faire.
    pub fn release(&mut self) -> bool {
        std::mem::take(&mut self.dragging)
    }

    pub fn wheel(&mut self, y: f32, delta: i16) {
        if self.ask.is_some() && y >= self.ask_at.0 && y < self.ask_at.1 {
            self.ask_scroll = (self.ask_scroll - delta as f32 * 0.4).max(0.0);
            return;
        }
        // La liste descend quand on tourne vers le bas, la discussion remonte vers le haut.
        let way = if self.listing { -0.4 } else { 0.4 };
        self.scroll = (self.scroll + delta as f32 * way).max(0.0);
    }

    /// Quelque chose bouge encore : la barre dessine alors à chaque image de l'écran.
    /// Retient où est le champ dans cette fenêtre.
    pub fn beam(&self, window: isize) {
        let r = self.text_at.0;
        *BEAM.lock().unwrap() = (window, [r.left - 10.0, r.top - 9.0, r.right, r.bottom + 9.0]);
    }

    pub fn moving(&self) -> bool {
        self.busy
    }

    /// Repère ce qui vient d'arriver, pour le faire entrer en animation.
    fn follow(&mut self, store: &mut Store) {
        let (id, count, waiting) = {
            let t = store.talk();
            (t.id, t.lines.len(), t.waiting)
        };
        let now = Instant::now();
        if self.talk != id || count < self.born.len() {
            let first = self.talk == 0;
            self.talk = id;
            self.born = vec![None; count];
            // À l'ouverture, les derniers messages montent l'un après l'autre.
            if first {
                self.shown_at = Some(now);
                for (n, born) in self.born.iter_mut().skip(count.saturating_sub(8)).enumerate() {
                    *born = Some(now + Duration::from_millis(45 * n as u64));
                }
            }
            self.switched = (!first).then_some(now);
            self.scroll = 0.0;
            self.glide = 0.0;
        }
        while self.born.len() < count {
            self.born.push(Some(now));
        }
        self.dots = match (waiting, self.dots) {
            (false, _) => None,
            (true, None) => Some(now),
            (true, since) => since,
        };
    }

    unsafe fn thumb(&mut self, g: &Gfx, path: &str) -> Option<ID2D1Bitmap1> {
        self.thumbs.entry(path.to_string()).or_insert_with(|| g.thumbnail(path, 440, false)).clone()
    }

    pub unsafe fn draw(&mut self, g: &Gfx, over: Option<usize>, hits: &mut Vec<(D2D_RECT_F, usize)>) {
        let white = |a: f32| color(1.0, 1.0, 1.0, a);
        let blue = |a: f32| color(BLUE.0, BLUE.1, BLUE.2, a);
        let (w, h) = (WIDTH, HEIGHT);
        let mut store = STORE.lock().unwrap();
        self.follow(&mut store);
        let ask = crate::agent::waiting(store.talk().id);
        let mut busy = self.mic.is_some() || self.hearing;
        self.dotting = self.dots.is_some() && ask.is_none();

        // En haut : le visage de Claude, et la discussion choisie juste en dessous.
        if self.face.is_none() {
            self.face = g.disc("shell:AppsFolder\\Claude_pzs8sxrjxfjjc!Claude", 96);
        }
        let hello = since(self.shown_at, 0.45);
        busy |= hello < 1.0;
        let radius = 18.0 * (0.6 + 0.4 * spring(hello));
        let face = rect(w / 2.0 - radius, 28.0 - radius, radius * 2.0, radius * 2.0);
        match &self.face {
            Some(b) => g.image(b, face),
            None => {
                g.fill(face, radius, color(0.85, 0.47, 0.34, 1.0));
                g.text("C", face, 17.0, true, true, white(1.0));
            }
        }
        let title = store.talk().title();
        let wide = (g.paragraph_width(&title, 400.0, 12.5) + 40.0).clamp(56.0, w - 120.0);
        let pick = rect((w - wide) / 2.0, 50.0, wide, 24.0);
        if self.listing || over == Some(LIST) {
            g.fill(pick, 12.0, white(0.09));
        }
        g.text(&title, rect(pick.left + 4.0, 50.0, wide - 24.0, 24.0), 12.5, false, true, white(0.92));
        g.glyph(if self.listing { "\u{E70E}" } else { "\u{E70D}" }, rect(pick.right - 22.0, 50.0, 14.0, 24.0), 8.0, white(0.5));
        hits.push((pick, LIST));
        for (id, glyph, x, size) in [(NEW, "\u{E70F}", 14.0, 15.0), (CLOSE, "\u{E711}", w - 46.0, 11.0)] {
            let r = rect(x, 14.0, 32.0, 32.0);
            if over == Some(id) {
                g.fill(r, 16.0, white(0.1));
            }
            g.glyph(glyph, r, size, blue(1.0));
            hits.push((r, id));
        }
        g.fill(rect(0.0, 80.0, w, 1.0), 0.0, white(0.08));

        // En bas : « + » et le champ en gélule, qui grandit avec le texte et les photos.
        let left = 54.0;
        let room_for_text = w - 14.0 - left - 58.0;
        let text = self.field.text.clone();
        let typed = g.paragraph_height(if text.is_empty() { "M" } else { &text }, room_for_text, SIZE);
        let tall = typed.clamp(19.0, 114.0);
        let strip = if self.photos.is_empty() { 0.0 } else { 72.0 };
        let field = rect(left, h - tall - strip - 31.0, w - 14.0 - left, tall + strip + 19.0);
        g.stroke(field, 19.0, if self.mic.is_some() { blue(0.9) } else { white(0.17) }, 1.0);
        let plus = rect(12.0, field.bottom - 36.0, 34.0, 34.0);
        g.fill(plus, 17.0, white(if over == Some(ADD) { 0.18 } else { 0.09 }));
        g.glyph("\u{E710}", plus, 13.0, white(0.8));
        hits.push((plus, ADD));
        for (i, photo) in self.photos.clone().iter().enumerate() {
            let r = rect(field.left + 12.0 + i as f32 * 70.0, field.top + 10.0, 62.0, 62.0);
            g.fill(r, 10.0, white(0.08));
            if let Some(b) = self.thumb(g, &photo.to_string_lossy()) {
                g.image(&b, r);
            }
            let cross = rect(r.right - 15.0, r.top - 5.0, 20.0, 20.0);
            g.fill(cross, 10.0, color(0.25, 0.25, 0.28, 1.0));
            g.glyph("\u{E711}", cross, 8.0, white(0.95));
            hits.push((cross, UNPHOTO + i));
        }
        let inside = rect(field.left + 14.0, field.top + strip + 9.5, room_for_text + 4.0, tall);
        self.text_at = (inside, room_for_text);
        if let Some(mic) = &self.mic {
            // Les barres de la voix, comme un message audio.
            self.wave.push(mic.level());
            let extra = self.wave.len().saturating_sub(48);
            self.wave.drain(..extra);
            let middle = field.bottom - 19.0;
            for (i, level) in self.wave.iter().rev().enumerate() {
                let tall = 3.0 + *level as f32 * 3.0;
                let x = inside.right - 6.0 - i as f32 * 5.5;
                if x > inside.left {
                    g.fill(rect(x, middle - tall / 2.0, 3.0, tall), 1.5, blue(1.0 - i as f32 / 70.0));
                }
            }
        } else {
            self.wave.clear();
            // Le champ défile pour que le curseur reste visible.
            let (cx, cy, line) = g.spot(&text, room_for_text, SIZE, self.field.cursor);
            self.text_up = self.text_up.min(cy).max(cy + line - tall).clamp(0.0, (typed - tall).max(0.0));
            g.dc.PushAxisAlignedClip(&inside, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let (a, b) = self.field.range();
            if a != b {
                for r in g.spans(&text, room_for_text, SIZE, a, b) {
                    g.fill(rect(inside.left + r.left, inside.top + r.top - self.text_up, r.right - r.left, r.bottom - r.top), 3.0, blue(0.4));
                }
            }
            if text.is_empty() {
                let hint = if self.hearing { "J'écris ce que tu as dit…" } else if self.note.is_empty() { "Message" } else { &self.note };
                g.paragraph(hint, inside.left + 4.0, inside.top, room_for_text, SIZE, white(0.38));
            } else {
                g.paragraph(&text, inside.left, inside.top - self.text_up, room_for_text, SIZE, white(0.97));
            }
            if a == b && self.caret_on() && !self.hearing {
                g.fill(rect(inside.left + cx, inside.top + cy - self.text_up + 1.0, 2.0, line - 2.0), 1.0, blue(1.0));
            }
            g.dc.PopAxisAlignedClip();
        }
        // Un seul bouton à droite : le micro, la flèche dès qu'il y a de quoi envoyer, ou l'arrêt.
        let waiting = store.talk().waiting;
        let arrow = (!text.trim().is_empty() || !self.photos.is_empty()) && self.mic.is_none() && !waiting;
        if arrow != self.arrow {
            self.arrow = arrow;
            self.popped = Some(Instant::now());
        }
        let pop = since(self.popped, 0.22);
        busy |= pop < 1.0;
        let grow = 0.6 + 0.4 * spring(pop);
        let button = rect(field.right - 34.0, field.bottom - 34.0, 30.0, 30.0);
        let (cx, cy) = (button.left + 15.0, button.top + 15.0);
        let circle = |radius: f32| rect(cx - radius, cy - radius, radius * 2.0, radius * 2.0);
        if waiting && self.mic.is_none() {
            g.fill(circle(14.0), 14.0, white(if over == Some(STOP) { 0.95 } else { 0.8 }));
            g.fill(circle(5.0), 1.5, color(0.05, 0.05, 0.07, 1.0));
            hits.push((button, STOP));
        } else if arrow {
            g.fill(circle(14.0 * grow), 14.0 * grow, blue(1.0));
            g.glyph("\u{E74A}", button, 13.0 * grow, white(1.0));
            hits.push((button, SEND));
        } else {
            if let Some(mic) = &self.mic {
                let halo = 15.0 + mic.level() as f32 * 1.4;
                g.fill(circle(halo), halo, blue(0.22));
                g.fill(circle(14.0), 14.0, blue(1.0));
                g.fill(circle(5.0), 1.5, white(1.0));
            } else {
                if over == Some(MIC) {
                    g.fill(circle(14.0), 14.0, white(0.11));
                }
                g.glyph("\u{E720}", button, 14.0 * grow, white(if self.hearing { 0.3 } else { 0.6 }));
            }
            hits.push((button, MIC));
        }

        // La demande d'accord se pose au-dessus du champ.
        let mut floor = field.top - 8.0;
        match &ask {
            Some(ask) if !self.listing => {
                if self.ask.as_ref() != Some(&ask.id) {
                    self.ask = Some(ask.id.clone());
                    self.asked_at = Some(Instant::now());
                    self.ask_scroll = 0.0;
                }
                let t = since(self.asked_at, 0.35);
                busy |= t < 1.0;
                let full = g.paragraph_height(&ask.detail, w - 68.0, 12.0);
                let shown = full.clamp(18.0, 170.0);
                let tall = shown + 112.0;
                let top = floor - tall + (1.0 - spring(t)) * 30.0;
                let card = rect(12.0, top, w - 24.0, tall);
                g.fill(card, 18.0, color(0.13, 0.13, 0.15, 1.0));
                g.stroke(card, 18.0, color(1.0, 0.62, 0.04, 0.8), 1.0);
                g.text(&ask.title, rect(card.left + 14.0, top + 8.0, card.right - card.left - 28.0, 22.0), 13.5, true, false, white(0.98));
                let code = rect(card.left + 10.0, top + 34.0, card.right - card.left - 20.0, shown + 12.0);
                g.fill(code, 10.0, color(0.0, 0.0, 0.0, 0.5));
                self.ask_at = (code.top, code.bottom);
                self.ask_scroll = self.ask_scroll.min((full - shown).max(0.0));
                let clip = rect(code.left + 10.0, code.top + 6.0, w - 68.0, shown);
                g.dc.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                g.paragraph(&ask.detail, clip.left, clip.top - self.ask_scroll, w - 68.0, 12.0, white(0.88));
                g.dc.PopAxisAlignedClip();
                let half = (card.right - card.left - 30.0) / 2.0;
                let deny = rect(card.left + 10.0, code.bottom + 8.0, half, 30.0);
                let allow = rect(deny.right + 10.0, deny.top, half, 30.0);
                g.fill(deny, 15.0, white(if over == Some(DENY) { 0.2 } else { 0.11 }));
                g.text("Refuser", deny, 13.0, true, true, white(0.95));
                g.fill(allow, 15.0, blue(if over == Some(ALLOW) { 1.0 } else { 0.88 }));
                g.text("Autoriser", allow, 13.0, true, true, white(1.0));
                let all = rect(card.left + 10.0, deny.bottom + 3.0, card.right - card.left - 20.0, 20.0);
                let more = if full > shown { "Molette pour tout lire  ·  " } else { "" };
                g.text(&format!("{more}Tout autoriser pour cette demande"), all, 11.0, false, true, white(if over == Some(ALWAYS) { 0.95 } else { 0.5 }));
                hits.push((deny, DENY));
                hits.push((allow, ALLOW));
                hits.push((all, ALWAYS));
                floor = top - 6.0;
            }
            _ => self.ask = None,
        }

        // (x, y, largeur, hauteur) : la zone s'arrête au-dessus du champ.
        let area = rect(0.0, 82.0, w, floor - 82.0);
        if self.listing {
            busy |= self.draw_list(g, &mut store, area, over, hits);
            self.busy = busy;
            return;
        }
        // Les messages, le dernier en bas.
        let talk = store.talk();
        if talk.lines.is_empty() {
            g.text("Demande-moi ce que tu veux", rect(20.0, 222.0, w - 40.0, 28.0), 15.0, true, true, white(0.85));
            g.text("Écris, parle au micro ou envoie une photo.", rect(20.0, 250.0, w - 40.0, 22.0), 12.0, false, true, white(0.42));
            self.busy = busy;
            return;
        }
        struct Row {
            line: usize,
            mine: bool,
            text: String,
            photo: Option<ID2D1Bitmap1>,
            activity: bool,
            width: f32,
            height: f32,
            gap: f32,
            last: bool,
        }
        let count = talk.lines.len();
        let mut rows = Vec::with_capacity(count);
        for i in count.saturating_sub(80)..count {
            let line = &talk.lines[i];
            let next = talk.lines.get(i + 1);
            let last = next.map_or(line.mine || !talk.waiting, |n| n.mine != line.mine || n.activity);
            let mut row = Row { line: i, mine: line.mine, text: line.text.clone(), photo: None, activity: line.activity, width: 0.0, height: 0.0, gap: if last { 10.0 } else { 2.0 }, last };
            if line.activity {
                (row.height, row.gap) = (18.0, if next.is_some_and(|n| n.activity) { 0.0 } else { 8.0 });
            } else if let Some(path) = &line.photo {
                row.photo = self.thumb(g, path);
                let (mut bw, mut bh) = (200.0, 130.0);
                if let Some(b) = &row.photo {
                    let size = b.GetSize();
                    let k = (220.0 / size.width).min(220.0 / size.height);
                    (bw, bh) = (size.width * k, size.height * k);
                }
                (row.width, row.height, row.last, row.gap) = (bw, bh, false, 3.0);
            } else {
                row.height = g.paragraph_height(&line.text, BUBBLE - 26.0, SIZE) + 16.0;
                row.width = (g.paragraph_width(&line.text, BUBBLE - 26.0, SIZE) + 27.0).min(BUBBLE);
            }
            rows.push(row);
        }
        let extra = if talk.waiting { 60.0 } else { 0.0 };
        let total: f32 = rows.iter().map(|r| r.height + r.gap).sum::<f32>() + extra + 8.0;
        let room = (area.bottom - area.top).max(0.0);
        self.scroll = self.scroll.min((total - room).max(0.0));
        self.glide += (self.scroll - self.glide) * 0.3;
        if (self.scroll - self.glide).abs() < 0.5 {
            self.glide = self.scroll;
        }
        busy |= self.glide != self.scroll;
        let arrived = since(self.switched, 0.25);
        busy |= arrived < 1.0;
        // Un nouveau message pousse les autres en douceur au lieu de les faire sauter.
        let newest = since(self.born.last().copied().flatten(), 0.3);
        let push = rows.last().map_or(0.0, |r| (r.height + r.gap) * (1.0 - ease(newest)));
        let mut y = area.top + 4.0 + (room - total).min(0.0) + self.glide + (1.0 - ease(arrived)) * 24.0 + if total > room { push } else { 0.0 };
        g.dc.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        for row in &rows {
            let tall = row.height;
            if y + tall >= area.top && y <= area.bottom + 40.0 {
                let t = since(self.born.get(row.line).copied().flatten(), 0.38);
                busy |= t < 1.0;
                let (e, fade) = (spring(t), (t * 3.0).min(1.0) * ease(arrived));
                if row.activity {
                    let x = 20.0 - (1.0 - ease(t)) * 14.0;
                    g.glyph("\u{E945}", rect(x, y, 14.0, 18.0), 10.0, color(1.0, 0.62, 0.04, 0.9 * fade));
                    g.text(&row.text, rect(x + 20.0, y, w - 60.0, 18.0), 11.5, false, false, white(0.45 * fade));
                } else {
                    // La bulle grandit depuis son coin, avec un petit rebond.
                    let k = 0.7 + 0.3 * e;
                    let anchor = if row.mine { w - 18.0 } else { 18.0 };
                    let bottom = y + tall + (1.0 - e) * 14.0;
                    let (bw, bh) = (row.width * k, tall * k);
                    let r = if row.mine { rect(anchor - bw, bottom - bh, bw, bh) } else { rect(anchor, bottom - bh, bw, bh) };
                    if let Some(photo) = &row.photo {
                        g.rounded_image(photo, r, 16.0);
                    } else {
                        let fill = if row.mine { blue(fade) } else { color(0.157, 0.157, 0.173, fade) };
                        g.fill(r, 17.0_f32.min(bh / 2.0), fill);
                        if row.last {
                            g.tail(if row.mine { r.right } else { r.left }, r.bottom, row.mine, fill);
                        }
                        g.paragraph(&row.text, r.left + 13.0, r.top + 8.0 * k, BUBBLE - 26.0, SIZE, white(0.98 * fade));
                        if !row.mine {
                            let seen = rect(r.left, r.top.max(area.top), r.right - r.left, (r.bottom.min(area.bottom) - r.top.max(area.top)).max(0.0));
                            hits.push((seen, MESSAGE + row.line));
                            if over == Some(MESSAGE + row.line) || self.copied == Some(row.line) {
                                g.glyph(if self.copied == Some(row.line) { "\u{E73E}" } else { "\u{E8C8}" }, rect(r.right + 6.0, r.bottom - 26.0, 22.0, 22.0), 12.0, white(0.6));
                            }
                        }
                    }
                }
            }
            y += tall + row.gap;
        }
        // Claude travaille : trois points qui sautent l'un après l'autre.
        if let Some(start) = self.dots.filter(|_| ask.is_none()) {
            let seconds = start.elapsed().as_secs_f32();
            let e = spring((seconds / 0.38).min(1.0));
            let bubble = rect(18.0, y + 12.0 + (1.0 - e) * 14.0, 62.0 * (0.7 + 0.3 * e), 34.0);
            let alpha = (seconds * 6.0).min(1.0);
            let gray = color(0.157, 0.157, 0.173, alpha);
            g.fill(bubble, 17.0, gray);
            g.tail(bubble.left, bubble.bottom, false, gray);
            for n in 0..3 {
                let wave = (seconds * 7.0 - n as f32 * 0.9).sin().max(0.0);
                let x = bubble.left + 14.0 + n as f32 * 13.0;
                g.fill(rect(x, bubble.top + 13.5 - wave * 4.0, 8.0, 8.0), 4.0, white((0.35 + 0.5 * wave) * alpha));
            }
        }
        g.dc.PopAxisAlignedClip();
        self.busy = busy;
    }

    /// La liste des discussions ; rend vrai tant qu'elle s'ouvre.
    unsafe fn draw_list(&mut self, g: &Gfx, store: &mut Store, area: D2D_RECT_F, over: Option<usize>, hits: &mut Vec<(D2D_RECT_F, usize)>) -> bool {
        let white = |a: f32| color(1.0, 1.0, 1.0, a);
        let total = store.talks.len() as f32 * ROW;
        self.scroll = self.scroll.min((total - (area.bottom - area.top)).max(0.0));
        self.glide += (self.scroll - self.glide) * 0.3;
        if (self.scroll - self.glide).abs() < 0.5 {
            self.glide = self.scroll;
        }
        let mut moving = self.glide != self.scroll;
        g.dc.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        for (i, talk) in store.talks.iter().enumerate() {
            // Les lignes descendent l'une après l'autre.
            let t = self.opened.map_or(1.0, |at| ((at.elapsed().as_secs_f32() - i.min(8) as f32 * 0.025) / 0.22).clamp(0.0, 1.0));
            moving |= t < 1.0;
            let fade = ease(t);
            let y = area.top + 4.0 + i as f32 * ROW - self.glide - (1.0 - fade) * 12.0;
            if y + ROW < area.top || y > area.bottom {
                continue;
            }
            let row = rect(10.0, y + 2.0, WIDTH - 20.0, ROW - 4.0);
            let lit = over == Some(PICK + i) || over == Some(TRASH + i);
            if i == store.current {
                g.fill(row, 12.0, color(BLUE.0, BLUE.1, BLUE.2, fade));
            } else if lit {
                g.fill(row, 12.0, white(0.07 * fade));
            }
            g.text(&talk.title(), rect(row.left + 14.0, row.top, row.right - row.left - 118.0, ROW - 4.0), 13.0, false, false, white(0.96 * fade));
            // Les zones ne dépassent pas la liste : la saisie reste cliquable.
            let seen = |r: D2D_RECT_F| rect(r.left, r.top.max(area.top), r.right - r.left, (r.bottom.min(area.bottom) - r.top.max(area.top)).max(0.0));
            if self.doomed == Some(i) {
                let sure = rect(row.right - 92.0, row.top + 5.0, 86.0, 26.0);
                g.fill(sure, 13.0, color(1.0, 0.27, 0.23, 1.0));
                g.text("Effacer ?", sure, 12.0, true, true, white(1.0));
                hits.push((seen(sure), TRASH + i));
            } else {
                let trash = rect(row.right - 34.0, row.top + 4.0, 28.0, 28.0);
                if over == Some(TRASH + i) {
                    g.fill(trash, 14.0, white(0.16));
                }
                g.glyph("\u{E74D}", trash, 12.0, white(if i == store.current || lit { 0.85 * fade } else { 0.3 * fade }));
                hits.push((seen(trash), TRASH + i));
            }
            hits.push((seen(row), PICK + i));
        }
        g.dc.PopAxisAlignedClip();
        moving
    }
}

/// Avancement d'une animation de `long` secondes, de 0 à 1 (1 si rien n'a commencé).
fn since(at: Option<Instant>, long: f32) -> f32 {
    at.map_or(1.0, |a| (a.elapsed().as_secs_f32() / long).min(1.0))
}

fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

/// Arrive, dépasse un peu, revient.
fn spring(t: f32) -> f32 {
    let u = t - 1.0;
    1.0 + 2.6 * u * u * u + 1.6 * u * u
}

#[cfg(test)]
mod essais {
    use super::*;

    #[test]
    #[ignore]
    fn il_agit_apres_accord() {
        // Essai réel : Claude demande, on autorise, le fichier apparaît.
        let file = std::env::temp_dir().join("dock-verre-essai-agent.txt");
        let _ = std::fs::remove_file(&file);
        let photo = std::env::var_os("PHOTO").map(PathBuf::from);
        let id = STORE.lock().unwrap().talk().id;
        let ask = format!("Écris le mot « fait » dans le fichier {} avec l'outil Write, puis dis en une phrase ce que montre la photo jointe.", file.display());
        STORE.lock().unwrap().talk().waiting = true;
        crate::agent::start(id, None, ask, photo.into_iter().collect());
        let start = Instant::now();
        let mut asked = 0;
        while STORE.lock().unwrap().talk().waiting && start.elapsed() < Duration::from_secs(240) {
            if let Some(a) = crate::agent::waiting(id) {
                asked += 1;
                println!("DEMANDE {} | {}", a.title, a.detail.replace('\n', " / "));
                let ok = a.detail.contains("dock-verre-essai-agent.txt") && a.title.contains("fichier");
                crate::agent::answer(id, ok, false);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        for l in &STORE.lock().unwrap().talk().lines {
            println!("{} {}", if l.activity { "fait" } else { "dit " }, l.text);
        }
        println!("{:.1} s, {asked} demande(s)", start.elapsed().as_secs_f32());
        assert!(asked > 0 && std::fs::read_to_string(&file).is_ok_and(|s| s.contains("fait")));
        assert!(STORE.lock().unwrap().talk().session.is_some());
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn le_curseur_clignote_des_l_ouverture() {
        let mut chat = Chat::open();
        assert!(chat.changed(None));
        assert!(!chat.changed(None), "rien n'a bougé");
        std::thread::sleep(Duration::from_millis(BLINK as u64 + 40));
        assert!(chat.changed(None), "le curseur devait s'éteindre");
    }

    #[test]
    fn la_souris_en_trait_sur_le_champ_seulement() {
        let mut chat = Chat::default();
        chat.text_at = (rect(70.0, 540.0, 260.0, 19.0), 260.0);
        chat.beam(7);
        assert!(over_text(7, 80.0, 550.0));
        assert!(!over_text(7, 80.0, 300.0) && !over_text(8, 80.0, 550.0));
    }

    #[test]
    fn sans_signes_de_mise_en_forme() {
        assert_eq!(plain("## Titre\n**gras** et `main.rs` \n"), "Titre\ngras et main.rs");
    }

    #[test]
    fn la_discussion_redonnee() {
        let lines: Vec<Line> = (0..20).map(|i| Line { mine: i % 2 == 0, text: i.to_string(), ..Default::default() }).collect();
        let sent = transcript(&lines);
        assert!(sent.starts_with("Moi : 8\n\n") && sent.ends_with("Claude : 19"), "{sent}");
    }

    #[test]
    fn on_ecrit_et_on_efface() {
        let mut chat = Chat::default();
        "salut!".chars().for_each(|c| chat.typed(c, false));
        chat.typed('\u{8}', false);
        assert_eq!(chat.field.text, "salut");
        chat.typed('\u{1}', false);
        chat.typed('o', false);
        chat.typed('\r', true);
        assert_eq!(chat.field.text, "o\n");
    }

    #[test]
    fn plusieurs_discussions() {
        let mut store = Store { talks: vec![Talk { id: 1, ..Default::default() }], current: 0, change: 0 };
        let (first, session, sent) = store.ask("Bonjour", &[]).unwrap();
        assert_eq!((session, sent.as_str()), (None, "Bonjour"));
        store.new_talk();
        assert_eq!((store.talks.len(), store.current), (2, 0));
        // une deuxième « neuve » réutilise la vide
        store.new_talk();
        assert_eq!(store.talks.len(), 2);
        // la réponse en retard revient dans la bonne
        store.with(first, |t| {
            t.waiting = false;
            t.lines.push(Line { text: "Salut".into(), ..Default::default() });
        });
        assert!(store.talks[0].lines.is_empty());
        assert_eq!(store.talks[1].title(), "Bonjour");
        // sans conversation à reprendre, le début est redonné
        store.current = 1;
        let (_, _, again) = store.ask("Ça va ?", &[]).unwrap();
        assert!(again.contains("Claude : Salut") && again.ends_with("Ça va ?"), "{again}");
        store.remove(0);
        store.remove(0);
        assert_eq!((store.talks.len(), store.current), (1, 0));
        assert!(store.talks[0].lines.is_empty());
    }
}

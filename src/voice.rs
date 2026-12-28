//! Parler au lieu d'écrire : le micro est enregistré ici, puis Whisper (sur ce PC) le met en texte.
//! Rien ne tourne tant qu'on n'a pas cliqué sur le micro, et tout s'arrête avec la discussion.

use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Media::Audio::*;

const RATE: u32 = 16_000;
/// en dessous, c'est le bruit de la pièce
const SPEECH: u32 = 900;

const SCRIPT: &str = r#"
import struct, sys
import numpy, torch, whisper
gpu = torch.cuda.is_available()
model = whisper.load_model("large-v3-turbo", device="cuda" if gpu else "cpu")
while True:
    head = sys.stdin.buffer.read(4)
    if len(head) < 4:
        break
    raw = sys.stdin.buffer.read(struct.unpack("<I", head)[0])
    sound = numpy.frombuffer(raw, numpy.int16).astype(numpy.float32) / 32768
    text = model.transcribe(sound, language="fr", fp16=gpu, condition_on_previous_text=False)["text"]
    print(" ".join(text.split()), flush=True)
"#;

/// Le Python qui a Whisper : son chemin est écrit dans `voix.txt`, à côté de la barre.
pub fn python() -> Option<String> {
    let file = std::env::current_exe().ok()?.parent()?.join("voix.txt");
    let path = std::fs::read_to_string(file).ok()?.trim().trim_start_matches('\u{feff}').to_string();
    std::path::Path::new(&path).is_file().then_some(path)
}

pub type Heard = Result<String, String>;

/// Whisper, gardé chargé tant que la discussion est ouverte.
pub struct Ear {
    child: Child,
    sound: Sender<Vec<u8>>,
    answer: Sender<Heard>,
    heard: Receiver<Heard>,
}

impl Ear {
    pub fn start(python: &str) -> Option<Ear> {
        let mut child = Command::new(python)
            .args(["-I", "-X", "utf8", "-u", "-c", SCRIPT])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000)
            .spawn()
            .ok()?;
        let mut input = child.stdin.take()?;
        let mut output = BufReader::new(child.stdout.take()?);
        let (sound, to_read) = channel::<Vec<u8>>();
        let (answer, heard) = channel::<Heard>();
        let back = answer.clone();
        std::thread::spawn(move || {
            for raw in to_read {
                let sent = input.write_all(&(raw.len() as u32).to_le_bytes()).and_then(|_| input.write_all(&raw)).and_then(|_| input.flush());
                let mut line = String::new();
                let said = match sent.and_then(|_| output.read_line(&mut line)) {
                    Ok(n) if n > 0 => Ok(line.trim().to_string()),
                    _ => Err("La reconnaissance vocale s'est arrêtée".to_string()),
                };
                if back.send(said).is_err() {
                    break;
                }
            }
        });
        Some(Ear { child, sound, answer, heard })
    }

    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Le texte reconnu, s'il est arrivé.
    pub fn heard(&self) -> Option<Heard> {
        self.heard.try_recv().ok()
    }

    /// Envoie du son déjà enregistré (16 kHz, mono, 16 bits).
    pub fn feed(&self, raw: Vec<u8>) {
        let _ = self.sound.send(raw);
    }

    /// Commence à écouter le micro.
    pub fn listen(&self) -> Mic {
        let mic = Mic { stop: Arc::new(AtomicBool::new(false)), done: Arc::new(AtomicBool::new(false)), level: Arc::new(AtomicU32::new(0)) };
        let (stop, done, level) = (mic.stop.clone(), mic.done.clone(), mic.level.clone());
        let (sound, answer) = (self.sound.clone(), self.answer.clone());
        std::thread::spawn(move || {
            match unsafe { record(&stop, &level, Duration::from_secs(60)) } {
                Ok((raw, true)) => {
                    let _ = sound.send(raw);
                }
                Ok((_, false)) => {
                    let _ = answer.send(Err("Je n'ai rien entendu".into()));
                }
                Err(why) => {
                    let _ = answer.send(Err(why));
                }
            }
            done.store(true, Ordering::SeqCst);
        });
        mic
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// L'enregistrement en cours.
pub struct Mic {
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    level: Arc<AtomicU32>,
}

impl Mic {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn finished(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }

    /// Force du son, de 0 à 6, pour dessiner le micro qui respire.
    pub fn level(&self) -> u32 {
        (self.level.load(Ordering::SeqCst) / 1500).min(6)
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Enregistre jusqu'au clic, ou après un silence. Rend le son et dit si quelqu'un a parlé.
unsafe fn record(stop: &AtomicBool, level: &AtomicU32, longest: Duration) -> Result<(Vec<u8>, bool), String> {
    let format = WAVEFORMATEX { wFormatTag: 1, nChannels: 1, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 2, nBlockAlign: 2, wBitsPerSample: 16, cbSize: 0 };
    let mut mic = HWAVEIN::default();
    if waveInOpen(Some(&mut mic), WAVE_MAPPER, &format, 0, 0, CALLBACK_NULL) != 0 {
        return Err("Micro introuvable ou bloqué par Windows".into());
    }
    let size = std::mem::size_of::<WAVEHDR>() as u32;
    // huit morceaux de 100 ms qui tournent
    let mut blocks: Vec<Vec<u8>> = (0..8).map(|_| vec![0u8; (RATE / 5) as usize]).collect();
    let mut heads: Vec<WAVEHDR> = blocks
        .iter_mut()
        .map(|b| WAVEHDR { lpData: windows::core::PSTR(b.as_mut_ptr()), dwBufferLength: b.len() as u32, ..Default::default() })
        .collect();
    for head in heads.iter_mut() {
        waveInPrepareHeader(mic, head, size);
        waveInAddBuffer(mic, head, size);
    }
    waveInStart(mic);
    let (started, mut spoke, mut next) = (Instant::now(), None::<Instant>, 0);
    let mut all = Vec::new();
    while !stop.load(Ordering::SeqCst) && started.elapsed() < longest {
        std::thread::sleep(Duration::from_millis(20));
        // Windows écrit dans ces fiches pendant qu'on les lit : on en prend une copie à chaque fois.
        loop {
            let head = std::ptr::read_volatile(&heads[next]);
            if { head.dwFlags } & WHDR_DONE == 0 {
                break;
            }
            let got = &blocks[next][..head.dwBytesRecorded as usize];
            let peak = got.chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs() as u32).max().unwrap_or(0);
            level.store(peak, Ordering::SeqCst);
            if peak > SPEECH {
                spoke = Some(Instant::now());
            }
            all.extend_from_slice(got);
            waveInAddBuffer(mic, &mut heads[next], size);
            next = (next + 1) % heads.len();
        }
        // La phrase est finie : un silence après avoir parlé. Ou personne n'a parlé du tout.
        if spoke.is_some_and(|t| t.elapsed() > Duration::from_millis(1800)) || spoke.is_none() && started.elapsed() > Duration::from_secs(8) {
            break;
        }
    }
    waveInReset(mic);
    for head in heads.iter_mut() {
        waveInUnprepareHeader(mic, head, size);
    }
    waveInClose(mic);
    Ok((all, spoke.is_some()))
}

#[cfg(test)]
mod essais {
    use super::*;

    /// Ouvre le micro une seconde, ne garde rien : montre juste que du son arrive.
    #[test]
    #[ignore]
    fn le_micro_repond() {
        let (stop, level) = (AtomicBool::new(false), AtomicU32::new(0));
        let (raw, _) = unsafe { record(&stop, &level, Duration::from_secs(1)) }.expect("micro");
        println!("{} octets reçus", raw.len());
        assert!(raw.len() > RATE as usize);
    }

    /// VOIX_PYTHON : le Python ; VOIX_SON : un fichier WAV 16 kHz mono.
    #[test]
    #[ignore]
    fn vraie_voix() {
        let ear = Ear::start(&std::env::var("VOIX_PYTHON").unwrap()).expect("Python");
        let wav = std::fs::read(std::env::var("VOIX_SON").unwrap()).unwrap();
        let data = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
        let started = Instant::now();
        ear.feed(wav[data..].to_vec());
        let said = ear.heard.recv_timeout(Duration::from_secs(120)).expect("pas de réponse");
        println!("{:?} en {:?}", said, started.elapsed());
        assert!(said.is_ok());
        // La deuxième fois, Whisper est déjà chargé.
        let started = Instant::now();
        ear.feed(wav[data..].to_vec());
        let again = ear.heard.recv_timeout(Duration::from_secs(120)).expect("pas de réponse");
        println!("{:?} en {:?}", again, started.elapsed());
    }
}

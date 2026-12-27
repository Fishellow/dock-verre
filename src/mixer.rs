//! Le mélangeur de volume de la barre : volume général, un curseur par appli, choix de la sortie.
//! Rien ne tourne tant qu'il est fermé : le son de Windows n'est lu que pendant qu'on le regarde.
use crate::gfx::{color, rect, Gfx};
use std::ffi::c_void;
use std::time::Instant;
use windows::core::{Interface, IUnknown, GUID, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;

pub const WIDTH: f32 = 340.0;
const HEAD: f32 = 38.0;
const ROW: f32 = 52.0;
const OUT: f32 = 32.0;
const FOOT: f32 = 40.0;
const MAX_APPS: usize = 8;
const MAX_OUTPUTS: usize = 8;

/// Une appli qui fait (ou peut faire) du son : toutes ses sessions bougent ensemble.
struct App {
    key: String,
    name: String,
    volumes: Vec<ISimpleAudioVolume>,
    meters: Vec<IAudioMeterInformation>,
    icon: Option<ID2D1Bitmap1>,
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Mute(usize),
    Slide(usize),
    Output(usize),
    Settings,
}

pub struct Mixer {
    master: Option<IAudioEndpointVolume>,
    meter: Option<IAudioMeterInformation>,
    apps: Vec<App>,
    /// (identifiant, nom, sortie utilisée)
    outputs: Vec<(String, String, bool)>,
    hits: Vec<(D2D_RECT_F, Hit)>,
    drag: Option<usize>,
    over: Option<Hit>,
    read: Instant,
}

/// Position d'un curseur (0 à 1) d'après la souris.
fn level(x: f32, r: D2D_RECT_F) -> f32 {
    ((x - r.left) / (r.right - r.left)).clamp(0.0, 1.0)
}

fn inside(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

unsafe fn enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
}

unsafe fn take(p: PWSTR) -> String {
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as *const c_void));
    s
}

unsafe fn program(pid: u32) -> Option<String> {
    let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
    let _ = CloseHandle(process);
    ok.ok()?;
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

unsafe fn outputs() -> windows::core::Result<Vec<(String, String, bool)>> {
    let all = enumerator()?;
    let current = take(all.GetDefaultAudioEndpoint(eRender, eMultimedia)?.GetId()?);
    let list = all.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
    let mut out = Vec::new();
    for i in 0..list.GetCount()? {
        let device = list.Item(i)?;
        let id = take(device.GetId()?);
        let name = device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
        let used = id == current;
        out.push((id, name, used));
    }
    // la sortie utilisée d'abord, pour qu'elle soit toujours dans la liste
    out.sort_by_key(|o| !o.2);
    out.truncate(MAX_OUTPUTS);
    out.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(out)
}

/// Les sessions de son de la sortie utilisée : (clé, nom, volume, niveau).
unsafe fn sessions() -> windows::core::Result<Vec<(String, String, ISimpleAudioVolume, IAudioMeterInformation)>> {
    let device = enumerator()?.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
    let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
    let list = manager.GetSessionEnumerator()?;
    let mut out = Vec::new();
    for i in 0..list.GetCount()? {
        let Ok(control) = list.GetSession(i).and_then(|c| c.cast::<IAudioSessionControl2>()) else { continue };
        if control.GetState().is_ok_and(|s| s == AudioSessionStateExpired) {
            continue;
        }
        let (key, name) = if control.IsSystemSoundsSession() == HRESULT(0) {
            (String::new(), "Sons de Windows".to_string())
        } else {
            let Some(path) = control.GetProcessId().ok().and_then(|pid| program(pid)) else { continue };
            let name = crate::friendly(&path).unwrap_or_else(|| {
                std::path::Path::new(&path).file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned())
            });
            (path, name)
        };
        let (Ok(volume), Ok(meter)) = (control.cast(), control.cast()) else { continue };
        out.push((key, name, volume, meter));
    }
    Ok(out)
}

/// Change la sortie par défaut. Windows ne l'ouvre pas officiellement : c'est l'interface
/// « IPolicyConfig » qu'emploient EarTrumpet et les autres, appelée à la main.
unsafe fn choose(id: &str) -> windows::core::Result<()> {
    const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    type SetDefault = unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT;
    type Release = unsafe extern "system" fn(*mut c_void) -> u32;
    let object: IUnknown = CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL)?;
    let mut policy = std::ptr::null_mut();
    object.query(&IPOLICY_CONFIG, &mut policy).ok()?;
    let table = *(policy as *const *const *const c_void);
    // 3 méthodes communes, puis SetDefaultEndpoint est la 11e
    let set: SetDefault = std::mem::transmute(*table.add(13));
    let release: Release = std::mem::transmute(*table.add(2));
    let wide = crate::gfx::wide(id);
    let mut result = Ok(());
    // jeux et système, puis multimédia ; la sortie des appels (Discord…) ne bouge pas
    for role in 0..2 {
        result = result.and(set(policy, PCWSTR(wide.as_ptr()), role).ok());
    }
    release(policy);
    result
}

impl Mixer {
    pub unsafe fn new() -> Mixer {
        let mut mixer = Mixer { master: None, meter: None, apps: Vec::new(), outputs: Vec::new(), hits: Vec::new(), drag: None, over: None, read: Instant::now() };
        mixer.refresh();
        mixer
    }

    /// Relit les applis et les sorties. Vrai si le nombre de lignes a changé.
    pub unsafe fn refresh(&mut self) -> bool {
        self.read = Instant::now();
        let before = (self.apps.len(), self.outputs.len());
        let device = enumerator().and_then(|e| e.GetDefaultAudioEndpoint(eRender, eMultimedia)).ok();
        self.master = device.as_ref().and_then(|d| d.Activate(CLSCTX_ALL, None).ok());
        self.meter = device.as_ref().and_then(|d| d.Activate(CLSCTX_ALL, None).ok());
        self.outputs = outputs().unwrap_or_default();
        let mut old: Vec<App> = std::mem::take(&mut self.apps);
        for (key, name, volume, meter) in sessions().unwrap_or_default() {
            if let Some(a) = self.apps.iter_mut().find(|a| a.key == key) {
                a.volumes.push(volume);
                a.meters.push(meter);
                continue;
            }
            let icon = old.iter_mut().find(|a| a.key == key).and_then(|a| a.icon.take());
            self.apps.push(App { key, name, volumes: vec![volume], meters: vec![meter], icon });
        }
        self.apps.sort_by_key(|a| (a.key.is_empty(), a.name.to_lowercase()));
        self.apps.truncate(MAX_APPS);
        before != (self.apps.len(), self.outputs.len())
    }

    pub fn height(&self) -> f32 {
        HEAD + ROW * (1 + self.apps.len()) as f32 + 30.0 + OUT * self.outputs.len() as f32 + FOOT
    }

    /// Ligne 0 : volume général. Les suivantes : les applis.
    unsafe fn get(&self, row: usize) -> (f32, bool) {
        if row == 0 {
            let Some(m) = &self.master else { return (0.0, true) };
            (m.GetMasterVolumeLevelScalar().unwrap_or(0.0), m.GetMute().is_ok_and(|b| b.as_bool()))
        } else {
            let Some(v) = self.apps.get(row - 1).and_then(|a| a.volumes.first()) else { return (0.0, true) };
            (v.GetMasterVolume().unwrap_or(0.0), v.GetMute().is_ok_and(|b| b.as_bool()))
        }
    }

    unsafe fn set(&self, row: usize, value: f32) {
        let value = value.clamp(0.0, 1.0);
        if row == 0 {
            if let Some(m) = &self.master {
                let _ = m.SetMasterVolumeLevelScalar(value, std::ptr::null());
                let _ = m.SetMute(false, std::ptr::null());
            }
        } else if let Some(a) = self.apps.get(row - 1) {
            for v in &a.volumes {
                let _ = v.SetMasterVolume(value, std::ptr::null());
                let _ = v.SetMute(false, std::ptr::null());
            }
        }
    }

    unsafe fn toggle_mute(&self, row: usize) {
        let muted = !self.get(row).1;
        if row == 0 {
            if let Some(m) = &self.master {
                let _ = m.SetMute(muted, std::ptr::null());
            }
        } else if let Some(a) = self.apps.get(row - 1) {
            for v in &a.volumes {
                let _ = v.SetMute(muted, std::ptr::null());
            }
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<(D2D_RECT_F, Hit)> {
        self.hits.iter().find(|(r, _)| inside(*r, x, y)).copied()
    }

    pub unsafe fn down(&mut self, x: f32, y: f32) {
        if let Some((r, Hit::Slide(row))) = self.hit(x, y) {
            self.drag = Some(row);
            self.set(row, level(x, r));
        }
    }

    pub unsafe fn moved(&mut self, x: f32, y: f32) {
        self.over = self.hit(x, y).map(|h| h.1);
        if let Some(row) = self.drag {
            if let Some((r, _)) = self.hits.iter().find(|h| h.1 == Hit::Slide(row)) {
                self.set(row, level(x, *r));
            }
        }
    }

    /// Bouton relâché. Vrai quand le mélangeur doit se fermer.
    pub unsafe fn up(&mut self, x: f32, y: f32) -> bool {
        if self.drag.take().is_some() {
            return false;
        }
        match self.hit(x, y).map(|h| h.1) {
            Some(Hit::Mute(row)) => self.toggle_mute(row),
            Some(Hit::Output(i)) => {
                if let Some(o) = self.outputs.get(i) {
                    let _ = choose(&o.0);
                    // lecture au prochain dessin
                    self.read = Instant::now() - std::time::Duration::from_secs(1);
                }
            }
            Some(Hit::Settings) => {
                crate::open("ms-settings:apps-volume");
                return true;
            }
            _ => {}
        }
        false
    }

    /// Molette sur une ligne : 2 % par cran.
    pub unsafe fn wheel(&mut self, y: f32, delta: i16) {
        let row = ((y - HEAD) / ROW).floor();
        if row >= 0.0 && (row as usize) <= self.apps.len() {
            let row = row as usize;
            self.set(row, self.get(row).0 + if delta > 0 { 0.02 } else { -0.02 });
        }
    }

    /// Faut-il relire les applis (deux fois par seconde) ?
    pub fn stale(&self) -> bool {
        self.drag.is_none() && self.read.elapsed().as_millis() > 500
    }

    pub unsafe fn draw(&mut self, g: &Gfx) {
        for a in &mut self.apps {
            if a.icon.is_none() && !a.key.is_empty() {
                a.icon = g.thumbnail(&a.key, 64, true);
            }
        }
        let white = |a: f32| color(1.0, 1.0, 1.0, a);
        let blue = |a: f32| color(0.36, 0.72, 1.0, a);
        let mut hits = Vec::new();
        g.text("Volume", rect(16.0, 8.0, 200.0, 24.0), 13.0, true, false, white(0.95));

        for row in 0..=self.apps.len() {
            let top = HEAD + row as f32 * ROW;
            let (value, muted) = self.get(row);
            let (name, meters): (&str, &[IAudioMeterInformation]) = match row.checked_sub(1) {
                None => ("Volume général", self.meter.as_slice()),
                Some(i) => (self.apps[i].name.as_str(), &self.apps[i].meters),
            };
            let icon = rect(8.0, top + 8.0, 36.0, 36.0);
            if self.over == Some(Hit::Mute(row)) {
                g.fill(icon, 9.0, white(0.13));
            }
            match row.checked_sub(1).and_then(|i| self.apps[i].icon.as_ref()) {
                Some(b) => {
                    g.image(b, rect(14.0, top + 14.0, 24.0, 24.0));
                    if muted {
                        g.fill(icon, 9.0, color(0.07, 0.08, 0.11, 0.65));
                        g.glyph("\u{E74F}", icon, 15.0, white(0.95));
                    }
                }
                None => g.glyph(if muted { "\u{E74F}" } else { "\u{E767}" }, icon, 17.0, white(0.92)),
            }
            hits.push((icon, Hit::Mute(row)));
            let short: String = name.chars().take(34).collect();
            g.text(&short, rect(52.0, top + 5.0, WIDTH - 110.0, 20.0), 12.0, false, false, white(if muted { 0.5 } else { 0.92 }));

            let zone = rect(52.0, top + 24.0, WIDTH - 108.0, 22.0);
            let mid = zone.top + 11.0;
            let width = zone.right - zone.left;
            g.fill(rect(zone.left, mid - 2.0, width, 4.0), 2.0, white(0.16));
            g.fill(rect(zone.left, mid - 2.0, width * value, 4.0), 2.0, if muted { white(0.35) } else { blue(0.55) });
            // le niveau du son qui sort en ce moment
            let peak = meters.iter().filter_map(|m| m.GetPeakValue().ok()).fold(0.0f32, f32::max);
            if !muted && peak > 0.001 {
                g.fill(rect(zone.left, mid - 2.0, width * value * peak.min(1.0), 4.0), 2.0, blue(1.0));
            }
            let knob = zone.left + width * value;
            let big = if self.drag == Some(row) || self.over == Some(Hit::Slide(row)) { 7.0 } else { 6.0 };
            g.fill(rect(knob - big, mid - big, 2.0 * big, 2.0 * big), big, white(0.97));
            hits.push((zone, Hit::Slide(row)));
            g.text(&format!("{}", (value * 100.0).round()), rect(WIDTH - 50.0, top + 24.0, 38.0, 22.0), 12.0, false, true, white(0.85));
        }

        let mut top = HEAD + ROW * (1 + self.apps.len()) as f32;
        g.line(16.0, top + 4.0, WIDTH - 16.0, top + 4.0, white(0.14), 1.0);
        g.text("Sortie", rect(16.0, top + 8.0, 200.0, 20.0), 11.0, true, false, white(0.6));
        top += 30.0;
        for (i, (_, name, used)) in self.outputs.iter().enumerate() {
            let r = rect(8.0, top, WIDTH - 16.0, OUT - 2.0);
            if self.over == Some(Hit::Output(i)) {
                g.fill(r, 8.0, white(0.13));
            }
            if *used {
                g.glyph("\u{E73E}", rect(14.0, top, 24.0, OUT - 2.0), 12.0, blue(1.0));
            }
            let short: String = name.chars().take(40).collect();
            g.text(&short, rect(44.0, top, WIDTH - 60.0, OUT - 2.0), 12.0, false, false, white(if *used { 0.97 } else { 0.7 }));
            hits.push((r, Hit::Output(i)));
            top += OUT;
        }

        g.line(16.0, top + 4.0, WIDTH - 16.0, top + 4.0, white(0.14), 1.0);
        let r = rect(8.0, top + 8.0, WIDTH - 16.0, 28.0);
        if self.over == Some(Hit::Settings) {
            g.fill(r, 8.0, white(0.13));
        }
        g.glyph("\u{E713}", rect(14.0, r.top, 24.0, 28.0), 12.0, white(0.8));
        g.text("Paramètres du son", rect(44.0, r.top, 240.0, 28.0), 12.0, false, false, white(0.85));
        hits.push((r, Hit::Settings));
        self.hits = hits;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_curseur_reste_entre_zero_et_un() {
        let r = rect(50.0, 0.0, 200.0, 20.0);
        assert_eq!(level(0.0, r), 0.0);
        assert_eq!(level(150.0, r), 0.5);
        assert_eq!(level(999.0, r), 1.0);
    }

    /// Lit le vrai son de ce PC, sans rien changer : `cargo test -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn lit_le_son_de_ce_pc() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let o = outputs().unwrap();
            for (_, name, used) in &o {
                println!("sortie {name} (utilisée : {used})");
            }
            for (_, name, v, _) in sessions().unwrap() {
                println!("appli {name} : {:.0} %", v.GetMasterVolume().unwrap() * 100.0);
            }
            assert!(o.iter().any(|x| x.2));

            // Écrit pour de vrai puis remet : le curseur, le muet et le choix de la sortie.
            let mixer = Mixer::new();
            let row = mixer.apps.iter().position(|a| a.key.is_empty()).expect("Sons de Windows") + 1;
            let (value, muted) = mixer.get(row);
            mixer.set(row, 0.42);
            assert!((mixer.get(row).0 - 0.42).abs() < 0.01);
            mixer.toggle_mute(row);
            assert!(mixer.get(row).1);
            mixer.set(row, value);
            if muted {
                mixer.toggle_mute(row);
            }
            assert!((mixer.get(row).0 - value).abs() < 0.01 && mixer.get(row).1 == muted);
            // on « choisit » la sortie déjà utilisée : rien ne change, mais l'appel doit passer
            let used = &o.iter().find(|x| x.2).unwrap().0;
            let system = take(enumerator().unwrap().GetDefaultAudioEndpoint(eRender, eConsole).unwrap().GetId().unwrap());
            if system == *used {
                choose(used).unwrap();
                println!("choix de la sortie : OK");
            }
        }
    }
}

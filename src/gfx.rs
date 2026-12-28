//! Rendu : capture de l'écran derrière le dock, plaques de verre (glass.rs), icônes et texte.
use crate::glass::{Glass, Look, Plate};
use windows::core::{Interface, Result, PCWSTR};
use windows::Win32::Foundation::{HMODULE, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Shell::*;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

fn rounded(r: D2D_RECT_F, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }
}

pub fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

/// Une plaque de verre.
pub struct Pane {
    pub r: D2D_RECT_F,
    pub radius: f32,
}

/// L'écran et ses mesures. Après une veille, Windows peut avoir oublié l'ancien numéro d'écran :
/// on prend alors celui qui est sous `near`, sinon tout serait mesuré à zéro.
pub unsafe fn screen(monitor: HMONITOR, near: POINT) -> (HMONITOR, MONITORINFO) {
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if GetMonitorInfoW(monitor, &mut info).as_bool() {
        return (monitor, info);
    }
    let monitor = MonitorFromPoint(near, MONITOR_DEFAULTTONEAREST);
    let _ = GetMonitorInfoW(monitor, &mut info);
    (monitor, info)
}

/// Garde `v` entre deux bords ; s'il n'y a pas la place, le premier bord gagne (`clamp`, lui, plante).
pub fn inside(v: i32, first: i32, last: i32) -> i32 {
    v.min(last).max(first)
}

pub struct Gfx {
    d3d: ID3D11Device,
    ctx: ID3D11DeviceContext,
    output: IDXGIOutput1,
    dup: Option<IDXGIOutputDuplication>,
    origin: (i32, i32),
    swap: IDXGISwapChain1,
    _comp: IDCompositionDevice,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
    glass: Glass,
    target: ID3D11RenderTargetView,
    pub look: Look,
    pub dc: ID2D1DeviceContext,
    dwrite: IDWriteFactory,
    bg_tex: ID3D11Texture2D,
    bg: ID2D1Bitmap1,
    brush: ID2D1SolidColorBrush,
    pub scale: f32,
    pub px: (u32, u32),
}

/// Rend à Windows la mémoire dont le programme ne se sert pas en ce moment.
pub fn release_memory() {
    unsafe {
        let me = windows::Win32::System::Threading::GetCurrentProcess();
        let _ = windows::Win32::System::Threading::SetProcessWorkingSetSize(me, usize::MAX, usize::MAX);
    }
}

impl Gfx {
    /// `window` : rectangle de la fenêtre en pixels, `origin` : coin haut-gauche de l'écran.
    pub unsafe fn new(hwnd: HWND, window: RECT, monitor: HMONITOR, origin: (i32, i32), scale: f32) -> Result<Gfx> {
        let (w, h) = ((window.right - window.left) as u32, (window.bottom - window.top) as u32);
        let dxgi: IDXGIFactory2 = CreateDXGIFactory1()?;
        // La capture exige la carte graphique à laquelle l'écran est branché.
        let mut found = None;
        let mut i = 0;
        while let Ok(adapter) = dxgi.EnumAdapters1(i) {
            let mut j = 0;
            while let Ok(out) = adapter.EnumOutputs(j) {
                if out.GetDesc()?.Monitor == monitor {
                    found = Some((adapter.clone(), out.cast::<IDXGIOutput1>()?));
                }
                j += 1;
            }
            i += 1;
        }
        let (adapter, output) = found.ok_or_else(windows::core::Error::from_win32)?;
        let mut d3d = None;
        let mut ctx = None;
        D3D11CreateDevice(
            &adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None, D3D11_SDK_VERSION, Some(&mut d3d), None, Some(&mut ctx),
        )?;
        let (d3d, ctx) = (d3d.unwrap(), ctx.unwrap());
        let dxdev: IDXGIDevice = d3d.cast()?;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w, Height: h, Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT, BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            ..Default::default()
        };
        let swap = dxgi.CreateSwapChainForComposition(&d3d, &desc, None)?;
        let comp: IDCompositionDevice = DCompositionCreateDevice(&dxdev)?;
        let target = comp.CreateTargetForHwnd(hwnd, true)?;
        let visual = comp.CreateVisual()?;
        visual.SetContent(&swap)?;
        target.SetRoot(&visual)?;
        comp.Commit()?;

        let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let d2dev = factory.CreateDevice(&dxdev)?;
        let dc = d2dev.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
        dc.SetDpi(96.0 * scale, 96.0 * scale);
        let surface: IDXGISurface = swap.GetBuffer(0)?;
        let props = bitmap_props(scale, D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_ALPHA_MODE_PREMULTIPLIED);
        let tgt = dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
        dc.SetTarget(&tgt);
        dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

        let tex_desc = D3D11_TEXTURE2D_DESC {
            Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32, ..Default::default()
        };
        let mut bg_tex = None;
        d3d.CreateTexture2D(&tex_desc, None, Some(&mut bg_tex))?;
        let bg_tex: ID3D11Texture2D = bg_tex.unwrap();
        let bg_surface: IDXGISurface = bg_tex.cast()?;
        let bg_props = bitmap_props(scale, D2D1_BITMAP_OPTIONS_NONE, D2D1_ALPHA_MODE_IGNORE);
        let bg = dc.CreateBitmapFromDxgiSurface(&bg_surface, Some(&bg_props))?;

        let brush = dc.CreateSolidColorBrush(&color(1.0, 1.0, 1.0, 1.0), None)?;
        let glass = Glass::new(&d3d, &ctx, w, h)?;
        let back: ID3D11Texture2D = swap.GetBuffer(0)?;
        let mut rtv = None;
        d3d.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
        let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let mut g = Gfx {
            d3d, ctx, output, dup: None, origin: (window.left - origin.0, window.top - origin.1), swap,
            _comp: comp, _target: target, _visual: visual, glass, target: rtv.unwrap(), look: Look::from_settings(""), dc, dwrite, bg_tex, bg, brush,
            scale, px: (w, h),
        };
        g.open_capture();
        Ok(g)
    }

    pub unsafe fn open_capture(&mut self) {
        if self.dup.is_none() {
            self.dup = self.output.DuplicateOutput(&self.d3d).ok();
        }
    }

    /// Vide les réserves de la carte graphique (elles se refont au prochain dessin).
    pub fn trim(&self) {
        unsafe {
            if let (Ok(device), Ok(dxgi)) = (self.dc.GetDevice(), self.d3d.cast::<IDXGIDevice3>()) {
                if let Ok(device) = device.cast::<ID2D1Device>() {
                    device.ClearResources(0);
                }
                self.ctx.ClearState();
                self.ctx.Flush();
                dxgi.Trim();
            }
        }
    }

    pub fn close_capture(&mut self) {
        self.dup = None;
    }

    /// Copie ce qu'il y a derrière la fenêtre. Vrai si cette zone a changé.
    /// La fenêtre a été déplacée : coin haut-gauche par rapport à son écran.
    pub fn moved(&mut self, x: i32, y: i32) {
        self.origin = (x, y);
    }

    pub unsafe fn grab(&mut self) -> bool {
        self.open_capture();
        let Some(dup) = self.dup.clone() else { return false };
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut res = None;
        match dup.AcquireNextFrame(0, &mut info, &mut res) {
            Ok(()) => {}
            Err(e) => {
                if e.code() == DXGI_ERROR_ACCESS_LOST {
                    self.dup = None;
                }
                return false;
            }
        }
        let mut changed = false;
        if info.LastPresentTime != 0 && self.touches(&dup, &info) {
            if let Some(tex) = res.and_then(|r| r.cast::<ID3D11Texture2D>().ok()) {
                let (x, y) = (self.origin.0.max(0) as u32, self.origin.1.max(0) as u32);
                let src = D3D11_BOX { left: x, top: y, front: 0, right: x + self.px.0, bottom: y + self.px.1, back: 1 };
                self.ctx.CopySubresourceRegion(&self.bg_tex, 0, 0, 0, 0, &tex, 0, Some(&src));
                changed = true;
            }
        }
        let _ = dup.ReleaseFrame();
        if changed {
            self.glass.update(&self.bg_tex);
        }
        changed
    }

    unsafe fn touches(&self, dup: &IDXGIOutputDuplication, info: &DXGI_OUTDUPL_FRAME_INFO) -> bool {
        let n = info.TotalMetadataBufferSize as usize / std::mem::size_of::<RECT>();
        if n == 0 {
            return true;
        }
        let mut rects = vec![RECT::default(); n + 1];
        let mut used = 0u32;
        let bytes = (rects.len() * std::mem::size_of::<RECT>()) as u32;
        if dup.GetFrameMoveRects(bytes, rects.as_mut_ptr() as *mut _, &mut used).is_err() || used > 0 {
            return true;
        }
        if dup.GetFrameDirtyRects(bytes, rects.as_mut_ptr(), &mut used).is_err() {
            return true;
        }
        let (l, t) = (self.origin.0, self.origin.1);
        let (r, b) = (l + self.px.0 as i32, t + self.px.1 as i32);
        rects[..used as usize / std::mem::size_of::<RECT>()]
            .iter()
            .any(|d| d.left < r && d.right > l && d.top < b && d.bottom > t)
    }

    /// Dessine le verre, puis ouvre le dessin des icônes et du texte par-dessus.
    pub unsafe fn begin(&self, panes: &[(&Pane, f32)], raw: bool) {
        let plates: Vec<Plate> = panes
            .iter()
            .map(|(p, alpha)| Plate { x: p.r.left, y: p.r.top, w: p.r.right - p.r.left, h: p.r.bottom - p.r.top, radius: p.radius, alpha: *alpha })
            .collect();
        self.glass.draw(&self.target, self.scale, &self.look, &plates, raw);
        self.dc.BeginDraw();
    }

    pub unsafe fn end(&self) {
        let _ = self.dc.EndDraw(None, None);
        let _ = self.swap.Present(1, DXGI_PRESENT(0));
    }

    pub unsafe fn fill(&self, r: D2D_RECT_F, radius: f32, c: D2D1_COLOR_F) {
        self.brush.SetColor(&c);
        self.dc.FillRoundedRectangle(&rounded(r, radius), &self.brush);
    }

    pub unsafe fn stroke(&self, r: D2D_RECT_F, radius: f32, c: D2D1_COLOR_F, width: f32) {
        self.brush.SetColor(&c);
        self.dc.DrawRoundedRectangle(&rounded(r, radius), &self.brush, width, None);
    }

    pub unsafe fn line(&self, x1: f32, y1: f32, x2: f32, y2: f32, c: D2D1_COLOR_F, width: f32) {
        self.brush.SetColor(&c);
        self.dc.DrawLine(D2D_POINT_2F { x: x1, y: y1 }, D2D_POINT_2F { x: x2, y: y2 }, &self.brush, width, None);
    }

    pub unsafe fn text(&self, s: &str, r: D2D_RECT_F, size: f32, bold: bool, center: bool, c: D2D1_COLOR_F) {
        let Ok(f) = self.dwrite.CreateTextFormat(
            PCWSTR(wide("Segoe UI Variable Text").as_ptr()), None,
            if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL },
            DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size,
            PCWSTR(wide("fr-FR").as_ptr()),
        ) else { return };
        let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        if center {
            let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        }
        self.brush.SetColor(&c);
        let t: Vec<u16> = s.encode_utf16().collect();
        self.dc.DrawText(&t, &f, &r, &self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
    }

    unsafe fn layout(&self, s: &str, width: f32, size: f32) -> Option<IDWriteTextLayout> {
        let f = self
            .dwrite
            .CreateTextFormat(PCWSTR(wide("Segoe UI Variable Text").as_ptr()), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, PCWSTR(wide("fr-FR").as_ptr()))
            .ok()?;
        let t: Vec<u16> = s.encode_utf16().collect();
        self.dwrite.CreateTextLayout(&t, &f, width, 100_000.0).ok()
    }

    unsafe fn measures(&self, s: &str, width: f32, size: f32) -> DWRITE_TEXT_METRICS {
        let mut m = DWRITE_TEXT_METRICS::default();
        if let Some(l) = self.layout(s, width, size) {
            let _ = l.GetMetrics(&mut m);
        }
        m
    }

    /// Hauteur d'un texte qui passe à la ligne dans cette largeur.
    pub unsafe fn paragraph_height(&self, s: &str, width: f32, size: f32) -> f32 {
        self.measures(s, width, size).height
    }

    pub unsafe fn paragraph_width(&self, s: &str, width: f32, size: f32) -> f32 {
        self.measures(s, width, size).width
    }

    pub unsafe fn paragraph(&self, s: &str, x: f32, y: f32, width: f32, size: f32, c: D2D1_COLOR_F) {
        if let Some(l) = self.layout(s, width, size) {
            self.brush.SetColor(&c);
            self.dc.DrawTextLayout(D2D_POINT_2F { x, y }, &l, &self.brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
        }
    }

    /// Une image aux coins arrondis, qui remplit le rectangle.
    pub unsafe fn rounded_image(&self, b: &ID2D1Bitmap1, r: D2D_RECT_F, radius: f32) {
        let size = b.GetSize();
        let (kx, ky) = ((r.right - r.left) / size.width, (r.bottom - r.top) / size.height);
        let place = D2D1_BRUSH_PROPERTIES { opacity: 1.0, transform: windows::Foundation::Numerics::Matrix3x2 { M11: kx, M12: 0.0, M21: 0.0, M22: ky, M31: r.left, M32: r.top } };
        if let Ok(brush) = self.dc.CreateBitmapBrush(b, None, Some(&place)) {
            self.dc.FillRoundedRectangle(&rounded(r, radius), &brush);
        }
    }

    /// Où tombe le curseur placé à `byte` : sa position et la hauteur de ligne.
    pub unsafe fn spot(&self, s: &str, width: f32, size: f32, byte: usize) -> (f32, f32, f32) {
        let (mut x, mut y, mut m) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
        if let Some(l) = self.layout(s, width, size) {
            let _ = l.HitTestTextPosition(s[..byte].encode_utf16().count() as u32, false, &mut x, &mut y, &mut m);
        }
        (x, y, m.height)
    }

    /// La position dans le texte sous ce point.
    pub unsafe fn index_at(&self, s: &str, width: f32, size: f32, x: f32, y: f32) -> usize {
        let Some(l) = self.layout(s, width, size) else { return 0 };
        let (mut trailing, mut inside, mut m) = (Default::default(), Default::default(), DWRITE_HIT_TEST_METRICS::default());
        if l.HitTestPoint(x, y, &mut trailing, &mut inside, &mut m).is_err() {
            return s.len();
        }
        let wanted = m.textPosition + if trailing.as_bool() { m.length } else { 0 };
        let mut seen = 0;
        for (i, c) in s.char_indices() {
            if seen >= wanted {
                return i;
            }
            seen += c.len_utf16() as u32;
        }
        s.len()
    }

    /// Les rectangles qui couvrent le texte entre deux positions (la sélection).
    pub unsafe fn spans(&self, s: &str, width: f32, size: f32, from: usize, to: usize) -> Vec<D2D_RECT_F> {
        let Some(l) = self.layout(s, width, size) else { return Vec::new() };
        let start = s[..from].encode_utf16().count() as u32;
        let length = s[from..to].encode_utf16().count() as u32;
        let mut found = [DWRITE_HIT_TEST_METRICS::default(); 32];
        let mut n = 0;
        if l.HitTestTextRange(start, length, 0.0, 0.0, Some(&mut found), &mut n).is_err() {
            return Vec::new();
        }
        found[..(n as usize).min(32)].iter().map(|m| rect(m.left, m.top, m.width.max(3.0), m.height)).collect()
    }

    /// La petite queue d'une bulle de message, au coin bas (`x`, `y`) ; `mine` : à droite.
    pub unsafe fn tail(&self, x: f32, y: f32, mine: bool, c: D2D1_COLOR_F) {
        let Ok(factory) = self.dc.GetFactory() else { return };
        let Ok(path) = factory.CreatePathGeometry() else { return };
        let Ok(sink) = path.Open() else { return };
        let way = if mine { -1.0 } else { 1.0 };
        let at = |dx: f32, dy: f32| D2D_POINT_2F { x: x + dx * way, y: y + dy };
        sink.BeginFigure(at(0.0, -17.0), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: at(0.0, -8.0), point2: at(-1.0, -2.0), point3: at(-6.0, 0.0) });
        sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: at(0.0, 1.0), point2: at(7.0, 0.0), point3: at(11.0, -4.0) });
        sink.AddLine(at(11.0, -17.0));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        if sink.Close().is_ok() {
            self.brush.SetColor(&c);
            self.dc.FillGeometry(&path, &self.brush, None);
        }
    }

    /// L'icône d'une appli découpée en rond, pour remplir une bulle.
    pub unsafe fn disc(&self, path: &str, size: i32) -> Option<ID2D1Bitmap1> {
        let (w, h, data) = pixels(path, size, true)?;
        // Windows ajoute parfois une marge vide : on garde le dessin lui-même.
        let solid = |x: u32, y: u32| data[((y * w + x) * 4 + 3) as usize] > 128;
        let xs = || (0..w).filter(|&x| (0..h).any(|y| solid(x, y)));
        let ys = || (0..h).filter(|&y| (0..w).any(|x| solid(x, y)));
        let (left, top) = (xs().next()?, ys().next()?);
        let side = (xs().last()? - left + 1).min(ys().last()? - top + 1);
        let radius = side as f32 / 2.0;
        let mut out = vec![0u8; (side * side * 4) as usize];
        for y in 0..side {
            for x in 0..side {
                let far = ((x as f32 + 0.5 - radius).powi(2) + (y as f32 + 0.5 - radius).powi(2)).sqrt();
                let cover = (radius - far).clamp(0.0, 1.0);
                let from = (((top + y) * w + left + x) * 4) as usize;
                let to = ((y * side + x) * 4) as usize;
                for c in 0..4 {
                    out[to + c] = (data[from + c] as f32 * cover).round() as u8;
                }
            }
        }
        self.bitmap(side, side, &out)
    }

    /// Une icône de la police système de Windows, centrée.
    pub unsafe fn glyph(&self, s: &str, r: D2D_RECT_F, size: f32, c: D2D1_COLOR_F) {
        let Ok(f) = self.dwrite.CreateTextFormat(
            PCWSTR(wide("Segoe Fluent Icons").as_ptr()), None, DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, PCWSTR(wide("fr-FR").as_ptr()),
        ) else { return };
        let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        self.brush.SetColor(&c);
        let t: Vec<u16> = s.encode_utf16().collect();
        self.dc.DrawText(&t, &f, &r, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
    }

    pub unsafe fn bitmap(&self, width: u32, height: u32, bgra: &[u8]) -> Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap1> {
        use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_SIZE_U};
        use windows::Win32::Graphics::Direct2D::{D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_PROPERTIES1};
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            ..Default::default()
        };
        self.dc.CreateBitmap(D2D_SIZE_U { width, height }, Some(bgra.as_ptr() as *const _), width * 4, &props).ok()
    }

    pub unsafe fn image(&self, b: &ID2D1Bitmap1, r: D2D_RECT_F) {
        let size = b.GetSize();
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let k = (w / size.width).min(h / size.height);
        let (dw, dh) = (size.width * k, size.height * k);
        let dst = rect(r.left + (w - dw) / 2.0, r.top + (h - dh) / 2.0, dw, dh);
        self.dc.DrawBitmap(b, Some(&dst), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
    }

    /// Icône d'une appli ou aperçu d'un fichier, tel que Windows le connaît.
    pub unsafe fn thumbnail(&self, path: &str, size: i32, icon_only: bool) -> Option<ID2D1Bitmap1> {
        let (w, h, data) = pixels(path, size, icon_only)?;
        self.bitmap(w, h, &data)
    }


    /// Enregistre l'image affichée (contrôle visuel sans toucher à l'écran).
    pub unsafe fn save_png(&self, path: &str) -> Result<()> {
        let back: ID3D11Texture2D = self.swap.GetBuffer(0)?;
        let mut d = D3D11_TEXTURE2D_DESC::default();
        back.GetDesc(&mut d);
        d.Usage = D3D11_USAGE_STAGING;
        d.BindFlags = 0;
        d.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        d.MiscFlags = 0;
        let mut staging = None;
        self.d3d.CreateTexture2D(&d, None, Some(&mut staging))?;
        let staging = staging.unwrap();
        self.ctx.CopyResource(&staging, &back);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        self.ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        let mut rgba = Vec::with_capacity((d.Width * d.Height * 4) as usize);
        for y in 0..d.Height {
            let row = std::slice::from_raw_parts((map.pData as *const u8).add((y * map.RowPitch) as usize), (d.Width * 4) as usize);
            for p in row.chunks(4) {
                rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
            }
        }
        self.ctx.Unmap(&staging, 0);
        let file = std::fs::File::create(path).map_err(|_| windows::core::Error::from_win32())?;
        let mut enc = png::Encoder::new(file, d.Width, d.Height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        if let Ok(mut w) = enc.write_header() {
            let _ = w.write_image_data(&rgba);
        }
        Ok(())
    }
}

/// Les points d'une icône ou d'un aperçu (largeur, hauteur, BGRA prémultiplié).
pub unsafe fn pixels(path: &str, size: i32, icon_only: bool) -> Option<(u32, u32, Vec<u8>)> {
    let item: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(wide(path).as_ptr()), None).ok()?;
    let flags = if icon_only { SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK } else { SIIGBF_BIGGERSIZEOK };
    let hbm = item.GetImage(SIZE { cx: size, cy: size }, flags).ok()?;
    let mut bm = BITMAP::default();
    GetObjectW(hbm, std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _));
    let (w, h) = (bm.bmWidth, bm.bmHeight.abs());
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h,
            biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default()
        },
        ..Default::default()
    };
    let mut data = vec![0u8; (w * h * 4) as usize];
    let hdc = GetDC(None);
    GetDIBits(hdc, hbm, 0, h as u32, Some(data.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS);
    ReleaseDC(None, hdc);
    let _ = DeleteObject(hbm);
    if data.chunks(4).all(|p| p[3] == 0) {
        data.chunks_mut(4).for_each(|p| p[3] = 255);
    }
    // Windows rend certaines icônes avec une transparence « droite » : sans ce calcul, liseré blanc en escalier.
    if data.chunks(4).any(|p| p[0] > p[3] || p[1] > p[3] || p[2] > p[3]) {
        for p in data.chunks_mut(4) {
            let a = p[3] as u32;
            for c in &mut p[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
    Some((w as u32, h as u32, data))
}

fn bitmap_props(scale: f32, options: D2D1_BITMAP_OPTIONS, alpha: D2D1_ALPHA_MODE) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: alpha },
        dpiX: 96.0 * scale,
        dpiY: 96.0 * scale,
        bitmapOptions: options,
        colorContext: std::mem::ManuallyDrop::new(None),
    }
}

#[cfg(test)]
mod ecran_oublie {
    use super::*;

    #[test]
    fn un_menu_trop_grand_ne_plante_pas() {
        // les valeurs du plantage : écran mesuré à zéro, discussion large de 420
        assert_eq!(inside(-210, 8, -428), 8);
        assert_eq!((inside(5, 8, 100), inside(50, 8, 100), inside(500, 8, 100)), (8, 50, 100));
    }

    #[test]
    fn un_numero_d_ecran_perime_est_remplace() {
        let near = POINT { x: 10, y: 10 };
        let stale = HMONITOR(0x7fff_1234usize as *mut _);
        unsafe {
            let (monitor, info) = screen(stale, near);
            assert!(monitor != stale && info.rcMonitor.right > info.rcMonitor.left);
            // un écran valable n'est pas changé
            assert!(screen(monitor, near).0 == monitor);
        }
    }
}

//! L'image qui suit la souris quand on glisse un fichier : la vignette seule, coins arrondis.
use crate::gfx::wide;
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::*;
use windows::Win32::UI::Shell::*;

pub unsafe fn file(hwnd: HWND, path: &Path) {
    let p = wide(&path.to_string_lossy());
    let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(p.as_ptr()), None) else { return };
    let Ok(data) = item.BindToHandler::<_, IDataObject>(None, &BHID_DataObject) else { return };
    // Si la vignette n'existe pas, Windows met son image habituelle.
    let _ = picture(&item, &data);
    let _ = SHDoDragDrop(hwnd, &data, None, DROPEFFECT_COPY);
}

unsafe fn picture(item: &IShellItem, data: &IDataObject) -> windows::core::Result<()> {
    // Le cache de vignettes donne l'image nue, sans la pellicule ni le fond blanc.
    let cache: IThumbnailCache = CoCreateInstance(&LocalThumbnailCache, None, CLSCTX_INPROC_SERVER)?;
    let mut shared: Option<ISharedBitmap> = None;
    cache.GetThumbnail(item, 220, WTS_FLAGS(WTS_EXTRACT.0 | WTS_SCALETOREQUESTEDSIZE.0), Some(&mut shared), None, None)?;
    let source = shared.ok_or_else(windows::core::Error::from_win32)?.GetSharedBitmap()?;

    let mut info = BITMAP::default();
    GetObjectW(source, std::mem::size_of::<BITMAP>() as i32, Some(&mut info as *mut _ as *mut _));
    let (w, h) = (info.bmWidth, info.bmHeight.abs());
    let header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let screen = GetDC(None);
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    let mut read = header;
    GetDIBits(screen, source, 0, h as u32, Some(pixels.as_mut_ptr() as *mut _), &mut read, DIB_RGB_COLORS);
    ReleaseDC(None, screen);

    // Coins arrondis lissés (transparence prémultipliée).
    let opaque = pixels.chunks_exact(4).all(|c| c[3] == 0);
    let radius = 14.0f32.min(w.min(h) as f32 / 4.0);
    for (i, c) in pixels.chunks_exact_mut(4).enumerate() {
        let (x, y) = ((i as i32 % w) as f32 + 0.5, (i as i32 / w) as f32 + 0.5);
        let dx = (radius - x).max(x - (w as f32 - radius)).max(0.0);
        let dy = (radius - y).max(y - (h as f32 - radius)).max(0.0);
        let cover = (radius - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
        let alpha = if opaque { 255.0 } else { c[3] as f32 } * cover;
        for k in 0..3 {
            c[k] = (c[k] as f32 * alpha / 255.0) as u8;
        }
        c[3] = alpha as u8;
    }

    let mut bits = std::ptr::null_mut();
    let image = CreateDIBSection(None, &header, DIB_RGB_COLORS, &mut bits, None, 0)?;
    std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
    let helper: IDragSourceHelper = CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER)?;
    let shown = SHDRAGIMAGE {
        sizeDragImage: SIZE { cx: w, cy: h },
        ptOffset: POINT { x: w / 2, y: h / 2 },
        hbmpDragImage: image,
        crColorKey: COLORREF(0xffff_ffff),
    };
    // En cas de succès, l'image appartient à Windows.
    if let Err(e) = helper.InitializeFromBitmap(&shown, data) {
        let _ = DeleteObject(image);
        return Err(e);
    }
    Ok(())
}

//! The host's pointer shape (kind 14) as this window's cursor, as the iPad draws its pointer sprite:
//! the PNG decoded with WIC, scaled to the picture's scale (client pixels per host point, never
//! below `MIN_SCALE` points at the window's DPI) and made an HCURSOR with the hotspot. Used while
//! the mouse is over the picture; the arrow elsewhere. The protocol gives shapes no ids, so they
//! are cached by their bytes and size. Window thread only.

use sill_wire::CursorShape;
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, ScreenToClient, BITMAPINFO, BITMAPV5HEADER, BI_BITFIELDS,
    DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyCursor, GetCursorPos, SetCursor, WindowFromPoint, HCURSOR, ICONINFO,
};

/// The largest shape taken: its PNG's bytes, its sides in points and in pixels (decoded or drawn).
pub const MAX_PNG: usize = 1 << 20;
const MAX_SIDE: u32 = 256;
/// The smallest scale a shape is drawn at, in pixels per host point at 96 DPI.
const MIN_SCALE: f64 = 0.75;
/// Cursors kept; past this the cache is emptied (but for the one in use).
const CACHE: usize = 32;

type Key = (u64, u32, u32);

#[derive(Default)]
struct State {
    shape: Option<(u64, CursorShape)>,
    current: Option<(Key, HCURSOR)>,
    cache: HashMap<Key, HCURSOR>,
    com: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Whether kind 14's shape is one to take (sizes and the PNG within the caps).
pub fn acceptable(s: &CursorShape) -> bool {
    let side = |v: f32| v.is_finite() && v > 0.0 && v <= MAX_SIDE as f32;
    let hot = |v: f32, max: f32| v.is_finite() && (0.0..=max).contains(&v);
    side(s.width) && side(s.height) && hot(s.hot_x, s.width) && hot(s.hot_y, s.height) && s.png.len() <= MAX_PNG
}

/// A new shape from the host. `scale`: client pixels per host point; `dpi` the window's.
pub fn set_shape(hwnd: HWND, shape: CursorShape, scale: f64, dpi: u32, drawn: Option<RECT>) {
    let mut h = DefaultHasher::new();
    shape.encoded().hash(&mut h);
    let id = h.finish();
    STATE.with_borrow_mut(|s| s.shape = Some((id, shape)));
    refresh(hwnd, scale, dpi, drawn);
}

/// Makes (or finds) the cursor for the current shape at this scale, and shows it at once when the
/// mouse is over the picture.
pub fn refresh(hwnd: HWND, scale: f64, dpi: u32, drawn: Option<RECT>) {
    let made = STATE.with_borrow_mut(|s| {
        let (id, shape) = s.shape.as_ref()?;
        let k = scale.max(MIN_SCALE * f64::from(dpi.max(96)) / 96.0);
        let px = |v: f32| ((f64::from(v) * k).round() as u32).clamp(1, MAX_SIDE);
        let (w, h) = (px(shape.width), px(shape.height));
        let key = (*id, w, h);
        if s.current.is_some_and(|(c, _)| c == key) {
            return None;
        }
        let cursor = match s.cache.get(&key) {
            Some(&c) => c,
            None => {
                if !s.com {
                    s.com = true;
                    // Already initialised on this thread is fine; so is another apartment.
                    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
                }
                let hx = (f64::from(shape.hot_x) * f64::from(w) / f64::from(shape.width)) as u32;
                let hy = (f64::from(shape.hot_y) * f64::from(h) / f64::from(shape.height)) as u32;
                match unsafe { make(&shape.png, w, h, hx.min(w - 1), hy.min(h - 1)) } {
                    Ok(c) => {
                        tracing::info!(
                            "Cursor shape: {}x{} pt, hotspot {},{}; applied at {w}x{h} px, hotspot {hx},{hy}.",
                            shape.width,
                            shape.height,
                            shape.hot_x,
                            shape.hot_y
                        );
                        if s.cache.len() >= CACHE {
                            let keep = s.current.map(|(_, c)| c);
                            for (_, c) in s.cache.drain() {
                                if Some(c) != keep {
                                    let _ = unsafe { DestroyCursor(c) };
                                }
                            }
                            if let Some((k, c)) = s.current {
                                s.cache.insert(k, c);
                            }
                        }
                        s.cache.insert(key, c);
                        c
                    }
                    Err(e) => {
                        tracing::warn!("Cursor shape not applied: {e}");
                        return None;
                    }
                }
            }
        };
        tracing::debug!("Cursor shape in use: {w}x{h} px.");
        s.current = Some((key, cursor));
        Some(cursor)
    });
    if let Some(c) = made {
        if over_picture(hwnd, drawn) {
            unsafe {
                SetCursor(Some(c));
            }
        }
    }
}

/// The cursor to use over the picture, if the host gave one.
pub fn current() -> Option<HCURSOR> {
    STATE.with_borrow(|s| s.current.map(|(_, c)| c))
}

/// Whether the mouse is over this window, inside the picture.
pub fn over_picture(hwnd: HWND, drawn: Option<RECT>) -> bool {
    let Some(r) = drawn else { return false };
    let mut p = POINT::default();
    unsafe {
        if GetCursorPos(&mut p).is_err() || WindowFromPoint(p) != hwnd {
            return false;
        }
        let _ = ScreenToClient(hwnd, &mut p);
    }
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}

/// The PNG decoded and scaled to `w`x`h`, as a cursor with its hotspot at (`hx`, `hy`).
unsafe fn make(png: &[u8], w: u32, h: u32, hx: u32, hy: u32) -> Result<HCURSOR, String> {
    let e = |e: windows::core::Error| e.to_string();
    let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(e)?;
    let stream = wic.CreateStream().map_err(e)?;
    stream.InitializeFromMemory(png).map_err(e)?;
    let decoder = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).map_err(e)?;
    let frame = decoder.GetFrame(0).map_err(e)?;
    let (mut fw, mut fh) = (0u32, 0u32);
    frame.GetSize(&mut fw, &mut fh).map_err(e)?;
    if fw == 0 || fh == 0 || fw > MAX_SIDE || fh > MAX_SIDE {
        return Err(format!("a {fw}x{fh} picture"));
    }
    let bgra = wic.CreateFormatConverter().map_err(e)?;
    bgra.Initialize(
        &frame,
        &GUID_WICPixelFormat32bppBGRA,
        WICBitmapDitherTypeNone,
        None,
        0.0,
        WICBitmapPaletteTypeCustom,
    )
    .map_err(e)?;
    let scaler = wic.CreateBitmapScaler().map_err(e)?;
    scaler.Initialize(&bgra, w, h, WICBitmapInterpolationModeFant).map_err(e)?;
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    scaler.CopyPixels(std::ptr::null(), w * 4, &mut pixels).map_err(e)?;

    // A top-down 32-bit DIB with alpha, and an all-zero mask: the alpha alone shapes it.
    let header = BITMAPV5HEADER {
        bV5Size: std::mem::size_of::<BITMAPV5HEADER>() as u32,
        bV5Width: w as i32,
        bV5Height: -(h as i32),
        bV5Planes: 1,
        bV5BitCount: 32,
        bV5Compression: BI_BITFIELDS,
        bV5RedMask: 0x00FF_0000,
        bV5GreenMask: 0x0000_FF00,
        bV5BlueMask: 0x0000_00FF,
        bV5AlphaMask: 0xFF00_0000,
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let color = CreateDIBSection(None, &header as *const _ as *const BITMAPINFO, DIB_RGB_COLORS, &mut bits, None, 0)
        .map_err(e)?;
    std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
    let mask_bits = vec![0u8; (w.div_ceil(16) * 2 * h) as usize];
    let mask = CreateBitmap(w as i32, h as i32, 1, 1, Some(mask_bits.as_ptr() as *const _));
    let info = ICONINFO { fIcon: false.into(), xHotspot: hx, yHotspot: hy, hbmMask: mask, hbmColor: color };
    let icon = CreateIconIndirect(&info);
    let _ = DeleteObject(HGDIOBJ(color.0));
    let _ = DeleteObject(HGDIOBJ(mask.0));
    icon.map(|i| HCURSOR(i.0)).map_err(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 4x6 RGBA PNG, red at alpha 200.
    const PNG: [u8; 75] = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 4, 0, 0, 0, 6, 8, 6, 0, 0, 0, 228, 57,
        63, 117, 0, 0, 0, 18, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 112, 2, 25, 51, 208, 66, 0, 0, 136, 18, 42,
        169, 167, 177, 93, 227, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];

    #[test]
    fn a_png_becomes_a_scaled_cursor() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let c = make(&PNG, 16, 24, 3, 5).expect("a cursor");
            assert!(!c.is_invalid());
            let _ = DestroyCursor(c);
            assert!(make(&PNG[..40], 16, 24, 0, 0).is_err());
        }
    }

    #[test]
    fn caps() {
        let s = |w: f32, png: usize| CursorShape { hot_x: 1.0, hot_y: 1.0, width: w, height: 20.0, png: vec![0; png] };
        assert!(acceptable(&s(17.0, 100)));
        assert!(!acceptable(&s(300.0, 100)));
        assert!(!acceptable(&s(f32::NAN, 100)));
        assert!(!acceptable(&s(17.0, MAX_PNG + 1)));
    }
}

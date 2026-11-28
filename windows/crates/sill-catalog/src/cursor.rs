//! The cursor Windows is showing, as the picture kind 14 carries (Windows only; the pixel rules
//! are in `cursor_bits`).

use crate::cursor_bits;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorInfo, GetIconInfo, CURSORINFO, CURSOR_SHOWING, HICON, ICONINFO,
};

/// A cursor's picture in pixels: the hotspot inside the cropped image, its size, straight-alpha
/// BGRA.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub hot_x: i32,
    pub hot_y: i32,
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// The handle of the cursor on screen, or `None` while it is hidden (typing, touch) or unknown.
/// Cheap: polled 20 times a second, the picture is read only when this changes.
pub fn current() -> Option<isize> {
    let mut info = CURSORINFO { cbSize: std::mem::size_of::<CURSORINFO>() as u32, ..Default::default() };
    unsafe { GetCursorInfo(&mut info).ok()? };
    (info.flags.0 & CURSOR_SHOWING.0 != 0 && !info.hCursor.0.is_null()).then_some(info.hCursor.0 as isize)
}

/// The picture of cursor `handle`, cropped to its visible pixels.
pub fn picture(handle: isize) -> Option<Picture> {
    unsafe {
        let mut ii = ICONINFO::default();
        GetIconInfo(HICON(handle as *mut _), &mut ii).ok()?;
        let r = read(&ii);
        if !ii.hbmMask.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(ii.hbmMask.0));
        }
        if !ii.hbmColor.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(ii.hbmColor.0));
        }
        r
    }
}

unsafe fn read(ii: &ICONINFO) -> Option<Picture> {
    let (mw, mh) = size(ii.hbmMask)?;
    let colour = !ii.hbmColor.is_invalid();
    // A monochrome cursor's mask is twice as high: AND over XOR.
    let (w, h) = if colour { size(ii.hbmColor)? } else { (mw, mh / 2) };
    if w == 0 || h == 0 || w > 256 || h > 256 {
        return None;
    }
    let mask = pixels(ii.hbmMask, mw, mh)?;
    let bit = |px: &[u8], i: usize| px[i * 4] | px[i * 4 + 1] | px[i * 4 + 2] != 0;
    let n = (w * h) as usize;
    let and: Vec<bool> = (0..n).map(|i| bit(&mask, i)).collect();
    let bgra = if colour {
        let c = pixels(ii.hbmColor, w, h)?;
        cursor_bits::compose(w as usize, h as usize, &and, Some(&c), None)
    } else {
        let xor: Vec<bool> = (0..n).map(|i| bit(&mask, n + i)).collect();
        cursor_bits::compose(w as usize, h as usize, &and, None, Some(&xor))
    };
    let b = cursor_bits::visible_bounds(w as usize, h as usize, &bgra)?;
    Some(Picture {
        hot_x: ii.xHotspot as i32 - b.0 as i32,
        hot_y: ii.yHotspot as i32 - b.1 as i32,
        width: b.2 as u32,
        height: b.3 as u32,
        bgra: cursor_bits::crop(w as usize, &bgra, b),
    })
}

unsafe fn size(bmp: HBITMAP) -> Option<(u32, u32)> {
    let mut b = BITMAP::default();
    let n = GetObjectW(HGDIOBJ(bmp.0), std::mem::size_of::<BITMAP>() as i32, Some(&mut b as *mut _ as *mut _));
    (n != 0 && b.bmWidth > 0 && b.bmHeight > 0).then_some((b.bmWidth as u32, b.bmHeight as u32))
}

/// The bitmap as top-down 32-bit BGRA (a 1-bit mask comes out black and white).
unsafe fn pixels(bmp: HBITMAP, w: u32, h: u32) -> Option<Vec<u8>> {
    let mut bi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut out = vec![0u8; (w * h * 4) as usize];
    let dc = GetDC(Some(HWND::default()));
    let lines = GetDIBits(dc, bmp, 0, h, Some(out.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
    ReleaseDC(Some(HWND::default()), dc);
    (lines == h as i32).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{LoadCursorW, IDC_ARROW, IDC_HAND, IDC_IBEAM, IDC_SIZEWE, IDC_WAIT};

    /// The system cursors as pictures; `SILL_CURSOR_DIR=…` also writes them as PNG to look at.
    #[test]
    fn system_cursors_have_pictures() {
        for (name, id) in
            [("arrow", IDC_ARROW), ("ibeam", IDC_IBEAM), ("hand", IDC_HAND), ("sizewe", IDC_SIZEWE), ("wait", IDC_WAIT)]
        {
            let h = unsafe { LoadCursorW(None, id).unwrap() };
            let p = picture(h.0 as isize).unwrap_or_else(|| panic!("{name}: no picture"));
            assert!(p.width > 0 && p.height > 0 && p.width <= 256, "{name}: {}x{}", p.width, p.height);
            assert!(
                p.hot_x >= 0 && p.hot_y >= 0 && p.hot_x <= p.width as i32 && p.hot_y <= p.height as i32,
                "{name}: hotspot"
            );
            let png = crate::png_from_bgra(p.width, p.height, &p.bgra).unwrap();
            assert_eq!(&png[1..4], b"PNG");
            println!("{name}: {}x{} hot {},{} png {} bytes", p.width, p.height, p.hot_x, p.hot_y, png.len());
            if let Ok(dir) = std::env::var("SILL_CURSOR_DIR") {
                std::fs::write(format!("{dir}/{name}.png"), &png).unwrap();
            }
        }
    }
}

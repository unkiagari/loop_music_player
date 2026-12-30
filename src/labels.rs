use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::ptr::null_mut;
use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*};

// Rasterize just the two labels via Windows font linking. Loading an entire
// Japanese face into Slint's fontdue cache costs over 100 MiB on Windows.
pub fn label(text: slint::SharedString, width: f32, bold: bool, scale: f32) -> Image {
    render(text, width, bold, scale, false)
}
pub fn full_title(text: slint::SharedString, scale: f32) -> Image {
    render(text, 174., true, scale, true)
}
fn render(text: slint::SharedString, width: f32, bold: bool, scale: f32, full: bool) -> Image {
    let scale = scale.clamp(0.5, 8.);
    let mut w = (width * scale).round() as i32;
    let h = (22. * scale).round() as i32;
    let size = (12. * scale).round() as i32;

    let chars: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: the top-down 32bpp DIB has exactly w*h pixels. Flush GDI before
    // reading them and release the private DC before deleting selected objects.
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return Image::default();
        }
        let font = CreateFontW(
            -size,
            0,
            0,
            0,
            if bold { 700 } else { 400 },
            0,
            0,
            0,
            DEFAULT_CHARSET as _,
            0,
            0,
            ANTIALIASED_QUALITY as _,
            0,
            windows_sys::w!("Meiryo"),
        );
        SelectObject(dc, font);
        if full {
            let mut bounds: RECT = std::mem::zeroed();
            DrawTextW(
                dc,
                chars.as_ptr(),
                chars.len() as i32,
                &mut bounds,
                DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
            );
            w = w.max(bounds.right);
        }
        let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w as u32, h as u32);
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bmp.is_null() {
            DeleteDC(dc);
            DeleteObject(font);
            return Image::default();
        }
        SelectObject(dc, bmp);

        std::ptr::write_bytes(bits.cast::<u8>(), 0, (w * h * 4) as usize);
        SetTextColor(dc, 0xffffff);
        SetBkColor(dc, 0);
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        let flags =
            DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | if full { 0 } else { DT_END_ELLIPSIS };
        DrawTextW(dc, chars.as_ptr(), chars.len() as i32, &mut rect, flags);
        GdiFlush();
        // The Slint palette supplies the foreground color for this alpha mask.
        for (pixel, src) in buf
            .make_mut_slice()
            .iter_mut()
            .zip(std::slice::from_raw_parts(
                bits.cast::<[u8; 4]>(),
                (w * h) as usize,
            ))
        {
            *pixel = Rgba8Pixel::new(255, 255, 255, src[1]);
        }
        DeleteDC(dc);
        DeleteObject(font);
        DeleteObject(bmp);
        Image::from_rgba8(buf)
    }
}

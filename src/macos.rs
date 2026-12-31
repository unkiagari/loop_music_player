use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::ffi::c_void;

extern "C" {
    fn player_round(view: *mut c_void, scale: f64) -> bool;
    fn player_pin(view: *mut c_void, enabled: bool) -> bool;
    fn pthread_set_qos_class_self_np(class: u32, relative: i32) -> i32;
}

pub fn lower_priority() {
    const QOS_CLASS_UTILITY: u32 = 0x11;
    unsafe {
        pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0);
    }
}

// Slint calls these on the AppKit main thread. Keep the handle alive for the call.
fn with_view(window: &slint::Window, f: impl FnOnce(*mut c_void) -> bool) -> bool {
    let provider = window.window_handle();
    let Ok(handle) = provider.window_handle() else {
        return false;
    };
    let RawWindowHandle::AppKit(mac) = handle.as_raw() else {
        return false;
    };
    f(mac.ns_view.as_ptr())
}

pub fn apply_window_style(window: &slint::Window) -> bool {
    with_view(window, |view| unsafe {
        player_round(view, window.scale_factor().into())
    })
}

pub fn set_topmost(window: &slint::Window, enabled: bool) -> bool {
    with_view(window, |view| unsafe { player_pin(view, enabled) })
}

pub mod labels {
    use slint::{Image, Rgba8Pixel, SharedPixelBuffer, SharedString};

    extern "C" {
        fn player_text(
            bytes: *const u8,
            len: usize,
            bold: bool,
            scale: f64,
            width: usize,
            height: usize,
            pixels: *mut u8,
        ) -> usize;
    }

    pub fn label(text: SharedString, width: f32, bold: bool, scale: f32) -> Image {
        render(text, width, bold, scale, false)
    }
    pub fn full_title(text: SharedString, scale: f32) -> Image {
        render(text, 174., true, scale, true)
    }

    fn render(text: SharedString, width: f32, bold: bool, scale: f32, full: bool) -> Image {
        let scale = scale.clamp(0.5, 8.);
        let mut w = (width * scale).round() as u32;
        let h = (22. * scale).round() as u32;
        // A null destination measures the untruncated title. Otherwise AppKit
        // writes exactly within the borrowed w*h RGBA buffer, synchronously.
        unsafe {
            if full {
                w = w.max(player_text(
                    text.as_ptr(),
                    text.len(),
                    bold,
                    scale.into(),
                    0,
                    0,
                    std::ptr::null_mut(),
                ) as u32);
            }
            let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
            player_text(
                text.as_ptr(),
                text.len(),
                bold,
                scale.into(),
                w as usize,
                h as usize,
                buf.make_mut_bytes().as_mut_ptr(),
            );
            Image::from_rgba8_premultiplied(buf)
        }
    }
}

#[test]
fn japanese_labels_at_both_scales() {
    for scale in [1, 2] {
        let glyph = |s: &str| {
            let image = labels::label(s.into(), 20., false, scale as f32);
            let buf = image.to_rgba8_premultiplied().unwrap();
            assert_eq!((buf.width(), buf.height()), (20 * scale, 22 * scale));
            assert!(buf.as_slice().iter().any(|p| p.a > 0));
            buf
        };
        assert_ne!(glyph("春").as_slice(), glyph("風").as_slice());
        let title = labels::full_title(
            "春の風と海辺のとても長い日本語の曲名.mp3".into(),
            scale as f32,
        );
        let buf = title.to_rgba8_premultiplied().unwrap();
        assert!(buf.width() > 174 * scale);
        assert!(buf
            .as_slice()
            .chunks(buf.width() as usize)
            .any(|row| row[(174 * scale) as usize..].iter().any(|p| p.a > 0)));
    }
}

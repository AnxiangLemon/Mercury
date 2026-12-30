//! Read Shell icons without launching the configured executable.
#[cfg(not(windows))]
pub fn load(_: &std::path::Path) -> Option<String> {
    None
}

#[cfg(windows)]
pub fn load(path: &std::path::Path) -> Option<String> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use std::{mem::size_of, os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::{
        Graphics::Gdi::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    };

    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut info = SHFILEINFOW::default();
    let mut image = ICONINFO::default();
    // SAFETY: name is NUL terminated; both output structures are sized as required by Win32.
    // GetIconInfo transfers ownership of its two bitmaps even after DestroyIcon.
    unsafe {
        if SHGetFileInfoW(
            name.as_ptr(),
            0,
            &mut info,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        ) == 0
            || info.hIcon.is_null()
        {
            return None;
        }
        let result = GetIconInfo(info.hIcon, &mut image);
        DestroyIcon(info.hIcon);
        if result == 0 {
            return None;
        }
    }
    struct Bitmaps(ICONINFO);
    impl Drop for Bitmaps {
        fn drop(&mut self) {
            // SAFETY: these are our own copies returned by GetIconInfo.
            unsafe {
                for handle in [self.0.hbmMask, self.0.hbmColor] {
                    if !handle.is_null() {
                        DeleteObject(handle);
                    }
                }
            }
        }
    }
    let owned = Bitmaps(image);
    let bitmap = owned.0.hbmColor;
    if bitmap.is_null() {
        return None;
    }
    let mut object = BITMAP::default();
    // SAFETY: bitmap stays alive through this operation and the output is a BITMAP.
    if unsafe {
        GetObjectW(
            bitmap,
            size_of::<BITMAP>() as i32,
            (&mut object as *mut BITMAP).cast(),
        )
    } == 0
    {
        return None;
    }
    let (w, h) = (object.bmWidth, object.bmHeight);
    if !(1..=512).contains(&w) || !(1..=512).contains(&h) {
        return None;
    }
    let mut data = vec![0u8; (w * h * 4) as usize];
    let mut desc = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: 32bpp rows are DWORD-aligned, data holds exactly h such rows.
    unsafe {
        let dc = GetDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let read = GetDIBits(
            dc,
            bitmap,
            0,
            h as u32,
            data.as_mut_ptr().cast(),
            &mut desc,
            DIB_RGB_COLORS,
        );
        ReleaseDC(null_mut(), dc);
        if read != h {
            return None;
        }
    }
    let has_alpha = data.chunks_exact(4).any(|pixel| pixel[3] != 0);
    for pixel in data.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        if !has_alpha {
            pixel[3] = 255;
        }
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().ok()?.write_image_data(&data).ok()?;
    Some(format!("data:image/png;base64,{}", STANDARD.encode(out)))
}

#[cfg(all(test, windows))]
#[test]
fn exe_icon_is_a_png() {
    let data = load(&std::env::current_exe().unwrap()).unwrap();
    assert!(data.starts_with("data:image/png;base64,iVBORw0KGgo"));
}

//! macOS's own image decoding (ImageIO), for what the `image` crate cannot read: HEIC (iPhone
//! photos), and whatever else the system knows. A thumbnail of the size wanted is made by
//! ImageIO itself (the full picture is never decoded at full size here), turned upright by its
//! EXIF orientation.

use std::ffi::c_void;

type Ref = *const c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataCreate(alloc: Ref, bytes: *const u8, len: isize) -> Ref;
    fn CFNumberCreate(alloc: Ref, kind: isize, value: *const c_void) -> Ref;
    fn CFDictionaryCreate(
        alloc: Ref,
        keys: *const Ref,
        values: *const Ref,
        count: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> Ref;
    fn CFRelease(r: Ref);
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    static kCFBooleanTrue: Ref;
}

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    fn CGImageSourceCreateWithData(data: Ref, options: Ref) -> Ref;
    fn CGImageSourceCreateThumbnailAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
    static kCGImageSourceThumbnailMaxPixelSize: Ref;
    static kCGImageSourceCreateThumbnailFromImageAlways: Ref;
    static kCGImageSourceCreateThumbnailWithTransform: Ref;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGImageGetWidth(image: Ref) -> usize;
    fn CGImageGetHeight(image: Ref) -> usize;
    fn CGImageRelease(image: Ref);
    fn CGColorSpaceCreateDeviceRGB() -> Ref;
    fn CGColorSpaceRelease(space: Ref);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: Ref,
        bitmap_info: u32,
    ) -> Ref;
    fn CGContextDrawImage(context: Ref, rect: CGRect, image: Ref);
    fn CGContextRelease(context: Ref);
}

/// `kCFNumberSInt64Type`.
const SINT64: isize = 4;
/// `kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big`: bytes R, G, B, A.
const RGBA: u32 = 1 | (4 << 12);

/// The picture in `bytes` as RGBA, its longer side at most `max_side`; `None` if ImageIO cannot
/// read it either.
pub fn decode(bytes: &[u8], max_side: u32) -> Option<image::RgbaImage> {
    if bytes.is_empty() {
        return None;
    }
    // SAFETY: CoreFoundation, ImageIO and CoreGraphics calls with the objects they return,
    // each released once below; the bitmap context draws into `px`, which outlives it.
    unsafe {
        let data = CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize);
        if data.is_null() {
            return None;
        }
        let source = CGImageSourceCreateWithData(data, std::ptr::null());
        CFRelease(data);
        if source.is_null() {
            return None;
        }
        let side = i64::from(max_side.max(1));
        let side = CFNumberCreate(std::ptr::null(), SINT64, (&raw const side).cast());
        let keys = [
            kCGImageSourceThumbnailMaxPixelSize,
            kCGImageSourceCreateThumbnailFromImageAlways,
            kCGImageSourceCreateThumbnailWithTransform,
        ];
        let values = [side, kCFBooleanTrue, kCFBooleanTrue];
        let options = CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            keys.len() as isize,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        );
        CFRelease(side);
        let thumb = CGImageSourceCreateThumbnailAtIndex(source, 0, options);
        CFRelease(options);
        CFRelease(source);
        if thumb.is_null() {
            return None;
        }
        let (w, h) = (CGImageGetWidth(thumb), CGImageGetHeight(thumb));
        if w == 0 || h == 0 {
            CGImageRelease(thumb);
            return None;
        }
        let mut px = vec![0u8; w * h * 4];
        let space = CGColorSpaceCreateDeviceRGB();
        let context = CGBitmapContextCreate(px.as_mut_ptr().cast(), w, h, 8, w * 4, space, RGBA);
        CGColorSpaceRelease(space);
        if context.is_null() {
            CGImageRelease(thumb);
            return None;
        }
        let rect = CGRect {
            x: 0.0,
            y: 0.0,
            w: w as f64,
            h: h as f64,
        };
        CGContextDrawImage(context, rect, thumb);
        CGContextRelease(context);
        CGImageRelease(thumb);
        image::RgbaImage::from_raw(w as u32, h as u32, px)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_a_heic_photo_the_image_crate_cannot() {
        let dir = std::env::temp_dir().join(format!("kumo-heic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("a.png");
        let heic = dir.join("a.heic");
        let mut img = image::RgbaImage::new(400, 200);
        for (x, _, p) in img.enumerate_pixels_mut() {
            *p = if x < 200 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            };
        }
        img.save(&png).unwrap();
        let made = std::process::Command::new("sips")
            .args(["-s", "format", "heic"])
            .arg(&png)
            .arg("--out")
            .arg(&heic)
            .output();
        if !made.is_ok_and(|o| o.status.success()) {
            return; // No sips (or no HEIC encoder): nothing to check here.
        }
        let bytes = std::fs::read(&heic).unwrap();
        assert!(
            image::load_from_memory(&bytes).is_err(),
            "the image crate reads HEIC now"
        );
        let out = super::decode(&bytes, 100).expect("ImageIO reads HEIC");
        assert_eq!((out.width(), out.height()), (100, 50));
        let left = out.get_pixel(10, 25);
        let right = out.get_pixel(90, 25);
        assert!(left[0] > 200 && left[2] < 60, "{left:?}");
        assert!(right[2] > 200 && right[0] < 60, "{right:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every format macOS can write is shown: the image crate's own, or ImageIO's.
    #[test]
    fn pictures_of_many_formats_decode() {
        let dir = std::env::temp_dir().join(format!("kumo-formats-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("a.png");
        image::RgbaImage::from_pixel(300, 150, image::Rgba([0, 160, 0, 255]))
            .save(&png)
            .unwrap();
        for format in [
            "heic", "tiff", "bmp", "jpeg", "gif", "jp2", "ico", "psd", "pdf",
        ] {
            let out = dir.join(format!("a.{format}"));
            let made = std::process::Command::new("sips")
                .args(["-s", "format", format])
                .arg(&png)
                .arg("--out")
                .arg(&out)
                .output();
            if !made.is_ok_and(|o| o.status.success()) {
                continue;
            }
            let bytes = std::fs::read(&out).unwrap();
            let img = crate::images::decode_scaled(&bytes, (200, 200))
                .unwrap_or_else(|e| panic!("{format}: {e}"));
            let p = img.get_pixel(img.width() / 2, img.height() / 2);
            assert!(p[1] > 120 && p[0] < 60, "{format}: {p:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

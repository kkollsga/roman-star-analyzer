use std::ffi::c_void;

const TJPF_RGB: i32 = 0;

extern "C" {
    fn tjInitDecompress() -> *mut c_void;
    fn tjDecompressHeader3(
        handle: *mut c_void,
        jpeg_buf: *const u8,
        jpeg_size: u64,
        width: *mut i32,
        height: *mut i32,
        jpeg_subsamp: *mut i32,
        jpeg_colorspace: *mut i32,
    ) -> i32;
    fn tjDecompress2(
        handle: *mut c_void,
        jpeg_buf: *const u8,
        jpeg_size: u64,
        dst_buf: *mut u8,
        width: i32,
        pitch: i32,
        height: i32,
        pixel_format: i32,
        flags: i32,
    ) -> i32;
    fn tjDestroy(handle: *mut c_void) -> i32;
}

/// Safe RAII wrapper around a per-thread `libturbojpeg` decompressor handle.
pub struct TjDecompressor(*mut c_void);

impl Default for TjDecompressor {
    fn default() -> Self {
        Self::new()
    }
}

impl TjDecompressor {
    pub fn new() -> Self {
        let h = unsafe { tjInitDecompress() };
        assert!(!h.is_null(), "tjInitDecompress failed");
        Self(h)
    }

    /// Decodes a JPEG byte slice into packed 8-bit RGB (`TJPF_RGB`, exact default IDCT flags).
    pub fn decode_rgb(&mut self, jpg: &[u8], out_rgb: &mut Vec<u8>) -> Option<(usize, usize)> {
        let mut w: i32 = 0;
        let mut h: i32 = 0;
        let mut subsamp: i32 = 0;
        let mut colorspace: i32 = 0;

        let rc = unsafe {
            tjDecompressHeader3(
                self.0,
                jpg.as_ptr(),
                jpg.len() as u64,
                &mut w,
                &mut h,
                &mut subsamp,
                &mut colorspace,
            )
        };
        if rc != 0 || w <= 0 || h <= 0 {
            return None;
        }

        let wu = w as usize;
        let hu = h as usize;
        let needed = wu * hu * 3;
        if out_rgb.len() < needed {
            out_rgb.resize(needed, 0);
        }

        let rc2 = unsafe {
            tjDecompress2(
                self.0,
                jpg.as_ptr(),
                jpg.len() as u64,
                out_rgb.as_mut_ptr(),
                w,
                0,
                h,
                TJPF_RGB,
                0,
            )
        };
        if rc2 != 0 {
            return None;
        }
        Some((wu, hu))
    }
}

impl Drop for TjDecompressor {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                tjDestroy(self.0);
            }
        }
    }
}

//! A bounded, short-lived compatible bitmap for one complete control repaint.
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, HBITMAP, HDC,
    HGDIOBJ, SRCCOPY, SelectObject,
};

pub(super) struct Frame {
    pub(super) dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    width: i32,
    height: i32,
}

impl Frame {
    pub(super) unsafe fn new(target: HDC, width: i32, height: i32) -> Option<Self> {
        // SAFETY: Private GDI objects; a bitmap is always deselected before
        // deletion. Bound transient storage to 16M pixels (normally 64 MiB).
        unsafe {
            if target.is_null()
                || width <= 0
                || height <= 0
                || u64::from(width as u32) * u64::from(height as u32) > 16_777_216
            {
                return None;
            }
            let dc = CreateCompatibleDC(target);
            if dc.is_null() {
                return None;
            }
            let bitmap = CreateCompatibleBitmap(target, width, height);
            if bitmap.is_null() {
                DeleteDC(dc);
                return None;
            }
            let previous = SelectObject(dc, bitmap);
            if previous.is_null() || previous as isize == -1 {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return None;
            }
            Some(Self {
                dc,
                bitmap,
                previous,
                width,
                height,
            })
        }
    }

    pub(super) unsafe fn present(&self, target: HDC, x: i32, y: i32) -> bool {
        // SAFETY: The caller finished the entire frame and lends the live target
        // DC. BitBlt respects its update clip without changing its selections.
        unsafe {
            BitBlt(
                target,
                x,
                y,
                self.width,
                self.height,
                self.dc,
                0,
                0,
                SRCCOPY,
            ) != 0
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: Only this frame owns the DC/bitmap and previous selection.
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

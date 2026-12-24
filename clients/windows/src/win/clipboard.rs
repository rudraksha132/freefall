//! Win32 clipboard image writer (`copy X Y W H`): writes both `"PNG"` and `CF_DIB`.

use std::ptr::{copy_nonoverlapping, null};
use std::time::Duration;

use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_DIB;
use windows::core::w;

struct ClipboardGuard;

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

pub fn copy_png(png: &[u8]) -> Result<(), String> {
    if png.is_empty() {
        return Err("bad_command: copy came without a picture".into());
    }
    let dib = png_to_dib(png)?;

    let png_fmt = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    if png_fmt == 0 {
        return Err("clipboard: RegisterClipboardFormatW(PNG) failed".into());
    }

    open_clipboard_retry()?;
    let _guard = ClipboardGuard;

    unsafe {
        EmptyClipboard().map_err(|e| format!("clipboard: EmptyClipboard failed: {e}"))?;
    }
    set_clipboard_bytes(png_fmt, png)?;
    set_clipboard_bytes(CF_DIB.0 as u32, &dib)?;
    Ok(())
}

fn png_to_dib(png: &[u8]) -> Result<Vec<u8>, String> {
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("clipboard: WIC factory failed: {e}"))?;
        let stream = factory
            .CreateStream()
            .map_err(|e| format!("clipboard: WIC CreateStream failed: {e}"))?;
        stream
            .InitializeFromMemory(png)
            .map_err(|e| format!("clipboard: invalid PNG stream: {e}"))?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, null(), WICDecodeMetadataCacheOnDemand)
            .map_err(|e| format!("clipboard: invalid PNG image: {e}"))?;
        let frame = decoder
            .GetFrame(0)
            .map_err(|e| format!("clipboard: missing PNG frame: {e}"))?;

        let mut width = 0u32;
        let mut height = 0u32;
        frame
            .GetSize(&mut width, &mut height)
            .map_err(|e| format!("clipboard: GetSize failed: {e}"))?;
        if width == 0 || height == 0 {
            return Err("bad_command: copy image has zero dimensions".into());
        }

        let stride = width.checked_mul(4).ok_or("bad_command: copy image is too wide")?;
        let pixel_bytes = (stride as usize)
            .checked_mul(height as usize)
            .ok_or("bad_command: copy image is too large")?;

        let converter = factory
            .CreateFormatConverter()
            .map_err(|e| format!("clipboard: WIC converter failed: {e}"))?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(|e| format!("clipboard: pixel conversion failed: {e}"))?;

        let mut bgra = vec![0u8; pixel_bytes];
        converter
            .CopyPixels(null(), stride, &mut bgra)
            .map_err(|e| format!("clipboard: CopyPixels failed: {e}"))?;

        let hdr_size = std::mem::size_of::<BITMAPINFOHEADER>();
        let hdr = BITMAPINFOHEADER {
            biSize: hdr_size as u32,
            biWidth: width as i32,
            biHeight: height as i32, // Positive height => bottom-up DIB for maximum compatibility.
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: pixel_bytes as u32,
            ..Default::default()
        };

        let mut dib = vec![0u8; hdr_size + pixel_bytes];
        copy_nonoverlapping(
            (&hdr as *const BITMAPINFOHEADER).cast::<u8>(),
            dib.as_mut_ptr(),
            hdr_size,
        );
        let row_bytes = stride as usize;
        let pixels_out = &mut dib[hdr_size..];
        for y in 0..height as usize {
            let src_row = (height as usize - 1 - y) * row_bytes;
            let dst_row = y * row_bytes;
            pixels_out[dst_row..dst_row + row_bytes].copy_from_slice(&bgra[src_row..src_row + row_bytes]);
        }
        Ok(dib)
    }
}

fn open_clipboard_retry() -> Result<(), String> {
    let mut last_err = String::new();
    for attempt in 0..10 {
        match unsafe { OpenClipboard(Some(HWND::default())) } {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = e.to_string();
                if attempt < 9 {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }
    Err(format!("clipboard: OpenClipboard failed: {last_err}"))
}

fn set_clipboard_bytes(format: u32, bytes: &[u8]) -> Result<(), String> {
    unsafe {
        let hmem: HGLOBAL =
            GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| format!("clipboard: GlobalAlloc failed: {e}"))?;
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let _ = windows::Win32::Foundation::GlobalFree(Some(hmem));
            return Err("clipboard: GlobalLock failed".into());
        }
        copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), bytes.len());
        let _ = GlobalUnlock(hmem);

        if SetClipboardData(format, Some(HANDLE(hmem.0))).is_err() {
            let _ = windows::Win32::Foundation::GlobalFree(Some(hmem));
            return Err(format!("clipboard: SetClipboardData({format}) failed"));
        }
    }
    Ok(())
}

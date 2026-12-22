//! PNG files through the Windows Imaging Component.

use std::path::Path;
use std::sync::Once;

use windows::core::{Interface, Result, HSTRING};
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppRGBA,
    IWICBitmapSource, IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapEncoderNoCache, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CoIncrementMTAUsage, CLSCTX_INPROC_SERVER};

fn factory() -> Result<IWICImagingFactory> {
    // COM for whichever thread asks, without choosing an apartment for it.
    static COM: Once = Once::new();
    COM.call_once(|| unsafe {
        let _ = CoIncrementMTAUsage();
    });
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

fn convert(f: &IWICImagingFactory, from: &IWICBitmapSource, to: &windows::core::GUID) -> Result<IWICBitmapSource> {
    unsafe {
        let c = f.CreateFormatConverter()?;
        c.Initialize(from, to, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        c.cast()
    }
}

/// Writes straight RGBA pixels.
pub fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) -> Result<()> {
    unsafe {
        let f = factory()?;
        let picture = f.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppRGBA, w * 4, rgba)?;
        let stream = f.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(path), GENERIC_WRITE.0)?;
        let encoder = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.expect("CreateNewFrame succeeded");
        frame.Initialize(None)?;
        frame.SetSize(w, h)?;
        let mut format = GUID_WICPixelFormat32bppBGRA;
        frame.SetPixelFormat(&mut format)?;
        frame.WriteSource(&convert(&f, &picture.cast()?, &format)?, std::ptr::null())?;
        frame.Commit()?;
        encoder.Commit()
    }
}

/// Reads any PNG as straight RGBA: width, height, pixels.
pub fn read_png(path: &Path) -> Result<(u32, u32, Vec<u8>)> {
    unsafe {
        let f = factory()?;
        let decoder = f.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let picture = convert(&f, &decoder.GetFrame(0)?.cast()?, &GUID_WICPixelFormat32bppRGBA)?;
        let (mut w, mut h) = (0, 0);
        picture.GetSize(&mut w, &mut h)?;
        let mut rgba = vec![0; w as usize * h as usize * 4];
        picture.CopyPixels(std::ptr::null(), w * 4, &mut rgba)?;
        Ok((w, h, rgba))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_comes_back_as_it_was() {
        // Every alpha, colour under alpha 0 included.
        let rgba: Vec<u8> = (0..=255u8).flat_map(|i| [i, 255 - i, i.wrapping_mul(7), i]).collect();
        let path = std::env::temp_dir().join(format!("whisker-wic-{}-é.png", std::process::id()));
        write_png(&path, 32, 8, &rgba).unwrap();
        assert_eq!(read_png(&path).unwrap(), (32, 8, rgba));
        std::fs::remove_file(&path).unwrap();
        assert!(read_png(&path).is_err());
    }
}

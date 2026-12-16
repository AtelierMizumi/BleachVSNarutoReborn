use std::io::Cursor;

use jpeg_encoder::{ColorType, Encoder};
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use crate::RuntimeError;

/// Encodes an RGBA8 frame (`width * height * 4` bytes) into baseline JPEG.
pub fn encode_rgba_jpeg(
    rgba: &[u8],
    width: u16,
    height: u16,
    quality: u8,
) -> Result<Vec<u8>, RuntimeError> {
    let expected = width as usize * height as usize * 4;
    if rgba.len() != expected {
        return Err(RuntimeError::Codec(format!(
            "RGBA length {} does not match {}x{}x4 ({expected})",
            rgba.len(),
            width,
            height
        )));
    }
    let mut out = Vec::with_capacity(64 * 1024);
    let encoder = Encoder::new(&mut out, quality.clamp(30, 98));
    encoder
        .encode(rgba, width, height, ColorType::Rgba)
        .map_err(|e| RuntimeError::Codec(format!("JPEG encode failed: {e}")))?;
    Ok(out)
}

/// Decodes a JPEG frame directly into RGBA8 pixels plus `(width, height)`.
pub fn decode_jpeg_rgba(jpeg: &[u8]) -> Result<(Vec<u8>, u16, u16), RuntimeError> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(Cursor::new(jpeg), options);
    let pixels = decoder
        .decode()
        .map_err(|e| RuntimeError::Codec(format!("JPEG decode failed: {e:?}")))?;
    let info = decoder
        .info()
        .ok_or_else(|| RuntimeError::Codec("missing JPEG header info after decode".into()))?;
    Ok((pixels, info.width, info.height))
}

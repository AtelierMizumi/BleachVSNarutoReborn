use std::io::Cursor;

use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use crate::RuntimeError;

/// Returns the JPEG chroma subsampling ratio string used for a given quality level.
pub const fn chroma_label_for_quality(quality: u8) -> &'static str {
    if quality >= 90 {
        "4:4:4"
    } else if quality >= 75 {
        "4:2:2"
    } else {
        "4:2:0"
    }
}

/// Encodes an RGBA8 frame (`width * height * 4` bytes) into baseline JPEG, reusing
/// `out` so streaming encoder threads avoid per-frame heap allocations.
pub fn encode_rgba_jpeg_into(
    rgba: &[u8],
    width: u16,
    height: u16,
    quality: u8,
    out: &mut Vec<u8>,
) -> Result<(), RuntimeError> {
    let expected = width as usize * height as usize * 4;
    if rgba.len() != expected {
        return Err(RuntimeError::Codec(format!(
            "RGBA length {} does not match {}x{}x4 ({expected})",
            rgba.len(),
            width,
            height
        )));
    }
    let q = quality.clamp(30, 98);
    out.clear();
    let mut encoder = Encoder::new(&mut *out, q);
    let sampling = if q >= 90 {
        SamplingFactor::R_4_4_4
    } else if q >= 75 {
        SamplingFactor::R_4_2_2
    } else {
        SamplingFactor::R_4_2_0
    };
    encoder.set_sampling_factor(sampling);
    encoder
        .encode(rgba, width, height, ColorType::Rgba)
        .map_err(|e| RuntimeError::Codec(format!("JPEG encode failed: {e}")))?;
    Ok(())
}

/// Encodes an RGBA8 frame (`width * height * 4` bytes) into baseline JPEG with
/// adaptive chroma subsampling (`4:4:4` at >=90, `4:2:2` at 75..=89, `4:2:0` below 75).
pub fn encode_rgba_jpeg(
    rgba: &[u8],
    width: u16,
    height: u16,
    quality: u8,
) -> Result<Vec<u8>, RuntimeError> {
    let mut out = Vec::with_capacity(64 * 1024);
    encode_rgba_jpeg_into(rgba, width, height, quality, &mut out)?;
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

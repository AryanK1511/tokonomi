use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::Cursor;

pub(crate) const PNG_LIMIT: usize = 64 * 1024;
const DATA_PREFIX: &str = "data:image/png;base64,";

pub(crate) fn data_url(bytes: &[u8]) -> String {
    format!("{DATA_PREFIX}{}", STANDARD.encode(bytes))
}

pub(crate) fn decode_icon(value: &str) -> Option<String> {
    if value.len() > DATA_PREFIX.len() + PNG_LIMIT.div_ceil(3) * 4 {
        return None;
    }
    let bytes = STANDARD.decode(value.strip_prefix(DATA_PREFIX)?).ok()?;
    clean_png(&bytes)
}

// Decode one bounded raster and discard ancillary chunks (including text, EXIF and profiles).
pub(crate) fn clean_png(bytes: &[u8]) -> Option<String> {
    if bytes.len() > PNG_LIMIT {
        return None;
    }
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: 8 * 1024 * 1024,
    });
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    if reader.info().animation_control.is_some()
        || reader.info().width > 1024
        || reader.info().height > 1024
    {
        return None;
    }
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut pixels).ok()?;
    reader.finish().ok()?;
    let mut clean = Vec::new();
    let mut encoder = png::Encoder::new(&mut clean, info.width, info.height);
    encoder.set_color(info.color_type);
    encoder.set_depth(info.bit_depth);
    encoder
        .write_header()
        .ok()?
        .write_image_data(&pixels[..info.buffer_size()])
        .ok()?;
    (clean.len() <= PNG_LIMIT).then(|| data_url(&clean))
}

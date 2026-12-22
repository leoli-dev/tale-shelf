//! 只解码符合限制的位图，重新编码成不含元数据的 WebP。
use image::{
    codecs::webp::WebPEncoder, DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader,
    Limits,
};
use std::io::Cursor;

pub(crate) const MAX_UPLOAD_BYTES: usize = 10 * 1024 * 1024;
const MAX_EDGE: u32 = 8192;
const MAX_PIXELS: u64 = 25_000_000;
pub(crate) const THUMBNAIL_EDGE: u32 = 320;
pub(crate) const DISPLAY_EDGE: u32 = 1200;

#[derive(Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Error {
    Format = 1,
    Invalid,
    Dimensions,
    Unavailable,
}

pub(crate) struct Variant {
    pub width: u32,
    pub height: u32,
    pub webp: Vec<u8>,
}

pub(crate) struct CoverImage {
    pub thumbnail: Variant,
    pub display: Variant,
}

fn check_dimensions(width: u32, height: u32) -> Result<(), Error> {
    if width == 0 || height == 0 {
        return Err(Error::Invalid);
    }
    if width > MAX_EDGE || height > MAX_EDGE || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(Error::Dimensions);
    }
    Ok(())
}

fn decode_error(error: ImageError) -> Error {
    match error {
        ImageError::Limits(limit)
            if limit.kind() == image::error::LimitErrorKind::DimensionError =>
        {
            Error::Dimensions
        }
        _ => Error::Invalid,
    }
}

fn le24(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0])
}

fn webp_chunk<'a>(tail: &mut &'a [u8]) -> Result<(&'a [u8; 4], &'a [u8]), Error> {
    let (header, rest) = tail.split_at_checked(8).ok_or(Error::Invalid)?;
    let size = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    let (data, rest) = rest.split_at_checked(size).ok_or(Error::Invalid)?;
    *tail = if size.is_multiple_of(2) {
        rest
    } else {
        rest.strip_prefix(&[0]).ok_or(Error::Invalid)?
    };
    Ok((header[..4].try_into().unwrap(), data))
}

fn webp_frame(tag: &[u8; 4], data: &[u8]) -> Result<((u32, u32), bool), Error> {
    let (width, height, alpha) = match tag {
        b"VP8 " => {
            let header = data.get(..10).ok_or(Error::Invalid)?;
            let frame_tag = le24(&header[..3]);
            let partition = (frame_tag >> 5) as usize;
            if frame_tag & 1 != 0
                || (frame_tag >> 1) & 7 > 3
                || frame_tag & 0x10 == 0
                || &header[3..6] != b"\x9d\x01\x2a"
                || partition == 0
                || partition > data.len() - 10
            {
                return Err(Error::Invalid);
            }
            let width = u16::from_le_bytes([header[6], header[7]]) & 0x3fff;
            let height = u16::from_le_bytes([header[8], header[9]]) & 0x3fff;
            (u32::from(width), u32::from(height), false)
        }
        b"VP8L" => {
            let header = data.strip_prefix(&[0x2f]).ok_or(Error::Invalid)?;
            let bits = u32::from_le_bytes(header.first_chunk().copied().ok_or(Error::Invalid)?);
            if bits >> 29 != 0 || header.len() == 4 {
                return Err(Error::Invalid);
            }
            (
                1 + (bits & 0x3fff),
                1 + ((bits >> 14) & 0x3fff),
                bits & (1 << 28) != 0,
            )
        }
        _ => return Err(Error::Invalid),
    };
    check_dimensions(width, height)?;
    Ok(((width, height), alpha))
}

fn check_webp_alpha(data: &[u8], canvas: (u32, u32)) -> Result<(), Error> {
    let (&header, data) = data.split_first().ok_or(Error::Invalid)?;
    if header & 0xc0 != 0 || (header >> 4) & 3 > 1 {
        return Err(Error::Invalid);
    }
    match header & 3 {
        0 if data.len() == (canvas.0 * canvas.1) as usize => Ok(()),
        1 if !data.is_empty() => Ok(()),
        _ => Err(Error::Invalid),
    }
}

// Match the decoder's exact dispatch before it is constructed. In particular,
// ANMF can populate its image-chunk map even when VP8X says the image is static.
fn check_webp(input: &[u8]) -> Result<(u32, u32), Error> {
    let (riff, mut tail) = input.split_at_checked(12).ok_or(Error::Invalid)?;
    let size = u32::from_le_bytes(riff[4..8].try_into().unwrap()) as usize;
    if &riff[..4] != b"RIFF" || &riff[8..] != b"WEBP" || size != input.len() - 8 {
        return Err(Error::Invalid);
    }
    let (tag, header) = webp_chunk(&mut tail)?;
    if tag != b"VP8X" {
        if !tail.is_empty() {
            return Err(Error::Invalid);
        }
        return webp_frame(tag, header).map(|(dimensions, _)| dimensions);
    }

    if header.len() != 10 || header[0] & 0xc1 != 0 || header[1..4] != [0, 0, 0] {
        return Err(Error::Invalid);
    }
    const ICC: u8 = 0x20;
    const ALPHA: u8 = 0x10;
    const EXIF: u8 = 0x08;
    const XMP: u8 = 0x04;
    const ANIMATION: u8 = 0x02;
    let flags = header[0];
    if flags & ANIMATION != 0 {
        return Err(Error::Format);
    }
    let canvas = (1 + le24(&header[4..7]), 1 + le24(&header[7..10]));
    check_dimensions(canvas.0, canvas.1)?;

    let mut image = false;
    let mut seen = 0;
    while !tail.is_empty() {
        let (tag, data) = webp_chunk(&mut tail)?;
        let pending_alpha = !image && seen & ALPHA != 0;
        if pending_alpha && tag != b"VP8 " {
            return Err(Error::Invalid);
        }
        let feature = match tag {
            b"VP8 " | b"VP8L" if !image => {
                let (dimensions, lossless_alpha) = webp_frame(tag, data)?;
                if dimensions != canvas {
                    return Err(Error::Invalid);
                }
                image = true;
                if lossless_alpha {
                    ALPHA
                } else {
                    continue;
                }
            }
            b"ALPH" if !image => {
                check_webp_alpha(data, canvas)?;
                ALPHA
            }
            b"ICCP" if !image => ICC,
            b"EXIF" => EXIF,
            b"XMP " => XMP,
            _ => return Err(Error::Invalid),
        };
        if data.is_empty() || flags & feature == 0 || seen & feature != 0 {
            return Err(Error::Invalid);
        }
        seen |= feature;
    }
    if !image || seen != flags {
        return Err(Error::Invalid);
    }
    Ok(canvas)
}

fn check_png(input: &[u8]) -> Result<(), Error> {
    let header = input.get(8..24).ok_or(Error::Invalid)?;
    if &header[..8] != b"\0\0\0\rIHDR" {
        return Err(Error::Invalid);
    }
    let width = u32::from_be_bytes(header[8..12].try_into().unwrap());
    let height = u32::from_be_bytes(header[12..16].try_into().unwrap());
    check_dimensions(width, height)?;
    let mut tail = &input[8..];
    loop {
        let (header, rest) = tail.split_at_checked(8).ok_or(Error::Invalid)?;
        let size = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        tail = rest
            .get(size..)
            .and_then(|rest| rest.get(4..))
            .ok_or(Error::Invalid)?;
        match &header[4..8] {
            b"acTL" | b"fcTL" | b"fdAT" => return Err(Error::Format),
            b"IEND" if size == 0 && tail.is_empty() => return Ok(()),
            b"IEND" => return Err(Error::Invalid),
            _ => {}
        }
    }
}

fn encode(image: DynamicImage) -> Result<Variant, Error> {
    let mut webp = Vec::new();
    let (width, height) = (image.width(), image.height());
    let encoder = WebPEncoder::new_lossless(&mut webp);
    if image.has_alpha() {
        encoder.encode(
            &image.into_rgba8(),
            width,
            height,
            image::ExtendedColorType::Rgba8,
        )
    } else {
        encoder.encode(
            &image.into_rgb8(),
            width,
            height,
            image::ExtendedColorType::Rgb8,
        )
    }
    .map_err(|_| Error::Unavailable)?;
    Ok(Variant {
        width,
        height,
        webp,
    })
}

pub(crate) fn process(input: &[u8]) -> Result<CoverImage, Error> {
    let format = image::guess_format(input).map_err(|_| Error::Format)?;
    let webp_dimensions = match format {
        ImageFormat::Jpeg => None,
        ImageFormat::Png => {
            check_png(input)?;
            None
        }
        ImageFormat::WebP => Some(check_webp(input)?),
        _ => return Err(Error::Format),
    };
    let mut reader = ImageReader::with_format(Cursor::new(input), format);
    let mut limits = Limits::no_limits();
    limits.max_image_width = Some(MAX_EDGE);
    limits.max_image_height = Some(MAX_EDGE);
    // png applies this to its own allocations. The worker's OS limits also
    // cover the output buffer and JPEG/WebP decoder allocations.
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(decode_error)?;
    let (width, height) = decoder.dimensions();
    if webp_dimensions.is_some_and(|dimensions| dimensions != (width, height)) {
        return Err(Error::Invalid);
    }
    check_dimensions(width, height)?;
    // The largest accepted output buffer is 16-bit RGBA at MAX_PIXELS.
    if decoder.total_bytes() > MAX_PIXELS * 8 {
        return Err(Error::Dimensions);
    }
    let orientation = decoder.orientation().map_err(decode_error)?;
    let pixels = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    // Square bounds are invariant under EXIF transforms. Resize before rotating
    // to avoid making a second full-size source buffer for a 90-degree rotation.
    let mut display = if width.max(height) > DISPLAY_EDGE {
        pixels.thumbnail(DISPLAY_EDGE, DISPLAY_EDGE)
    } else {
        pixels
    };
    display.apply_orientation(orientation);
    let thumbnail = if display.width().max(display.height()) > THUMBNAIL_EDGE {
        encode(display.thumbnail(THUMBNAIL_EDGE, THUMBNAIL_EDGE))?
    } else {
        let encoded = encode(display)?;
        return Ok(CoverImage {
            thumbnail: Variant {
                webp: encoded.webp.clone(),
                ..encoded
            },
            display: encoded,
        });
    };
    Ok(CoverImage {
        thumbnail,
        display: encode(display)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{
        codecs::{jpeg::JpegEncoder, png::PngEncoder},
        ImageEncoder, Rgb, RgbImage,
    };

    #[test]
    fn cover_formats_apply_exif_and_strip_metadata() {
        // A minimal TIFF IFD with orientation 6 (rotate clockwise).
        let exif = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let pixels = RgbImage::from_fn(640, 80, |x, _| {
            if x < 320 {
                Rgb([230, 0, 0])
            } else {
                Rgb([0, 0, 230])
            }
        });
        fn oriented(encoder: impl ImageEncoder, exif: &[u8], pixels: &RgbImage) {
            let mut encoder = encoder;
            encoder.set_exif_metadata(exif.to_vec()).unwrap();
            encoder
                .write_image(pixels, 640, 80, image::ExtendedColorType::Rgb8)
                .unwrap();
        }
        for format in [ImageFormat::Jpeg, ImageFormat::Png, ImageFormat::WebP] {
            let mut bytes = Vec::new();
            match format {
                ImageFormat::Jpeg => oriented(JpegEncoder::new(&mut bytes), exif, &pixels),
                ImageFormat::Png => oriented(PngEncoder::new(&mut bytes), exif, &pixels),
                ImageFormat::WebP => oriented(WebPEncoder::new_lossless(&mut bytes), exif, &pixels),
                _ => unreachable!(),
            }
            let cover = process(&bytes).unwrap();
            for (variant, dimensions) in [(cover.display, (80, 640)), (cover.thumbnail, (40, 320))]
            {
                let mut decoder =
                    image::codecs::webp::WebPDecoder::new(Cursor::new(&variant.webp)).unwrap();
                assert_eq!(decoder.dimensions(), dimensions, "{format:?}");
                assert_eq!(decoder.exif_metadata().unwrap(), None);
                assert_eq!(decoder.icc_profile().unwrap(), None);
                assert_eq!(decoder.xmp_metadata().unwrap(), None);
                let image = DynamicImage::from_decoder(decoder).unwrap().into_rgb8();
                assert!(image.get_pixel(0, 0)[0] > 200);
                assert!(image.get_pixel(0, dimensions.1 - 1)[2] > 200);
            }
        }
    }

    #[test]
    fn cover_bounds_reject_oversize_headers_and_truncated_chunks() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        for (width, height, error) in [
            (8193_u32, 1_u32, Error::Dimensions),
            (5001, 5000, Error::Dimensions),
            (5000, 5000, Error::Invalid), // Within the pixel bound, but lacks pixel data.
        ] {
            png.truncate(16);
            png.extend_from_slice(&width.to_be_bytes());
            png.extend_from_slice(&height.to_be_bytes());
            assert_eq!(process(&png).err(), Some(error));
        }
        assert_eq!(process(b"GIF89a").err(), Some(Error::Format));
    }

    #[test]
    fn cover_webp_checks_static_canvas_and_container_shape() {
        fn riff(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
            let mut data = b"RIFF\0\0\0\0WEBP".to_vec();
            for (tag, payload) in chunks {
                data.extend(*tag);
                data.extend((payload.len() as u32).to_le_bytes());
                data.extend(*payload);
                if !payload.len().is_multiple_of(2) {
                    data.push(0);
                }
            }
            let size = (data.len() - 8) as u32;
            data[4..8].copy_from_slice(&size.to_le_bytes());
            data
        }
        let mut simple = Vec::new();
        WebPEncoder::new_lossless(&mut simple)
            .write_image(
                &[21, 42, 61].repeat(8),
                4,
                2,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        assert_eq!(check_webp(&simple), Ok((4, 2)));
        let frame = webp_chunk(&mut &simple[12..]).unwrap();
        let canvas = [0, 0, 0, 0, 3, 0, 0, 1, 0, 0];
        let mut wrong_canvas = canvas;
        wrong_canvas[4] = 4;
        let mut missing_metadata = canvas;
        missing_metadata[0] = 0x08;
        assert_eq!(check_webp(&riff(&[(b"VP8X", &canvas), frame])), Ok((4, 2)));
        for chunks in [
            vec![(b"VP8X", wrong_canvas.as_slice()), frame],
            vec![(b"VP8X", missing_metadata.as_slice()), frame],
            vec![(b"VP8X", canvas.as_slice()), frame, frame],
            vec![(b"VP8X", canvas.as_slice()), (b"UNKN", b"custom"), frame],
            vec![(b"VP8X", canvas.as_slice())],
            vec![frame, (b"UNKN", b"custom")],
        ] {
            assert_eq!(check_webp(&riff(&chunks)), Err(Error::Invalid));
        }
        assert_eq!(check_webp(&simple[..simple.len() - 1]), Err(Error::Invalid));
        let mut bad_padding = riff(&[(b"UNKN", b"a")]);
        *bad_padding.last_mut().unwrap() = 1;
        assert_eq!(webp_chunk(&mut &bad_padding[12..]), Err(Error::Invalid));
    }
}

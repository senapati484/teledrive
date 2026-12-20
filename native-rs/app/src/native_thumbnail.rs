//! Bounded still-image decoding for the opt-in native Windows client.
//! Uses image 0.25.10 with its PNG and JPEG codecs only. No executable,
//! remote connection, archive, document or embedded thumbnail is opened.
use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, codecs::png::PngDecoder,
    metadata::Orientation,
};
use re_teledrive_catalog::TeleFile;
use std::io::Cursor;

const MAX_ENCODED: u64 = 8 * 1024 * 1024;
const MAX_AXIS: u32 = 4096;
const MAX_AREA: u64 = 12_000_000;
const MAX_DECODED: u64 = 48 * 1024 * 1024;
const DECODER_LIMIT: u64 = 64 * 1024 * 1024;
const MAX_THUMB: u32 = 128;

/// A tightly packed, top-down 32-bit image. Length is width * height * 4.
/// Pixels are B, G, R, A, with color channels already premultiplied by alpha.
/// Both dimensions are in 1..=128. Intended for native source-alpha blits.
#[derive(Debug, PartialEq, Eq)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl Thumbnail {
    /// Cheap catalog-only gate for callers selecting visible candidates.
    /// The session still checks offline mode, folders, encryption, file
    /// integrity and the actual decoder format and dimensions.
    pub fn may_decode(name: &str, mime: &str, size: u64) -> bool {
        candidate_format(name, mime, size).is_some()
    }
}

pub(super) fn eligible(item: &TeleFile) -> Option<ImageFormat> {
    if item.is_dir()
        || item.is_encrypted()
        || item.0.get("enc").is_some_and(|value| !value.is_null())
    {
        return None;
    }
    candidate_format(item.name(), item.mime(), item.number("size"))
}

fn candidate_format(name: &str, mime: &str, size: u64) -> Option<ImageFormat> {
    if !(1..=MAX_ENCODED).contains(&size) {
        return None;
    }
    match mime {
        "image/png" => Some(ImageFormat::Png),
        "image/jpeg" | "image/jpg" => Some(ImageFormat::Jpeg),
        "" | "application/octet-stream" => {
            let (_, ext) = name.rsplit_once('.')?;
            if ext.eq_ignore_ascii_case("png") {
                Some(ImageFormat::Png)
            } else if ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg") {
                Some(ImageFormat::Jpeg)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_AXIS);
    limits.max_image_height = Some(MAX_AXIS);
    // Allocation limits are non-strict for codecs that don't support them.
    // Also enforce the exact buffer size/area explicitly before pixel decode.
    limits.max_alloc = Some(DECODER_LIMIT);
    limits
}

fn valid_dimensions(w: u32, h: u32) -> bool {
    w > 0 && h > 0 && w <= MAX_AXIS && h <= MAX_AXIS && u64::from(w) * u64::from(h) <= MAX_AREA
}

pub(super) fn decode(encoded: &[u8], expected: ImageFormat) -> Option<Thumbnail> {
    if encoded.is_empty()
        || encoded.len() as u64 > MAX_ENCODED
        || !matches!(expected, ImageFormat::Png | ImageFormat::Jpeg)
        || image::guess_format(encoded).ok()? != expected
    {
        return None;
    }
    match expected {
        ImageFormat::Png => {
            // PNG checks the header dimensions before its pixel read. Set
            // decoder limits while constructing it, not after opening it.
            let decoder = PngDecoder::with_limits(Cursor::new(encoded), limits()).ok()?;
            if decoder.is_apng().ok()? {
                return None;
            }
            decode_pixels(decoder)
        }
        ImageFormat::Jpeg => {
            let mut reader = ImageReader::with_format(Cursor::new(encoded), ImageFormat::Jpeg);
            reader.limits(limits());
            decode_pixels(reader.into_decoder().ok()?)
        }
        _ => None,
    }
}

fn decode_pixels(mut decoder: impl ImageDecoder) -> Option<Thumbnail> {
    let (width, height) = decoder.dimensions();
    if !valid_dimensions(width, height) || !(1..=MAX_DECODED).contains(&decoder.total_bytes()) {
        return None;
    }
    // Orientation only touches the bounded thumbnail after resampling; no
    // additional full-sized copy is created to rotate a source image.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut rgba = DynamicImage::from_decoder(decoder).ok()?.into_rgba8();
    for pixel in rgba.pixels_mut() {
        let a = u16::from(pixel.0[3]);
        for c in &mut pixel.0[..3] {
            *c = ((u16::from(*c) * a + 127) / 255) as u8;
        }
    }
    // Filter already-premultiplied pixels so hidden RGB in fully transparent
    // pixels cannot bleed into green, blue, or dark fringes at the edges.
    let source = DynamicImage::ImageRgba8(rgba);
    let mut output = if width > MAX_THUMB || height > MAX_THUMB {
        source.thumbnail(MAX_THUMB, MAX_THUMB)
    } else {
        source
    };
    output.apply_orientation(orientation);
    let (width, height) = (output.width(), output.height());
    let mut bgra = output.into_rgba8().into_raw();
    if !(1..=MAX_THUMB).contains(&width)
        || !(1..=MAX_THUMB).contains(&height)
        || bgra.len() != width as usize * height as usize * 4
    {
        return None;
    }
    for p in bgra.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    Some(Thumbnail {
        width,
        height,
        bgra,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{
        ExtendedColorType, ImageEncoder,
        codecs::{jpeg::JpegEncoder, png::PngEncoder},
    };
    use serde_json::{Value, json};

    fn png(pixels: &[u8], w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(pixels, w, h, ExtendedColorType::Rgba8)
            .unwrap();
        out
    }

    #[test]
    fn thumbnail_png_is_top_down_and_premultiplied_and_never_enlarged() {
        let data = png(
            &[
                100, 80, 60, 128, 25, 60, 170, 255, // top row
                40, 200, 222, 0, 80, 60, 20, 255, // second row
            ],
            2,
            2,
        );
        let t = decode(&data, ImageFormat::Png).unwrap();
        assert_eq!((t.width, t.height), (2, 2));
        assert_eq!(
            t.bgra,
            [
                30, 40, 50, 128, 170, 60, 25, 255, 0, 0, 0, 0, 20, 60, 80, 255
            ],
        );
    }

    #[test]
    fn thumbnail_png_downsampling_does_not_bleed_hidden_color() {
        let data = png(&[255, 0, 0, 255, 0, 0, 255, 0].repeat(256), 256, 2);
        let t = decode(&data, ImageFormat::Png).unwrap();
        assert_eq!((t.width, t.height), (128, 1));
        for px in t.bgra.chunks_exact(4) {
            assert_eq!(px[0..2], [0, 0]);
            assert_eq!(px[2], px[3], "premultiplied red must equal opacity");
            assert!((126..=129).contains(&px[3]));
        }
    }

    #[test]
    fn thumbnail_jpeg_is_bounded_opaque_and_preserves_aspect() {
        let mut data = Vec::new();
        JpegEncoder::new_with_quality(&mut data, 90)
            .encode(
                &[200, 50, 20].repeat(480 * 160),
                480,
                160,
                ExtendedColorType::Rgb8,
            )
            .unwrap();
        let t = decode(&data, ImageFormat::Jpeg).unwrap();
        assert_eq!((t.width, t.height), (128, 43));
        assert_eq!(t.bgra.len(), 128 * 43 * 4);
        for px in t.bgra.chunks_exact(4) {
            assert_eq!(px[3], 255);
            assert!(px[2] > 185 && (35..65).contains(&px[1]) && px[0] < 40);
        }
    }

    #[test]
    fn thumbnail_jpeg_exif_orientation_is_applied_to_the_small_output() {
        let mut data = Vec::new();
        let mut enc = JpegEncoder::new_with_quality(&mut data, 90);
        // Synthetic little-endian TIFF IFD with only orientation 6 (90 degrees).
        enc.set_exif_metadata(vec![
            b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0,
            0,
        ])
        .unwrap();
        enc.encode(
            &[160, 50, 20].repeat(480 * 160),
            480,
            160,
            ExtendedColorType::Rgb8,
        )
        .unwrap();
        let t = decode(&data, ImageFormat::Jpeg).unwrap();
        assert_eq!((t.width, t.height), (43, 128));
    }

    #[test]
    fn thumbnail_rejects_animated_png_even_with_valid_still_first_frame() {
        // Two valid synthetic 1×1 RGBA frames with fcTL + IDAT/fdAT chunks.
        const APNG: &[u8] = &[
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
            8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 8, 97, 99, 84, 76, 0, 0, 0, 2, 0, 0, 0, 0,
            243, 141, 147, 112, 0, 0, 0, 26, 102, 99, 84, 76, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 10, 0, 0, 90, 127, 48, 208, 0, 0, 0, 13, 73, 68, 65,
            84, 120, 156, 99, 248, 207, 192, 240, 31, 0, 5, 0, 1, 255, 137, 153, 61, 29, 0, 0, 0,
            26, 102, 99, 84, 76, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1,
            0, 10, 0, 0, 193, 12, 218, 4, 0, 0, 0, 17, 102, 100, 65, 84, 0, 0, 0, 2, 120, 156, 99,
            96, 96, 248, 255, 31, 0, 3, 2, 1, 255, 245, 123, 165, 215, 0, 0, 0, 0, 73, 69, 78, 68,
            174, 66, 96, 130,
        ];
        let d = PngDecoder::with_limits(Cursor::new(APNG), limits()).unwrap();
        assert!(d.is_apng().unwrap());
        assert!(decode(APNG, ImageFormat::Png).is_none());
    }

    #[test]
    fn thumbnail_rejects_oversized_inputs_dimensions_and_type_mismatches() {
        assert!(decode(b"not an image", ImageFormat::Png).is_none());
        let small = png(&[1, 2, 3, 255], 1, 1);
        assert!(decode(&small, ImageFormat::Jpeg).is_none());
        assert!(decode(&small, ImageFormat::Gif).is_none());
        assert!(decode(&small[..16], ImageFormat::Png).is_none());
        let mut oversized_stream = small;
        oversized_stream.resize(MAX_ENCODED as usize + 1, 0);
        assert!(decode(&oversized_stream, ImageFormat::Png).is_none());
        let axis = MAX_AXIS + 1;
        let oversized_png = png(&vec![0; axis as usize * 4], axis, 1);
        assert!(decode(&oversized_png, ImageFormat::Png).is_none());
        let mut oversized_jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut oversized_jpeg, 90)
            .encode(
                &vec![98; axis as usize * 3],
                axis,
                1,
                ExtendedColorType::Rgb8,
            )
            .unwrap();
        assert!(decode(&oversized_jpeg, ImageFormat::Jpeg).is_none());
        assert!(valid_dimensions(4000, 3000));
        assert!(!valid_dimensions(4000, 3001));
        assert!(!valid_dimensions(0, 3000));
    }

    #[test]
    fn thumbnail_catalog_gate_refuses_folders_encrypted_and_unrelated_mime() {
        fn file(mime: &str, size: u64, name: &str, enc: Value) -> TeleFile {
            serde_json::from_value(
                json!({"id":"sample","name":name,"mime":mime,"size":size,"enc":enc}),
            )
            .unwrap()
        }
        assert_eq!(
            eligible(&file("image/png", 32, "photo.png", Value::Null)),
            Some(ImageFormat::Png)
        );
        assert_eq!(
            eligible(&file(
                "application/octet-stream",
                32,
                "PHOTO.JPG",
                Value::Null
            )),
            Some(ImageFormat::Jpeg)
        );
        for f in [
            file("inode/directory", 32, "not-a-photo.png", Value::Null),
            file(
                "image/png",
                32,
                "encrypted.png",
                json!({"v":1,"plainSize":25}),
            ),
            file("image/png", 32, "future-vault.png", json!({"v":99})),
            file("image/gif", 32, "animation.gif", Value::Null),
            file("text/plain", 32, "text.png", Value::Null),
            file("image/png", 0, "empty.png", Value::Null),
            file("image/png", MAX_ENCODED + 1, "large.png", Value::Null),
        ] {
            assert!(eligible(&f).is_none(), "{f:?}");
        }
    }
}

//! Private display-only scaling of a bounded PNG/JPEG self avatar. Decoding
//! accepts no paths, URLs, fonts, vector content, animation or embedded preview.

use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits,
    codecs::png::PngDecoder,
    imageops::{self, FilterType},
    metadata::Orientation,
};
use re_teledrive_telegram::MAX_SELF_AVATAR_ENCODED;
use std::io::Cursor;

/// Only the App can issue a read job from the currently authorized session.
/// The owner checks the in-memory scope again just before native UI adoption.
pub struct CurrentAccountRead {
    pub(crate) telegram: std::sync::Arc<re_teledrive_telegram::Telegram>,
    pub(crate) scope: std::sync::Arc<()>,
}
pub struct CurrentAccount {
    identity: re_teledrive_telegram::AccountIdentity,
    portrait: Option<AvatarRaster>,
    pub(crate) scope: std::sync::Arc<()>,
    pub(crate) transport: std::sync::Weak<re_teledrive_telegram::Telegram>,
}

impl CurrentAccountRead {
    pub async fn fetch(self) -> Option<CurrentAccount> {
        let identity = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            self.telegram.account_identity(),
        )
        .await
        .ok()?
        .ok()?;
        let owner = identity.id;
        let portrait = match self.telegram.read_self_avatar(owner).await {
            Ok(Some(body)) if body.owner_id() == owner => {
                tokio::task::spawn_blocking(move || decode_avatar(body.encoded()))
                    .await
                    .ok()
                    .flatten()
            }
            _ => None,
        };
        Some(CurrentAccount {
            identity,
            portrait,
            scope: self.scope,
            transport: std::sync::Arc::downgrade(&self.telegram),
        })
    }
}

impl CurrentAccount {
    pub fn owner_id(&self) -> i64 {
        self.identity.id
    }
    pub fn display_name(&self) -> &str {
        &self.identity.display_name
    }
    /// Returns the verified account's optional Telegram handle without the leading @.
    pub fn username(&self) -> Option<&str> {
        self.identity.username.as_deref()
    }
    pub fn portrait(&self) -> Option<&AvatarRaster> {
        self.portrait.as_ref()
    }
}

const MAX_AXIS: u32 = 512;
const MAX_AREA: u64 = MAX_AXIS as u64 * MAX_AXIS as u64;
const MAX_DECODED_BYTES: u64 = MAX_AREA * 4;
const MAX_CODEC_ALLOC: u64 = 8 * 1024 * 1024;
const MAX_OUTPUT_AXIS: u32 = 96;

/// A small square top-down premultiplied BGRA raster for the native app.
/// Bytes are held in memory only. Do not add raw-pixel Debug or serialization.
#[derive(Clone, PartialEq, Eq)]
pub struct AvatarRaster {
    side: u32,
    bgra: Vec<u8>,
}

impl AvatarRaster {
    pub fn side(&self) -> u32 {
        self.side
    }

    pub fn premultiplied_bgra(&self) -> &[u8] {
        &self.bgra
    }
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_AXIS);
    limits.max_image_height = Some(MAX_AXIS);
    limits.max_alloc = Some(MAX_CODEC_ALLOC);
    limits
}

/// Decode only a complete bounded static PNG or JPEG. The supported magic,
/// encoded size, dimensions and decoder's output byte count are checked
/// independently: codec allocation limits alone are not strict everywhere.
pub fn decode_avatar(encoded: &[u8]) -> Option<AvatarRaster> {
    if encoded.is_empty() || encoded.len() > MAX_SELF_AVATAR_ENCODED {
        return None;
    }
    match image::guess_format(encoded).ok()? {
        ImageFormat::Png => {
            let decoder = PngDecoder::with_limits(Cursor::new(encoded), limits()).ok()?;
            if decoder.is_apng().ok()? {
                return None;
            }
            pixels(decoder)
        }
        ImageFormat::Jpeg => {
            let mut reader = ImageReader::with_format(Cursor::new(encoded), ImageFormat::Jpeg);
            reader.limits(limits());
            pixels(reader.into_decoder().ok()?)
        }
        _ => None,
    }
}

fn pixels(mut decoder: impl ImageDecoder) -> Option<AvatarRaster> {
    let (w, h) = decoder.dimensions();
    if !(1..=MAX_AXIS).contains(&w)
        || !(1..=MAX_AXIS).contains(&h)
        || u64::from(w) * u64::from(h) > MAX_AREA
        || !(1..=MAX_DECODED_BYTES).contains(&decoder.total_bytes())
    {
        return None;
    }

    // Restrict EXIF use to the codec's orientation result; do not carry
    // embedded metadata, file names or labels into the rendered portrait.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut decoded = DynamicImage::from_decoder(decoder).ok()?;
    decoded.apply_orientation(orientation);
    let mut rgba = decoded.into_rgba8();
    // Premultiply before filtering so a transparent edge cannot pick up the
    // hidden RGB of neighboring transparent pixels.
    for pixel in rgba.pixels_mut() {
        let alpha = u16::from(pixel.0[3]);
        for channel in &mut pixel.0[..3] {
            *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
        }
    }

    let edge = rgba.width().min(rgba.height());
    let crop = imageops::crop_imm(
        &rgba,
        (rgba.width() - edge) / 2,
        (rgba.height() - edge) / 2,
        edge,
        edge,
    );
    let side = edge.min(MAX_OUTPUT_AXIS);
    let mut bgra = imageops::resize(&*crop, side, side, FilterType::Triangle).into_raw();
    for pixel in bgra.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        // Independent rounding in the codec filter must never violate the
        // premultiplied alpha contract of the receiving native compositor.
        for i in 0..3 {
            pixel[i] = pixel[i].min(pixel[3]);
        }
    }
    Some(AvatarRaster { side, bgra })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{EncodableLayout, ImageEncoder, Rgb, RgbImage, Rgba, RgbaImage};

    fn png(rgba: &RgbaImage) -> Vec<u8> {
        let mut encoded = Vec::new();
        image::codecs::png::PngEncoder::new(&mut encoded)
            .write_image(
                rgba.as_bytes(),
                rgba.width(),
                rgba.height(),
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        encoded
    }

    #[test]
    fn decodes_premultiplied_bgra_and_removes_rgb_from_transparent_pixels() {
        let rgba = RgbaImage::from_fn(2, 2, |x, y| match (x, y) {
            (0, 0) => Rgba([255, 128, 64, 128]),
            (1, 0) => Rgba([255, 222, 190, 0]),
            _ => Rgba([1, 2, 3, 255]),
        });
        let result = decode_avatar(&png(&rgba)).unwrap();
        assert_eq!(result.side(), 2);
        assert_eq!(
            &result.premultiplied_bgra()[..8],
            &[32, 64, 128, 128, 0, 0, 0, 0]
        );
        assert_eq!(&result.premultiplied_bgra()[8..12], &[3, 2, 1, 255]);
    }

    #[test]
    fn crops_to_the_center_and_never_exceeds_ninety_six_pixels() {
        let rgba = RgbaImage::from_fn(180, 102, |x, _| {
            if (39..141).contains(&x) {
                Rgba([24, 80, 220, 255])
            } else {
                Rgba([240, 12, 3, 255])
            }
        });
        let result = decode_avatar(&png(&rgba)).unwrap();
        assert_eq!(result.side(), 96);
        assert_eq!(result.premultiplied_bgra().len(), 96 * 96 * 4);
        assert!(
            result
                .premultiplied_bgra()
                .chunks_exact(4)
                .all(|p| p == [220, 80, 24, 255])
        );
    }

    #[test]
    fn accepts_real_synthetic_jpeg_and_rejects_nonimages_and_area_overruns() {
        let rgb = RgbImage::from_pixel(5, 7, Rgb([240, 12, 35]));
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92)
            .encode_image(&rgb)
            .unwrap();
        let decoded = decode_avatar(&jpeg).unwrap();
        assert_eq!(decoded.side(), 5);
        assert!(
            decoded
                .premultiplied_bgra()
                .chunks_exact(4)
                .all(|p| p[2] > 200 && p[3] == 255)
        );

        let huge = RgbaImage::from_pixel(MAX_AXIS + 1, 1, Rgba([0, 0, 0, 255]));
        assert!(decode_avatar(&png(&huge)).is_none());
        assert!(decode_avatar(&jpeg[..7]).is_none());
        assert!(decode_avatar(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>").is_none());
        assert!(decode_avatar(&vec![0; MAX_SELF_AVATAR_ENCODED + 1]).is_none());
        assert!(decode_avatar(&[]).is_none());
    }
    #[test]
    fn rejects_a_real_two_frame_png() {
        // Synthetic 1×1 red/green frames with a standard APNG envelope.
        // Confirm the dependency really identifies it before testing our gate.
        const TWO_FRAMES: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x08, 0x61, 0x63, 0x54, 0x4c, 0x00,
            0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0xf3, 0x8d, 0x93, 0x70, 0x00, 0x00, 0x00,
            0x1a, 0x66, 0x63, 0x54, 0x4c, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00,
            0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00,
            0x0a, 0x00, 0x00, 0x5a, 0x7f, 0x30, 0xd0, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41,
            0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0, 0x1f, 0x00, 0x05, 0x00, 0x01, 0xff,
            0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00, 0x00, 0x1a, 0x66, 0x63, 0x54, 0x4c, 0x00, 0x00,
            0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x0a, 0x00, 0x00, 0xc1, 0x0c, 0xda, 0x04,
            0x00, 0x00, 0x00, 0x11, 0x66, 0x64, 0x41, 0x54, 0x00, 0x00, 0x00, 0x02, 0x78, 0x9c,
            0x63, 0x60, 0xf8, 0xcf, 0xf0, 0x1f, 0x00, 0x04, 0x01, 0x01, 0xff, 0x62, 0xe7, 0xe9,
            0x9c, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        let decoder = PngDecoder::with_limits(Cursor::new(TWO_FRAMES), limits()).unwrap();
        assert!(decoder.is_apng().unwrap());
        assert!(decode_avatar(TWO_FRAMES).is_none());
    }
}

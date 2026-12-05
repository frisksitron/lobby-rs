//! Client-side framing and cropping for Member and Lobby banner images.
//! Pure CPU work: decodes a chosen picture upright, renders live `408 x 84` BGRA frames for the
//! desktop crop preview, and encodes the framed banner to JPEG for upload.

use std::{io::Cursor, path::Path, sync::Arc};

use image::{
    DynamicImage, ExtendedColorType, ImageDecoder as _, ImageReader, Limits, RgbImage, RgbaImage,
    codecs::jpeg::JpegEncoder,
};
use lobby_protocol::{BlobId, limits::IMAGE_MAX_EDGE};
use serde::{Deserialize, Serialize};

use crate::atomic;

/// Output banner dimensions (2x DPI of a 204 x 42 Member row).
pub const BANNER_WIDTH: u32 = 408;
pub const BANNER_HEIGHT: u32 = 84;
pub const BANNER_MAX_ZOOM: f32 = 3.0;
const SOURCE_CAP_EDGE: u32 = 1280;
const BANNER_JPEG_QUALITY: u8 = 88;
const SOURCE_JPEG_QUALITY: u8 = 92;
const DECODE_MAX_ALLOC: u64 = 256 * 1024 * 1024;
const SOURCE_FILE: &str = "source.jpg";
const META_FILE: &str = "meta.json";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BannerError {
    #[error("That file could not be read.")]
    Unreadable,
    #[error("Lobby could not read that image.")]
    InvalidImage,
    #[error("Could not encode the framed image.")]
    Encode,
}

/// Crop framing in normalized coordinates: `zoom` in `[1.0, 3.0]`, `pan_x` and `pan_y` in
/// `[-1.0, 1.0]`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BannerFraming {
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
}

impl Default for BannerFraming {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
        }
    }
}

impl BannerFraming {
    pub fn is_default(self) -> bool {
        (self.zoom - 1.0).abs() < 0.005 && self.pan_x.abs() < 0.005 && self.pan_y.abs() < 0.005
    }

    /// Returns `(x0, y0, crop_w, crop_h, max_x, max_y)` in source image pixels.
    pub fn rect(self, sw: f32, sh: f32) -> (f32, f32, f32, f32, f32, f32) {
        let out_w = BANNER_WIDTH as f32;
        let out_h = BANNER_HEIGHT as f32;
        let cover = (out_w / sw).max(out_h / sh);
        let scale = cover * self.zoom.clamp(1.0, BANNER_MAX_ZOOM);
        let crop_w = (out_w / scale).min(sw);
        let crop_h = (out_h / scale).min(sh);
        let max_x = (sw - crop_w).max(0.0);
        let max_y = (sh - crop_h).max(0.0);
        let x0 = max_x * (0.5 - 0.5 * self.pan_x.clamp(-1.0, 1.0));
        let y0 = max_y * (0.5 - 0.5 * self.pan_y.clamp(-1.0, 1.0));
        (x0, y0, crop_w, crop_h, max_x, max_y)
    }
}

#[derive(Clone)]
pub struct BannerSource {
    name: String,
    rgba: Arc<RgbaImage>,
}

impl BannerSource {
    pub fn from_path(path: &Path) -> Result<Self, BannerError> {
        let bytes = std::fs::read(path).map_err(|_| BannerError::Unreadable)?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("image")
            .to_owned();
        Self::from_bytes(name, &bytes)
    }

    pub fn from_bytes(name: String, bytes: &[u8]) -> Result<Self, BannerError> {
        let mut limits = Limits::default();
        limits.max_image_width = Some(IMAGE_MAX_EDGE);
        limits.max_image_height = Some(IMAGE_MAX_EDGE);
        limits.max_alloc = Some(DECODE_MAX_ALLOC);
        let mut reader = ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|_| BannerError::InvalidImage)?;
        reader.limits(limits);
        let mut decoder = reader
            .into_decoder()
            .map_err(|_| BannerError::InvalidImage)?;
        let orientation = decoder
            .orientation()
            .map_err(|_| BannerError::InvalidImage)?;
        let mut img = DynamicImage::from_decoder(decoder).map_err(|_| BannerError::InvalidImage)?;
        img.apply_orientation(orientation);
        let rgba = if img.width().max(img.height()) > SOURCE_CAP_EDGE {
            img.thumbnail(SOURCE_CAP_EDGE, SOURCE_CAP_EDGE).to_rgba8()
        } else {
            img.to_rgba8()
        };
        Ok(Self {
            name,
            rgba: Arc::new(rgba),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn dimensions(&self) -> (u32, u32) {
        self.rgba.dimensions()
    }

    /// Bilinear crop into `BANNER_WIDTH x BANNER_HEIGHT` BGRA pixels (for GPUI `RenderImage`).
    pub fn render_bgra(&self, framing: BannerFraming) -> RgbaImage {
        let mut out = RgbaImage::new(BANNER_WIDTH, BANNER_HEIGHT);
        let out_raw: &mut [u8] = out.as_mut();
        self.sample(framing, |ox, oy, r, g, b| {
            let dst = (oy as usize * BANNER_WIDTH as usize + ox as usize) * 4;
            out_raw[dst] = b;
            out_raw[dst + 1] = g;
            out_raw[dst + 2] = r;
            out_raw[dst + 3] = 255;
        });
        out
    }

    /// Bilinear crop encoded as JPEG bytes ready to upload as a Member or Lobby banner.
    pub fn encode_jpeg(&self, framing: BannerFraming) -> Result<Arc<[u8]>, BannerError> {
        let mut rgb = RgbImage::new(BANNER_WIDTH, BANNER_HEIGHT);
        let rgb_raw: &mut [u8] = rgb.as_mut();
        self.sample(framing, |ox, oy, r, g, b| {
            let dst = (oy as usize * BANNER_WIDTH as usize + ox as usize) * 3;
            rgb_raw[dst] = r;
            rgb_raw[dst + 1] = g;
            rgb_raw[dst + 2] = b;
        });
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, BANNER_JPEG_QUALITY)
            .encode(
                rgb.as_raw(),
                BANNER_WIDTH,
                BANNER_HEIGHT,
                ExtendedColorType::Rgb8,
            )
            .map_err(|_| BannerError::Encode)?;
        Ok(out.into())
    }

    /// Encodes the full upright source (capped to `SOURCE_CAP_EDGE`) as JPEG for local caching, so
    /// Settings can reopen the uncropped picture later without asking the user to pick it again.
    pub fn encode_source_jpeg(&self) -> Result<Vec<u8>, BannerError> {
        let (w, h) = self.rgba.dimensions();
        let raw = self.rgba.as_raw();
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for &[r, g, b, _] in raw.as_chunks::<4>().0 {
            rgb.push(r);
            rgb.push(g);
            rgb.push(b);
        }
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, SOURCE_JPEG_QUALITY)
            .encode(&rgb, w, h, ExtendedColorType::Rgb8)
            .map_err(|_| BannerError::Encode)?;
        Ok(out)
    }

    fn sample(&self, framing: BannerFraming, mut write: impl FnMut(u32, u32, u8, u8, u8)) {
        let sw = self.rgba.width() as f32;
        let sh = self.rgba.height() as f32;
        let (x0, y0, crop_w, crop_h, _, _) = framing.rect(sw, sh);
        let raw = self.rgba.as_raw();
        let stride = self.rgba.width() as usize * 4;
        let max_ix = self.rgba.width().saturating_sub(1) as usize;
        let max_iy = self.rgba.height().saturating_sub(1) as usize;
        let step_x = crop_w / BANNER_WIDTH as f32;
        let step_y = crop_h / BANNER_HEIGHT as f32;

        for oy in 0..BANNER_HEIGHT {
            let sy = (y0 + (oy as f32 + 0.5) * step_y - 0.5).clamp(0.0, max_iy as f32);
            let iy0 = sy.floor() as usize;
            let iy1 = (iy0 + 1).min(max_iy);
            let fy = sy - iy0 as f32;
            let row0 = iy0 * stride;
            let row1 = iy1 * stride;

            for ox in 0..BANNER_WIDTH {
                let sx = (x0 + (ox as f32 + 0.5) * step_x - 0.5).clamp(0.0, max_ix as f32);
                let ix0 = sx.floor() as usize;
                let ix1 = (ix0 + 1).min(max_ix);
                let fx = sx - ix0 as f32;

                let i00 = row0 + ix0 * 4;
                let i10 = row0 + ix1 * 4;
                let i01 = row1 + ix0 * 4;
                let i11 = row1 + ix1 * 4;

                let w00 = (1.0 - fx) * (1.0 - fy);
                let w10 = fx * (1.0 - fy);
                let w01 = (1.0 - fx) * fy;
                let w11 = fx * fy;

                let r = raw[i00] as f32 * w00
                    + raw[i10] as f32 * w10
                    + raw[i01] as f32 * w01
                    + raw[i11] as f32 * w11;
                let g = raw[i00 + 1] as f32 * w00
                    + raw[i10 + 1] as f32 * w10
                    + raw[i01 + 1] as f32 * w01
                    + raw[i11 + 1] as f32 * w11;
                let b = raw[i00 + 2] as f32 * w00
                    + raw[i10 + 2] as f32 * w10
                    + raw[i01 + 2] as f32 * w01
                    + raw[i11 + 2] as f32 * w11;

                write(
                    ox,
                    oy,
                    r.round().clamp(0.0, 255.0) as u8,
                    g.round().clamp(0.0, 255.0) as u8,
                    b.round().clamp(0.0, 255.0) as u8,
                );
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct SavedBannerMeta {
    blob: Option<BlobId>,
    framing: BannerFraming,
}

/// Saves the uncropped source image and framing under `dir` so Settings can reopen and re-frame it
/// without re-uploading a fresh file. Pass `blob = None` while an upload is in flight, then stamp
/// the returned [`BlobId`] with [`stamp_banner_blob`].
pub fn save_banner_source(
    dir: &Path,
    source: &BannerSource,
    framing: BannerFraming,
    blob: Option<&BlobId>,
) -> Result<(), BannerError> {
    let jpeg = source.encode_source_jpeg()?;
    let meta = serde_json::to_vec(&SavedBannerMeta {
        blob: blob.cloned(),
        framing,
    })
    .map_err(|_| BannerError::Encode)?;
    atomic::replace_blocking(&dir.join(SOURCE_FILE), |tmp| std::fs::write(tmp, &jpeg))
        .map_err(|_| BannerError::Encode)?;
    atomic::replace_blocking(&dir.join(META_FILE), |tmp| std::fs::write(tmp, &meta))
        .map_err(|_| BannerError::Encode)?;
    Ok(())
}

/// Stamps `blob` onto the saved banner metadata once the Lobby confirms the upload.
pub fn stamp_banner_blob(dir: &Path, blob: &BlobId) {
    let meta_path = dir.join(META_FILE);
    let Ok(bytes) = std::fs::read(&meta_path) else {
        return;
    };
    let Ok(mut meta) = serde_json::from_slice::<SavedBannerMeta>(&bytes) else {
        return;
    };
    if meta.blob.as_ref() == Some(blob) {
        return;
    }
    meta.blob = Some(blob.clone());
    if let Ok(encoded) = serde_json::to_vec(&meta) {
        let _ = atomic::replace_blocking(&meta_path, |tmp| std::fs::write(tmp, &encoded));
    }
}

/// Loads the locally saved uncropped source and framing when they still correspond to
/// `expected_blob` (or a just-finished upload whose blob id was not stamped yet).
pub fn load_banner_source(
    dir: &Path,
    expected_blob: &BlobId,
) -> Option<(BannerSource, BannerFraming)> {
    let bytes = std::fs::read(dir.join(META_FILE)).ok()?;
    let meta: SavedBannerMeta = serde_json::from_slice(&bytes).ok()?;
    if meta.blob.as_ref().is_some_and(|b| b != expected_blob) {
        return None;
    }
    let source = BannerSource::from_path(&dir.join(SOURCE_FILE)).ok()?;
    if meta.blob.is_none() {
        stamp_banner_blob(dir, expected_blob);
    }
    Some((source, meta.framing))
}

/// Removes the locally saved uncropped source and framing when the Member clears their picture.
pub fn clear_banner_source(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(SOURCE_FILE));
    let _ = std::fs::remove_file(dir.join(META_FILE));
}

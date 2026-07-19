//! Lazy thumbnailer: bytes come straight out of the archives, get decoded,
//! EXIF-rotated, resized and cached to disk keyed by content identity.
//! Videos get a flat placeholder tile (no ffmpeg dependency in the MVP).

use crate::source::SourcePool;
use anyhow::{anyhow, Result};
use fast_image_resize as fr;
use image::ImageEncoder;
use rusqlite::Connection;
use std::path::{Path, PathBuf};

pub struct Thumbnailer {
    cache_dir: PathBuf,
}

impl Thumbnailer {
    pub fn new(cache_dir: &Path) -> Self {
        let dir = cache_dir.join("thumbs");
        std::fs::create_dir_all(&dir).ok();
        Self { cache_dir: dir }
    }

    /// Returns JPEG bytes for a media row's thumbnail.
    pub fn thumb_for_media(
        &self,
        conn: &Connection,
        pool: &SourcePool,
        media_id: i64,
        size: u32,
    ) -> Result<Vec<u8>> {
        let (archive_id, entry_path, is_video, file_size, crc): (i64, String, i64, i64, Option<i64>) =
            conn.query_row(
                "SELECT f.archive_id, f.entry_path, m.is_video, f.size, f.crc32
                 FROM media m JOIN files f ON f.id = m.file_id WHERE m.id = ?1",
                [media_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;

        let key = blake3::hash(
            format!("{entry_path}|{file_size}|{}|{size}", crc.unwrap_or(0)).as_bytes(),
        )
        .to_hex()
        .to_string();
        let cache_path = self.cache_dir.join(format!("{key}.jpg"));
        if let Ok(bytes) = std::fs::read(&cache_path) {
            return Ok(bytes);
        }

        let jpeg = if is_video != 0 {
            video_tile(size)?
        } else {
            let src = pool.get(archive_id)?;
            let bytes = {
                let mut guard = src.lock().unwrap_or_else(|p| p.into_inner());
                guard.read_all(&entry_path)?
            };
            make_thumb(&bytes, size)?
        };
        // Cache write is best-effort.
        let _ = std::fs::write(&cache_path, &jpeg);
        Ok(jpeg)
    }
}

/// Decode, rotate per EXIF orientation, resize to fit `size`, encode JPEG.
pub fn make_thumb(bytes: &[u8], size: u32) -> Result<Vec<u8>> {
    let orientation = exif_orientation(bytes).unwrap_or(1);
    let img = image::load_from_memory(bytes)
        .map_err(|e| anyhow!("decode failed: {e}"))?;
    let img = apply_orientation(img, orientation);
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return Err(anyhow!("zero-size image"));
    }
    let scale = (size as f32 / w.min(h) as f32).min(1.0);
    let (tw, th) = (
        ((w as f32 * scale).round() as u32).max(1),
        ((h as f32 * scale).round() as u32).max(1),
    );

    let rgb = img.to_rgb8();
    let src_image = fr::images::Image::from_vec_u8(w, h, rgb.into_raw(), fr::PixelType::U8x3)
        .map_err(|e| anyhow!("resize source: {e}"))?;
    let mut dst_image = fr::images::Image::new(tw, th, fr::PixelType::U8x3);
    let mut resizer = fr::Resizer::new();
    resizer
        .resize(
            &src_image,
            &mut dst_image,
            &fr::ResizeOptions::new()
                .resize_alg(fr::ResizeAlg::Convolution(fr::FilterType::Lanczos3)),
        )
        .map_err(|e| anyhow!("resize: {e}"))?;

    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82).write_image(
        dst_image.buffer(),
        tw,
        th,
        image::ExtendedColorType::Rgb8,
    )?;
    Ok(out)
}

fn exif_orientation(bytes: &[u8]) -> Option<u32> {
    let mut cursor = std::io::Cursor::new(bytes);
    let reader = exif::Reader::new().read_from_container(&mut cursor).ok()?;
    reader
        .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
}

fn apply_orientation(img: image::DynamicImage, o: u32) -> image::DynamicImage {
    match o {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    }
}

/// A calm dark tile for video items; the UI overlays the play badge.
fn video_tile(size: u32) -> Result<Vec<u8>> {
    let mut img = image::RgbImage::new(size, size);
    for (x, y, p) in img.enumerate_pixels_mut() {
        // Subtle vertical gradient, warm dark gray.
        let t = y as f32 / size as f32;
        let base = 52.0 + 14.0 * (1.0 - t);
        let _ = x;
        *p = image::Rgb([(base * 1.05) as u8, base as u8, (base * 0.92) as u8]);
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80).write_image(
        img.as_raw(),
        size,
        size,
        image::ExtendedColorType::Rgb8,
    )?;
    Ok(out)
}

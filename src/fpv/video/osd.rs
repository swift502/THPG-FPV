//! The Betaflight OSD as pictures: the OSD chip's ([`OsdChip`]), which goes into an analog signal, and libfpv's own
//! ([`OsdImage`]) for TRYP Digital. Each is redrawn only when what it shows changes.

use std::sync::Arc;

use bevy::prelude::*;

use crate::fpv::{self, Api, Frame, TEXTURE_OSD_FONT};

/// The OSD grid's columns.
const OSD_COLS: usize = 30;
/// A character of the OSD font, in font pixels; the font holds 16 a row.
const CHAR_WIDTH: usize = 12;
pub(super) const CHAR_HEIGHT: usize = 18;
/// The OSD chip's picture width, in font pixels.
pub(super) const CHIP_WIDTH: usize = OSD_COLS * CHAR_WIDTH;

/// The OSD chip's picture (MAX7456): Betaflight's grid in font pixels, [`CHIP_WIDTH`] by
/// `lines`, RGBA.
pub(super) struct OsdChip {
    pub lines: u32,
    pub pixels: Vec<u8>,
}

impl OsdChip {
    fn new(grid: &[u8], rows: u32, font_width: u32, font: &[u8]) -> Self {
        let lines = rows * CHAR_HEIGHT as u32;
        let mut pixels = vec![0; CHIP_WIDTH * lines as usize * 4];
        let row_bytes = CHAR_WIDTH * 4;
        for r in 0..rows as usize {
            for c in 0..OSD_COLS {
                let g = grid[r * OSD_COLS + c] as usize;
                if g == 0 || g == b' ' as usize {
                    continue;
                }
                for y in 0..CHAR_HEIGHT {
                    let src = (((g / 16) * CHAR_HEIGHT + y) * font_width as usize
                        + (g % 16) * CHAR_WIDTH)
                        * 4;
                    let dst = ((r * CHAR_HEIGHT + y) * CHIP_WIDTH + c * CHAR_WIDTH) * 4;
                    if let Some(row) = font.get(src..src + row_bytes) {
                        pixels[dst..dst + row_bytes].copy_from_slice(row);
                    }
                }
            }
        }
        Self { lines, pixels }
    }
}

/// The current chip picture and what it was built from: grid, row count, font revision.
#[derive(Default)]
pub(super) struct ChipCache {
    grid: Vec<u8>,
    rows: u32,
    font: u32,
    chip: Option<Arc<OsdChip>>,
}

impl ChipCache {
    pub fn get(&mut self, api: &Api, grid: &[u8], rows: u32) -> Option<Arc<OsdChip>> {
        if let Some(font) = fpv::texture(api, TEXTURE_OSD_FONT)
            && (self.chip.is_none()
                || self.rows != rows
                || self.font != font.revision
                || self.grid[..] != grid[..])
        {
            self.chip = Some(Arc::new(OsdChip::new(grid, rows, font.width, font.rgba)));
            self.grid = grid.to_vec();
            self.rows = rows;
            self.font = font.revision;
        }
        self.chip.clone()
    }
}

/// The OSD rasterised by libfpv, RGBA.
pub(super) struct OsdImage {
    pub size: UVec2,
    pub pixels: Vec<u8>,
}

/// The current TRYP Digital OSD and what it was drawn from: grid, size, style, rows, font
/// revision.
#[derive(Default)]
pub(super) struct OsdImageCache {
    key: (Vec<u8>, UVec2, u32, u32, u32),
    image: Option<Arc<OsdImage>>,
}

impl OsdImageCache {
    pub fn get(&mut self, api: &Api, frame: &Frame, size: UVec2, style: u32) -> Arc<OsdImage> {
        let font = fpv::texture(api, TEXTURE_OSD_FONT).map_or(0, |t| t.revision);
        let key = (
            frame.osd.to_vec(),
            size,
            style,
            frame.video_feed.osd_rows,
            font,
        );
        if let Some(image) = &self.image
            && self.key == key
        {
            return image.clone();
        }
        let mut pixels = vec![0; (size.x * size.y * 4) as usize];
        // SAFETY: the buffer holds size.y rows of size.x * 4 bytes
        let result = unsafe {
            (api.osd_render_rgba)(
                frame,
                pixels.as_mut_ptr(),
                size.x,
                size.y,
                size.x * 4,
                style as i32,
            )
        };
        fpv::check("osd_render_rgba", result);
        let image = Arc::new(OsdImage { size, pixels });
        self.image = Some(image.clone());
        self.key = key;
        image
    }
}

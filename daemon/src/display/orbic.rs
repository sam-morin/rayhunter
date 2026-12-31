use crate::config;
use crate::display::DisplayState;
use crate::display::generic_framebuffer::{self, Dimensions, GenericFramebuffer};
use crate::display::player::{self, PageSources};
use crate::display::text::Bitmap;
use async_trait::async_trait;
use std::io::SeekFrom;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

use tokio::sync::mpsc::Receiver;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

const FB_PATH: &str = "/dev/fb0";

#[derive(Copy, Clone, Default)]
struct Framebuffer;

fn to_rgb565(pixels: &[(u8, u8, u8)]) -> Vec<u8> {
    let mut raw_buffer = Vec::with_capacity(pixels.len() * 2);
    for (r, g, b) in pixels {
        let mut rgb565: u16 = (*r as u16 & 0b11111000) << 8;
        rgb565 |= (*g as u16 & 0b11111100) << 3;
        rgb565 |= (*b as u16) >> 3;
        raw_buffer.extend(rgb565.to_le_bytes());
    }
    raw_buffer
}

async fn write_rect_to(
    path: &str,
    screen_width: u32,
    x: u32,
    y: u32,
    bitmap: &Bitmap,
) -> std::io::Result<()> {
    let mut file = tokio::fs::OpenOptions::new().write(true).open(path).await?;
    let rows = bitmap.pixels.chunks(bitmap.width as usize);
    for (row, pixels) in rows.enumerate() {
        let offset = ((y as u64 + row as u64) * screen_width as u64 + x as u64) * 2;
        file.seek(SeekFrom::Start(offset)).await?;
        file.write_all(&to_rgb565(pixels)).await?;
    }
    file.flush().await
}

#[async_trait]
impl GenericFramebuffer for Framebuffer {
    fn dimensions(&self) -> Dimensions {
        // TODO actually poll for this, maybe w/ fbset?
        Dimensions {
            height: 128,
            width: 128,
        }
    }

    async fn write_buffer(&mut self, buffer: Vec<(u8, u8, u8)>) {
        tokio::fs::write(FB_PATH, &to_rgb565(&buffer))
            .await
            .unwrap();
    }

    fn supports_rect(&self) -> bool {
        true
    }

    async fn write_rect(&mut self, x: u32, y: u32, bitmap: &Bitmap) -> std::io::Result<()> {
        write_rect_to(FB_PATH, self.dimensions().width, x, y, bitmap).await
    }
}

pub fn run_pages(
    task_tracker: &TaskTracker,
    config: &config::Config,
    shutdown_token: CancellationToken,
    ui_update_rx: Receiver<DisplayState>,
    sources: PageSources,
) {
    player::run_pages(
        task_tracker,
        config,
        Framebuffer,
        shutdown_token,
        ui_update_rx,
        sources,
    )
}

pub fn update_ui(
    task_tracker: &TaskTracker,
    config: &config::Config,
    shutdown_token: CancellationToken,
    ui_update_rx: Receiver<DisplayState>,
) {
    generic_framebuffer::update_ui(
        task_tracker,
        config,
        Framebuffer,
        shutdown_token,
        ui_update_rx,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_write_rect_leaves_the_rest_alone() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), [7u8; 4 * 4 * 2]).unwrap();
        let bitmap = Bitmap {
            width: 2,
            height: 2,
            pixels: vec![(0xff, 0, 0), (0, 0, 0), (0, 0, 0), (0xff, 0xff, 0xff)],
        };
        write_rect_to(file.path().to_str().unwrap(), 4, 2, 1, &bitmap)
            .await
            .unwrap();

        let mut expected = [7u8; 4 * 4 * 2];
        expected[12..16].copy_from_slice(&[0x00, 0xf8, 0, 0]);
        expected[20..24].copy_from_slice(&[0, 0, 0xff, 0xff]);
        assert_eq!(std::fs::read(file.path()).unwrap(), expected);
    }
}

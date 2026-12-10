use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use servo::RgbaImage;

/// Trait for page rendering in the terminal.
pub trait PageRenderer {
  /// Target terminal area and cell pixel dimensions. Called on startup and
  /// resize.
  fn set_area(&mut self, area: Rect, cell_px: (u32, u32))
  -> anyhow::Result<()>;

  /// Newest frame from Servo, exactly area.width*cell_w by area.height*cell_h.
  fn submit(&mut self, frame: &RgbaImage) -> anyhow::Result<()>;

  /// Write this renderer's cells for `area` into the ratatui buffer.
  fn draw(&self, buf: &mut Buffer, area: Rect);
}

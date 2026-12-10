use std::time::Instant;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use servo::LoadStatus;

use crate::term::render::PageRenderer;

// The n.e. palette: the dark variant of https://neutral.engineering.
/// Bar background, and the text on a badge.
const INK: Color = Color::Rgb(0x11, 0x11, 0x11);
/// Text, and the NORMAL badge.
const PAPER: Color = Color::Rgb(0xe5, 0xe5, 0xe5);
/// Secondary text: the page title and the key hints.
const MUTED: Color = Color::Rgb(0x99, 0x99, 0x99);
/// The accent: active badges, the prompt, anything in progress.
const GOLD: Color = Color::Rgb(0xfc, 0xc2, 0x1b);

/// Base style of the URL bar and the status line.
fn bar() -> Style {
  Style::default().fg(PAPER).bg(INK)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppMode {
  Normal,
  Command,
  Hints,
}

#[derive(Debug, Default, Clone)]
pub struct CommandPrompt {
  pub buffer: String,
  pub cursor: usize,
}

impl CommandPrompt {
  pub fn new() -> Self {
    Self::default()
  }

  pub fn set(&mut self, text: &str) {
    self.buffer = text.to_string();
    self.cursor = self.buffer.chars().count();
  }

  pub fn clear(&mut self) {
    self.buffer.clear();
    self.cursor = 0;
  }

  pub fn insert_char(&mut self, c: char) {
    let byte_idx = self.char_to_byte(self.cursor);
    self.buffer.insert(byte_idx, c);
    self.cursor += 1;
  }

  pub fn insert_str(&mut self, s: &str) {
    let byte_idx = self.char_to_byte(self.cursor);
    self.buffer.insert_str(byte_idx, s);
    self.cursor += s.chars().count();
  }

  pub fn backspace(&mut self) {
    if self.cursor > 0 {
      self.cursor -= 1;
      let byte_idx = self.char_to_byte(self.cursor);
      self.buffer.remove(byte_idx);
    }
  }

  pub fn delete(&mut self) {
    if self.cursor < self.buffer.chars().count() {
      let byte_idx = self.char_to_byte(self.cursor);
      self.buffer.remove(byte_idx);
    }
  }

  pub fn clear_to_start(&mut self) {
    let byte_idx = self.char_to_byte(self.cursor);
    self.buffer.drain(..byte_idx);
    self.cursor = 0;
  }

  pub fn cursor_left(&mut self) {
    self.cursor = self.cursor.saturating_sub(1);
  }

  pub fn cursor_right(&mut self) {
    if self.cursor < self.buffer.chars().count() {
      self.cursor += 1;
    }
  }

  pub fn cursor_home(&mut self) {
    self.cursor = 0;
  }

  pub fn cursor_end(&mut self) {
    self.cursor = self.buffer.chars().count();
  }

  fn char_to_byte(&self, char_idx: usize) -> usize {
    self
      .buffer
      .char_indices()
      .nth(char_idx)
      .map(|(idx, _)| idx)
      .unwrap_or(self.buffer.len())
  }
}

pub struct UiState {
  pub mode: AppMode,
  pub prompt: CommandPrompt,
  pub hint_input: String,
  pub active_hints: Vec<String>,
  pub status_msg: Option<(String, Instant)>,
  pub url: String,
  pub title: String,
  pub load_status: Option<LoadStatus>,
  pub zoom: f32,
  pub has_input_focus: bool,
  pub dirty: bool,
}

impl UiState {
  pub fn new(url: &str) -> Self {
    Self {
      mode: AppMode::Normal,
      prompt: CommandPrompt::new(),
      hint_input: String::new(),
      active_hints: Vec::new(),
      status_msg: None,
      url: url.to_string(),
      title: String::new(),
      load_status: None,
      zoom: 1.0,
      has_input_focus: false,
      dirty: true,
    }
  }

  pub fn set_status(&mut self, msg: impl Into<String>) {
    self.status_msg = Some((msg.into(), Instant::now()));
    self.dirty = true;
  }

  pub fn clear_status(&mut self) {
    self.status_msg = None;
    self.dirty = true;
  }
}

pub fn draw_ui<R: PageRenderer>(
  f: &mut Frame,
  state: &UiState,
  renderer: &R,
) -> Rect {
  let vertical = Layout::vertical([
    Constraint::Length(1), // URL bar
    Constraint::Min(0),    // Page area
    Constraint::Length(1), // Status / Command prompt
  ]);
  let [url_area, page_area, status_area] = vertical.areas(f.area());

  // 1. URL Bar (Row 1)
  let status_badge = match state.load_status {
    Some(LoadStatus::Complete) => {
      Span::styled(" [done] ", Style::default().fg(MUTED))
    }
    Some(LoadStatus::Started) => {
      Span::styled(" [load] ", Style::default().fg(GOLD))
    }
    Some(LoadStatus::HeadParsed) => {
      Span::styled(" [head] ", Style::default().fg(GOLD))
    }
    None => Span::styled(" [----] ", Style::default().fg(MUTED)),
  };
  let url_span = Span::styled(
    &state.url,
    Style::default().fg(PAPER).add_modifier(Modifier::BOLD),
  );
  let title_span = if !state.title.is_empty() {
    Span::styled(format!(" - {}", state.title), Style::default().fg(MUTED))
  } else {
    Span::raw("")
  };

  let url_bar_line = Line::from(vec![status_badge, url_span, title_span]);
  f.render_widget(Paragraph::new(url_bar_line).style(bar()), url_area);

  // 2. Page Area (Rows 2..N-1)
  renderer.draw(f.buffer_mut(), page_area);

  // 3. Status Bar / Command Prompt (Row N)
  match state.mode {
    AppMode::Command => {
      let prompt_prefix = Span::styled(
        ":open ",
        Style::default().fg(GOLD).add_modifier(Modifier::BOLD),
      );
      let prompt_text =
        Span::styled(&state.prompt.buffer, Style::default().fg(PAPER));
      let line = Line::from(vec![prompt_prefix, prompt_text]);
      f.render_widget(Paragraph::new(line).style(bar()), status_area);

      // Position cursor inside prompt
      let cursor = u16::try_from(state.prompt.cursor).unwrap_or(u16::MAX);
      let cursor_x = status_area.x.saturating_add(6).saturating_add(cursor);
      f.set_cursor_position(Position::new(
        cursor_x.min(status_area.right().saturating_sub(1)),
        status_area.y,
      ));
    }
    AppMode::Hints => {
      let mode_badge = Span::styled(
        " HINTS ",
        Style::default()
          .fg(INK)
          .bg(GOLD)
          .add_modifier(Modifier::BOLD),
      );
      let prompt_text = if state.active_hints.is_empty() {
        " Finding links...  ([Esc] cancel)".to_string()
      } else {
        format!(" Follow hint: {}_  ([Esc] cancel)", state.hint_input)
      };
      let hints_span = Span::styled(
        prompt_text,
        Style::default().fg(PAPER).add_modifier(Modifier::BOLD),
      );
      let line = Line::from(vec![mode_badge, Span::raw(" "), hints_span]);
      f.render_widget(Paragraph::new(line).style(bar()), status_area);
    }
    AppMode::Normal => {
      let (mode_badge, default_hints) = if state.has_input_focus {
        (
          Span::styled(
            " INSERT ",
            Style::default()
              .fg(INK)
              .bg(GOLD)
              .add_modifier(Modifier::BOLD),
          ),
          Span::styled(
            " [Esc] unfocus [Tab] next field",
            Style::default().fg(MUTED),
          ),
        )
      } else {
        (
          Span::styled(
            " NORMAL ",
            Style::default()
              .fg(INK)
              .bg(PAPER)
              .add_modifier(Modifier::BOLD),
          ),
          Span::styled(
            " [o] open [O] edit [f] hints [r] reload [H/L] back/fwd [j/k] scroll [i] input [+/-] zoom [q] quit",
            Style::default().fg(MUTED),
          ),
        )
      };

      let zoom_text = if (state.zoom - 1.0).abs() > 0.01 {
        format!(" [{:.0}%]", state.zoom * 100.0)
      } else {
        String::new()
      };
      let zoom_span = Span::styled(zoom_text, Style::default().fg(GOLD));

      let status_text = if let Some((msg, created)) = &state.status_msg {
        if created.elapsed().as_secs() < 3 {
          Span::styled(format!("  {msg}"), Style::default().fg(PAPER))
        } else {
          default_hints
        }
      } else {
        default_hints
      };

      let line =
        Line::from(vec![mode_badge, Span::raw(" "), status_text, zoom_span]);
      f.render_widget(Paragraph::new(line).style(bar()), status_area);
    }
  }

  page_area
}

#[cfg(test)]
mod tests {
  use ratatui::Terminal;
  use ratatui::backend::TestBackend;
  use ratatui::buffer::Buffer;

  use super::*;

  struct NoPage;

  impl PageRenderer for NoPage {
    fn set_area(&mut self, _: Rect, _: (u32, u32)) -> anyhow::Result<()> {
      Ok(())
    }

    fn submit(&mut self, _: &servo::RgbaImage) -> anyhow::Result<()> {
      Ok(())
    }

    fn draw(&self, _: &mut Buffer, _: Rect) {}
  }

  fn draw(state: &UiState) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(120, 6)).unwrap();
    terminal
      .draw(|f| {
        draw_ui(f, state, &NoPage);
      })
      .unwrap();
    terminal.backend().buffer().clone()
  }

  #[test]
  fn test_bars_use_only_the_palette() {
    let mut states = Vec::new();
    for status in [
      None,
      Some(LoadStatus::Started),
      Some(LoadStatus::HeadParsed),
      Some(LoadStatus::Complete),
    ] {
      let mut s = UiState::new("https://neutral.engineering/");
      s.title = "Neutral Engineering".to_string();
      s.load_status = status;
      states.push(s);
    }
    for (mode, focus) in [
      (AppMode::Normal, true),
      (AppMode::Command, false),
      (AppMode::Hints, false),
    ] {
      let mut s = UiState::new("https://neutral.engineering/");
      s.mode = mode;
      s.has_input_focus = focus;
      s.zoom = 1.5;
      s.prompt.set("example.com");
      states.push(s);
    }
    let mut s = UiState::new("https://neutral.engineering/");
    s.set_status("copied");
    states.push(s);

    for state in &states {
      let buf = draw(state);
      for y in [0, buf.area.height - 1] {
        for x in 0..buf.area.width {
          let cell = &buf[(x, y)];
          assert!(
            [INK, PAPER, GOLD].contains(&cell.bg),
            "bg {:?} at {x},{y} in {:?}",
            cell.bg,
            state.mode
          );
          assert!(
            [INK, PAPER, MUTED, GOLD].contains(&cell.fg),
            "fg {:?} at {x},{y} in {:?}",
            cell.fg,
            state.mode
          );
          assert_ne!(cell.fg, cell.bg, "invisible text at {x},{y}");
        }
      }
    }
  }

  #[test]
  fn test_mode_badges() {
    let mut s = UiState::new("https://neutral.engineering/");
    let last = 5;
    // NORMAL is ink on paper; the active modes are ink on gold.
    let buf = draw(&s);
    assert_eq!((buf[(1, last)].fg, buf[(1, last)].bg), (INK, PAPER));
    s.has_input_focus = true;
    let buf = draw(&s);
    assert_eq!((buf[(1, last)].fg, buf[(1, last)].bg), (INK, GOLD));
    s.mode = AppMode::Hints;
    let buf = draw(&s);
    assert_eq!((buf[(1, last)].fg, buf[(1, last)].bg), (INK, GOLD));
  }
}

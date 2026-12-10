use std::collections::HashMap;
use std::time::{Duration, Instant};

use crossterm::event::{
  KeyCode, KeyEvent, KeyEventKind, KeyModifiers, ModifierKeyCode, MouseButton,
  MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;
use servo::{
  Code, InputEventId, InputEventResult, Key, KeyState, Modifiers, NamedKey,
};
use url::Url;

use crate::servo_host::ServoHost;
use crate::ui::{AppMode, UiState};

pub enum AppAction {
  Continue,
  Quit,
  LoadUrl(Url),
}

/// How long to wait for Servo's handled-status report before running our own
/// binding
/// anyway. The report round-trips through the script thread and normally lands
/// within a
/// few pumps; the timeout only matters for a wedged page.
const HANDLED_TIMEOUT: Duration = Duration::from_millis(50);

/// A key we have a binding for, already sent to the page and parked until Servo
/// says
/// whether the page consumed it (two-tier dispatch, PLAN.md section 2).
struct PendingBinding {
  event_id: InputEventId,
  code: KeyCode,
  deadline: Instant,
}

/// Per-session input state owned by the app loop.
pub struct InputState {
  cell_h: u32,
  last_g_time: Option<Instant>,
  pending: Vec<PendingBinding>,
}

impl InputState {
  pub fn new(cell_h: u32) -> Self {
    Self {
      cell_h,
      last_g_time: None,
      pending: Vec::new(),
    }
  }
}

/// Convert a crossterm KeyEvent to Servo parameters: (KeyState, Key, Code,
/// Modifiers, repeat).
pub fn crossterm_key_to_servo(
  event: &KeyEvent,
) -> (KeyState, Key, Code, Modifiers, bool) {
  let (state, repeat) = match event.kind {
    KeyEventKind::Press => (KeyState::Down, false),
    KeyEventKind::Repeat => (KeyState::Down, true),
    KeyEventKind::Release => (KeyState::Up, false),
  };

  let mut mods = Modifiers::empty();
  if event.modifiers.contains(KeyModifiers::SHIFT) {
    mods |= Modifiers::SHIFT;
  }
  if event.modifiers.contains(KeyModifiers::CONTROL) {
    mods |= Modifiers::CONTROL;
  }
  if event.modifiers.contains(KeyModifiers::ALT) {
    mods |= Modifiers::ALT;
  }
  if event.modifiers.contains(KeyModifiers::SUPER) {
    mods |= Modifiers::META;
  }

  let (key, code) = match event.code {
    KeyCode::Char(c) => (Key::Character(c.to_string()), code_for_char(c)),
    KeyCode::Backspace => (Key::Named(NamedKey::Backspace), Code::Backspace),
    KeyCode::Enter => (Key::Named(NamedKey::Enter), Code::Enter),
    KeyCode::Left => (Key::Named(NamedKey::ArrowLeft), Code::ArrowLeft),
    KeyCode::Right => (Key::Named(NamedKey::ArrowRight), Code::ArrowRight),
    KeyCode::Up => (Key::Named(NamedKey::ArrowUp), Code::ArrowUp),
    KeyCode::Down => (Key::Named(NamedKey::ArrowDown), Code::ArrowDown),
    KeyCode::Home => (Key::Named(NamedKey::Home), Code::Home),
    KeyCode::End => (Key::Named(NamedKey::End), Code::End),
    KeyCode::PageUp => (Key::Named(NamedKey::PageUp), Code::PageUp),
    KeyCode::PageDown => (Key::Named(NamedKey::PageDown), Code::PageDown),
    KeyCode::Tab => (Key::Named(NamedKey::Tab), Code::Tab),
    KeyCode::BackTab => {
      mods |= Modifiers::SHIFT;
      (Key::Named(NamedKey::Tab), Code::Tab)
    }
    KeyCode::Delete => (Key::Named(NamedKey::Delete), Code::Delete),
    KeyCode::Insert => (Key::Named(NamedKey::Insert), Code::Insert),
    KeyCode::Esc => (Key::Named(NamedKey::Escape), Code::Escape),
    KeyCode::F(n) => match n {
      1 => (Key::Named(NamedKey::F1), Code::F1),
      2 => (Key::Named(NamedKey::F2), Code::F2),
      3 => (Key::Named(NamedKey::F3), Code::F3),
      4 => (Key::Named(NamedKey::F4), Code::F4),
      5 => (Key::Named(NamedKey::F5), Code::F5),
      6 => (Key::Named(NamedKey::F6), Code::F6),
      7 => (Key::Named(NamedKey::F7), Code::F7),
      8 => (Key::Named(NamedKey::F8), Code::F8),
      9 => (Key::Named(NamedKey::F9), Code::F9),
      10 => (Key::Named(NamedKey::F10), Code::F10),
      11 => (Key::Named(NamedKey::F11), Code::F11),
      12 => (Key::Named(NamedKey::F12), Code::F12),
      _ => (Key::Named(NamedKey::Unidentified), Code::Unidentified),
    },
    KeyCode::Modifier(m) => match m {
      ModifierKeyCode::LeftShift => {
        (Key::Named(NamedKey::Shift), Code::ShiftLeft)
      }
      ModifierKeyCode::RightShift => {
        (Key::Named(NamedKey::Shift), Code::ShiftRight)
      }
      ModifierKeyCode::LeftControl => {
        (Key::Named(NamedKey::Control), Code::ControlLeft)
      }
      ModifierKeyCode::RightControl => {
        (Key::Named(NamedKey::Control), Code::ControlRight)
      }
      ModifierKeyCode::LeftAlt => (Key::Named(NamedKey::Alt), Code::AltLeft),
      ModifierKeyCode::RightAlt => (Key::Named(NamedKey::Alt), Code::AltRight),
      ModifierKeyCode::LeftSuper => {
        (Key::Named(NamedKey::Meta), Code::MetaLeft)
      }
      ModifierKeyCode::RightSuper => {
        (Key::Named(NamedKey::Meta), Code::MetaRight)
      }
      _ => (Key::Named(NamedKey::Unidentified), Code::Unidentified),
    },
    _ => (Key::Named(NamedKey::Unidentified), Code::Unidentified),
  };

  (state, key, code, mods, repeat)
}

/// Handle a keyboard event according to current AppMode.
pub fn handle_key_event(
  event: KeyEvent,
  host: &mut ServoHost,
  ui: &mut UiState,
  input: &mut InputState,
) -> anyhow::Result<AppAction> {
  // Non-overridable global shortcuts
  if event.modifiers.contains(KeyModifiers::CONTROL)
    && event.code == KeyCode::Char('c')
  {
    // Act on the press only
    if event.kind == KeyEventKind::Release {
      return Ok(AppAction::Continue);
    }
    if ui.mode == AppMode::Hints {
      host.clear_link_hints();
      ui.mode = AppMode::Normal;
      ui.hint_input.clear();
      ui.active_hints.clear();
      ui.clear_status();
      ui.dirty = true;
      return Ok(AppAction::Continue);
    }
    return Ok(AppAction::Quit);
  }

  match ui.mode {
    AppMode::Command => handle_command_key(event, host, ui),
    AppMode::Hints => handle_hints_key(event, host, ui),
    AppMode::Normal => handle_normal_key(event, host, ui, input),
  }
}

fn handle_hints_key(
  event: KeyEvent,
  host: &mut ServoHost,
  ui: &mut UiState,
) -> anyhow::Result<AppAction> {
  if event.kind == KeyEventKind::Release {
    return Ok(AppAction::Continue);
  }

  match event.code {
    KeyCode::Esc => {
      host.clear_link_hints();
      ui.mode = AppMode::Normal;
      ui.hint_input.clear();
      ui.active_hints.clear();
      ui.clear_status();
      ui.dirty = true;
    }
    KeyCode::Backspace => {
      ui.hint_input.pop();
      host.filter_link_hints(&ui.hint_input);
      ui.dirty = true;
    }
    KeyCode::Char(c) => {
      let lower = c.to_ascii_lowercase();
      let mut candidate = ui.hint_input.clone();
      candidate.push(lower);

      // Check if matches an active hint exactly
      if ui.active_hints.iter().any(|h| h == &candidate) {
        host.activate_link_hint(&candidate);
        ui.mode = AppMode::Normal;
        ui.hint_input.clear();
        ui.active_hints.clear();
        ui.clear_status();
        ui.dirty = true;
      } else if ui.active_hints.iter().any(|h| h.starts_with(&candidate)) {
        // Prefix matches: keep waiting for next character and update badge
        // displays
        ui.hint_input = candidate;
        host.filter_link_hints(&ui.hint_input);
        ui.dirty = true;
      }
    }
    _ => {}
  }

  Ok(AppAction::Continue)
}

fn handle_command_key(
  event: KeyEvent,
  _host: &mut ServoHost,
  ui: &mut UiState,
) -> anyhow::Result<AppAction> {
  if event.kind == KeyEventKind::Release {
    return Ok(AppAction::Continue);
  }

  match event.code {
    KeyCode::Esc => {
      ui.mode = AppMode::Normal;
      ui.dirty = true;
    }
    KeyCode::Enter => {
      let input = ui.prompt.buffer.trim().to_string();
      ui.mode = AppMode::Normal;
      ui.dirty = true;
      if !input.is_empty() {
        let normalized = normalize_url(&input);
        if let Ok(parsed) = Url::parse(&normalized) {
          return Ok(AppAction::LoadUrl(parsed));
        } else {
          ui.set_status(format!("Invalid URL: {input}"));
        }
      }
    }
    KeyCode::Char('u') if event.modifiers.contains(KeyModifiers::CONTROL) => {
      ui.prompt.clear_to_start();
      ui.dirty = true;
    }
    KeyCode::Char(c) => {
      ui.prompt.insert_char(c);
      ui.dirty = true;
    }
    KeyCode::Backspace => {
      ui.prompt.backspace();
      ui.dirty = true;
    }
    KeyCode::Delete => {
      ui.prompt.delete();
      ui.dirty = true;
    }
    KeyCode::Left => {
      ui.prompt.cursor_left();
      ui.dirty = true;
    }
    KeyCode::Right => {
      ui.prompt.cursor_right();
      ui.dirty = true;
    }
    KeyCode::Home => {
      ui.prompt.cursor_home();
      ui.dirty = true;
    }
    KeyCode::End => {
      ui.prompt.cursor_end();
      ui.dirty = true;
    }
    _ => {}
  }

  Ok(AppAction::Continue)
}

fn handle_normal_key(
  event: KeyEvent,
  host: &mut ServoHost,
  ui: &mut UiState,
  input: &mut InputState,
) -> anyhow::Result<AppAction> {
  // An editable element has focus: every key belongs to the page. Servo's
  // handled
  // status cannot tell us this for printable keys
  // (docs/research/step4-results.md
  // section 2), so focus is tracked through the input-method embedder control.
  if host.has_input_focus() {
    if event.code == KeyCode::Esc {
      host.blur_active_element();
      ui.dirty = true;
      return Ok(AppAction::Continue);
    }
    let (state, key, code, modifiers, repeat) = crossterm_key_to_servo(&event);
    host.send_key_event(state, key, code, modifiers, repeat);
    return Ok(AppAction::Continue);
  }

  let pressed =
    matches!(event.kind, KeyEventKind::Press | KeyEventKind::Repeat);

  // Mode switches act immediately and never reach the page.
  if pressed && event.code == KeyCode::Char('i') {
    host.evaluate_javascript(
            "(() => { const el = document.querySelector('input:not([type=hidden]), textarea'); if (el) el.focus(); })()",
            |_| {},
        );
    ui.dirty = true;
    return Ok(AppAction::Continue);
  }
  if pressed && event.code == KeyCode::Char('f') {
    ui.mode = AppMode::Hints;
    ui.active_hints.clear();
    ui.hint_input.clear();
    ui.clear_status();
    ui.dirty = true;
    host.request_link_hints();
    return Ok(AppAction::Continue);
  }

  // Two-tier dispatch: the page sees every key first. Servo reports the outcome
  // asynchronously through `notify_input_event_handled` (several pumps later),
  // so a
  // key we have a binding for is parked and resolved in `resolve_pending`.
  // Arrow,
  // Home, End, Page and Space keys are scrolled by Servo itself
  // (servo-script document_event_handler.rs, keyboard scroll), so they
  // deliberately
  // have no binding here; adding one would double-scroll.
  let (state, key, code, modifiers, repeat) = crossterm_key_to_servo(&event);
  let event_id = host.send_key_event(state, key, code, modifiers, repeat);
  if pressed && is_bound(event.code) {
    input.pending.push(PendingBinding {
      event_id,
      code: event.code,
      deadline: Instant::now() + HANDLED_TIMEOUT,
    });
  }
  Ok(AppAction::Continue)
}

/// Keys with a sergho binding in normal mode.
fn is_bound(code: KeyCode) -> bool {
  matches!(
    code,
    KeyCode::Char('q')
      | KeyCode::Char('o')
      | KeyCode::Char('O')
      | KeyCode::Char('r')
      | KeyCode::Char('H')
      | KeyCode::Char('L')
      | KeyCode::Char('+')
      | KeyCode::Char('=')
      | KeyCode::Char('-')
      | KeyCode::Char('_')
      | KeyCode::Char('j')
      | KeyCode::Char('k')
      | KeyCode::Char('g')
      | KeyCode::Char('G')
  )
}

/// Resolve parked bindings against the handled-status reports Servo delivered
/// since the
/// last call. Call once per loop iteration after `host.pump()`. Returns the
/// actions of
/// the bindings that ran, in key order.
pub fn resolve_pending(
  input: &mut InputState,
  host: &mut ServoHost,
  ui: &mut UiState,
) -> Vec<AppAction> {
  let mut actions = Vec::new();
  let results: HashMap<InputEventId, InputEventResult> =
    host.take_handled().into_iter().collect();
  if input.pending.is_empty() {
    return actions;
  }
  let now = Instant::now();
  for binding in std::mem::take(&mut input.pending) {
    match results.get(&binding.event_id) {
      Some(result) => {
        log::debug!(
          "key {:?}: page reported bits {:#x}",
          binding.code,
          result.bits()
        );
        if result.intersects(
          InputEventResult::DefaultPrevented | InputEventResult::Consumed,
        ) {
          continue;
        }
      }
      None if now < binding.deadline => {
        input.pending.push(binding);
        continue;
      }
      None => {
        log::debug!("key {:?}: no handled report within timeout", binding.code)
      }
    }
    actions.push(run_binding(binding.code, host, ui, input));
  }
  actions
}

/// Our normal-mode bindings, run once the page has declined the key.
fn run_binding(
  code: KeyCode,
  host: &mut ServoHost,
  ui: &mut UiState,
  input: &mut InputState,
) -> AppAction {
  let row_px = input.cell_h as f32;
  if code != KeyCode::Char('g') {
    input.last_g_time = None;
  }
  match code {
    KeyCode::Char('q') => return AppAction::Quit,
    KeyCode::Char('o') => {
      ui.mode = AppMode::Command;
      ui.prompt.clear();
      ui.dirty = true;
    }
    KeyCode::Char('O') => {
      ui.mode = AppMode::Command;
      ui.prompt.set(&ui.url);
      ui.dirty = true;
    }
    KeyCode::Char('r') => {
      host.reload();
      ui.set_status("Reloading");
    }
    KeyCode::Char('H') => {
      host.go_back();
      ui.set_status("Back");
    }
    KeyCode::Char('L') => {
      host.go_forward();
      ui.set_status("Forward");
    }
    KeyCode::Char('+') | KeyCode::Char('=') => {
      let new_zoom = (host.zoom() * 1.1).min(10.0);
      host.set_page_zoom(new_zoom);
      ui.zoom = host.zoom();
      ui.set_status(format!("Zoom {:.0}%", ui.zoom * 100.0));
    }
    KeyCode::Char('-') | KeyCode::Char('_') => {
      let new_zoom = (host.zoom() / 1.1).max(0.1);
      host.set_page_zoom(new_zoom);
      ui.zoom = host.zoom();
      ui.set_status(format!("Zoom {:.0}%", ui.zoom * 100.0));
    }
    // Three terminal rows per step; negative dy scrolls the page down.
    KeyCode::Char('j') => host.scroll_by_px(0.0, -3.0 * row_px),
    KeyCode::Char('k') => host.scroll_by_px(0.0, 3.0 * row_px),
    KeyCode::Char('G') => host.scroll_to_bottom(),
    KeyCode::Char('g') => {
      let now = Instant::now();
      match input.last_g_time {
        Some(prev) if now.duration_since(prev) < Duration::from_millis(500) => {
          host.scroll_to_top();
          input.last_g_time = None;
        }
        _ => input.last_g_time = Some(now),
      }
    }
    _ => {}
  }
  AppAction::Continue
}

/// Handle a mouse event by mapping coordinates to the page area.
pub fn handle_mouse_event(
  event: MouseEvent,
  host: &ServoHost,
  ui: &mut UiState,
  page_area: Rect,
  cell_px: (u32, u32),
) {
  let col = event.column;
  let row = event.row;

  // Check if within page area
  if col >= page_area.x
    && col < page_area.x + page_area.width
    && row >= page_area.y
    && row < page_area.y + page_area.height
  {
    let cell_x = col - page_area.x;
    let cell_y = row - page_area.y;

    // Pixel center of the target cell
    let px_x = (cell_x as f32 + 0.5) * cell_px.0 as f32;
    let px_y = (cell_y as f32 + 0.5) * cell_px.1 as f32;

    match event.kind {
      MouseEventKind::Moved => {
        host.send_mouse(px_x, px_y, None, false);
      }
      MouseEventKind::Down(btn) => {
        if let Some(b) = map_button(btn) {
          host.send_mouse(px_x, px_y, Some(b), true);
        }
      }
      MouseEventKind::Up(btn) => {
        if let Some(b) = map_button(btn) {
          host.send_mouse(px_x, px_y, Some(b), false);
        }
      }
      MouseEventKind::Drag(btn) => {
        let b = map_button(btn);
        host.send_mouse(px_x, px_y, b, true);
      }
      MouseEventKind::ScrollDown => {
        host.scroll_by_px(0.0, -(3.0 * cell_px.1 as f32));
      }
      MouseEventKind::ScrollUp => {
        host.scroll_by_px(0.0, 3.0 * cell_px.1 as f32);
      }
      MouseEventKind::ScrollLeft => {
        host.scroll_by_px(3.0 * cell_px.0 as f32, 0.0);
      }
      MouseEventKind::ScrollRight => {
        host.scroll_by_px(-(3.0 * cell_px.0 as f32), 0.0);
      }
    }
  } else if row == 0
    && matches!(event.kind, MouseEventKind::Down(MouseButton::Left))
  {
    // Clicking URL bar opens command mode prefilled with current URL
    ui.mode = AppMode::Command;
    ui.prompt.set(&ui.url);
    ui.dirty = true;
  }
}

fn map_button(btn: MouseButton) -> Option<servo::MouseButton> {
  match btn {
    MouseButton::Left => Some(servo::MouseButton::Left),
    MouseButton::Middle => Some(servo::MouseButton::Middle),
    MouseButton::Right => Some(servo::MouseButton::Right),
  }
}

pub fn handle_paste(text: &str, host: &ServoHost, ui: &mut UiState) {
  match ui.mode {
    AppMode::Command => {
      ui.prompt.insert_str(text);
      ui.dirty = true;
    }
    AppMode::Normal | AppMode::Hints => {
      for c in text.chars() {
        host.send_char(c);
      }
    }
  }
}

pub fn normalize_url(input: &str) -> String {
  let trimmed = input.trim();
  if trimmed.is_empty() {
    return "about:blank".to_string();
  }
  if trimmed.starts_with("http://")
    || trimmed.starts_with("https://")
    || trimmed.starts_with("file://")
    || trimmed.starts_with("about:")
    || trimmed.starts_with("data:")
  {
    trimmed.to_string()
  } else if trimmed.starts_with('/') {
    format!("file://{trimmed}")
  } else {
    format!("https://{trimmed}")
  }
}

fn code_for_char(c: char) -> Code {
  match c {
    'a'..='z' | 'A'..='Z' => match c.to_ascii_uppercase() {
      'A' => Code::KeyA,
      'B' => Code::KeyB,
      'C' => Code::KeyC,
      'D' => Code::KeyD,
      'E' => Code::KeyE,
      'F' => Code::KeyF,
      'G' => Code::KeyG,
      'H' => Code::KeyH,
      'I' => Code::KeyI,
      'J' => Code::KeyJ,
      'K' => Code::KeyK,
      'L' => Code::KeyL,
      'M' => Code::KeyM,
      'N' => Code::KeyN,
      'O' => Code::KeyO,
      'P' => Code::KeyP,
      'Q' => Code::KeyQ,
      'R' => Code::KeyR,
      'S' => Code::KeyS,
      'T' => Code::KeyT,
      'U' => Code::KeyU,
      'V' => Code::KeyV,
      'W' => Code::KeyW,
      'X' => Code::KeyX,
      'Y' => Code::KeyY,
      'Z' => Code::KeyZ,
      _ => Code::Unidentified,
    },
    '0' => Code::Digit0,
    '1' => Code::Digit1,
    '2' => Code::Digit2,
    '3' => Code::Digit3,
    '4' => Code::Digit4,
    '5' => Code::Digit5,
    '6' => Code::Digit6,
    '7' => Code::Digit7,
    '8' => Code::Digit8,
    '9' => Code::Digit9,
    ' ' => Code::Space,
    '\n' | '\r' => Code::Enter,
    '\t' => Code::Tab,
    '-' | '_' => Code::Minus,
    '=' | '+' => Code::Equal,
    '[' | '{' => Code::BracketLeft,
    ']' | '}' => Code::BracketRight,
    ';' | ':' => Code::Semicolon,
    '\'' | '"' => Code::Quote,
    '`' | '~' => Code::Backquote,
    '\\' | '|' => Code::Backslash,
    ',' | '<' => Code::Comma,
    '.' | '>' => Code::Period,
    '/' | '?' => Code::Slash,
    _ => Code::Unidentified,
  }
}

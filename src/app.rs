use std::io::{self, BufWriter};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event};
use crossterm::execute;
use dpi::PhysicalSize;
use ratatui::Terminal;
use ratatui::backend::{Backend, CrosstermBackend};
use ratatui::layout::Rect;

use crate::GraphicsMode;
use crate::input::{
  AppAction, InputState, handle_key_event, handle_mouse_event, handle_paste,
  resolve_pending,
};
use crate::servo_host::ServoHost;
use crate::term::Session;
use crate::term::caps::Caps;
use crate::term::kitty::{KittyRenderer, Placement};
use crate::term::render::PageRenderer;
use crate::ui::{AppMode, UiState, draw_ui};

static TERMINATE_REQUESTED: std::sync::atomic::AtomicBool =
  std::sync::atomic::AtomicBool::new(false);

extern "C" fn handle_signal(_: libc::c_int) {
  TERMINATE_REQUESTED.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub fn run(url: &str, fps: u32, graphics: GraphicsMode) -> anyhow::Result<()> {
  // 1. Enter raw mode and set up cleanup session
  let mut session = Session::enter()?;

  // Install signal handler for clean exit on SIGINT / SIGTERM
  for signal in [libc::SIGINT, libc::SIGTERM] {
    // SAFETY: handle_signal only stores to an atomic, which is
    // async-signal-safe.
    let prev = unsafe {
      libc::signal(signal, handle_signal as *const () as libc::sighandler_t)
    };
    if prev == libc::SIG_ERR {
      return Err(io::Error::last_os_error().into());
    }
  }

  // 2. Probe terminal capabilities while in raw mode before any crossterm reads
  let caps = Caps::probe(session.tty())?;

  // 3. Verify terminal support. `auto` accepts the terminals we expect to
  //    work and that answered the Kitty graphics query; `kitty` and
  //    `direct` skip both checks so any terminal can be tried.
  let lower_term = caps.terminal.to_lowercase();
  let is_tmux = lower_term.contains("tmux");
  let is_wezterm = lower_term.contains("wezterm");
  let is_known = lower_term.contains("ghostty") || is_wezterm;

  let allowed = match graphics {
    GraphicsMode::Auto => is_known && caps.kitty_graphics,
    GraphicsMode::Kitty | GraphicsMode::Direct => true,
  };
  // WezTerm has Kitty graphics but not Unicode placeholders.
  let placement = match graphics {
    GraphicsMode::Auto if is_wezterm => Placement::Direct,
    GraphicsMode::Auto | GraphicsMode::Kitty => Placement::Placeholder,
    GraphicsMode::Direct => Placement::Direct,
  };

  if is_tmux || !allowed {
    session.restore();
    drop(session);
    let graphics_reply = if caps.kitty_graphics { "ok" } else { "none" };
    eprintln!(
      "sergho needs a terminal with Kitty graphics, outside tmux \
       (detected '{}', graphics query: {graphics_reply}).",
      caps.terminal
    );
    if !is_tmux {
      eprintln!(
        "To try this terminal anyway: sergho --graphics direct (or kitty, \
         if it supports Unicode placeholders)"
      );
    }
    std::process::exit(3);
  }

  // 4. Enter alternate screen, hide cursor, push keyboard flags, enable mouse
  session.enter_alt_screen()?;

  // 5. Initialize Ratatui terminal. Clear through the backend:
  //    Terminal::clear queries the cursor position via crossterm, which
  //    writes that query to stdout (now /dev/null).
  let backend =
    CrosstermBackend::new(BufWriter::new(session.tty().try_clone()?));
  let mut terminal = Terminal::new(backend)?;
  terminal.backend_mut().clear()?;

  // 6. Layout geometry: Row 1 = URL bar, Rows 2..N-1 = page area, Row N =
  //    status
  let (mut cols, mut total_rows) = caps.cells;
  let (cell_w, cell_h) = caps.cell_px;
  let mut page_rows = total_rows.saturating_sub(2).max(1);
  let mut page_area = Rect::new(0, 1, cols, page_rows);

  // 7. Sizing rule: viewport px = cols * cell_w by rows * cell_h
  let mut px_w = page_area.width as u32 * cell_w;
  let mut px_h = page_area.height as u32 * cell_h;
  let mut host = ServoHost::new(url, PhysicalSize::new(px_w, px_h))?;

  // 8. Initialize Kitty graphics renderer
  let mut renderer =
    KittyRenderer::new(1, session.tty().try_clone()?, placement)?;
  renderer.set_area(page_area, (cell_w, cell_h))?;

  // 9. Initialize UI state
  let mut ui = UiState::new(url);

  // 10. Event loop state
  let frame_interval = Duration::from_secs_f64(1.0 / (fps as f64).max(1.0));
  let mut last_submit = Instant::now();
  let mut has_new_frame = false;
  let mut input = InputState::new(cell_h);
  let mut pending_resize: Option<(u16, u16, Instant)> = None;

  // Rate calculation state
  let mut submit_count_window = 0u32;
  let mut window_start = Instant::now();
  let mut _achieved_fps = 0.0f64;

  // Initial draw of the chrome
  execute!(
    terminal.backend_mut(),
    crossterm::terminal::BeginSynchronizedUpdate
  )?;
  terminal.draw(|f| {
    draw_ui(f, &ui, &renderer);
  })?;
  execute!(
    terminal.backend_mut(),
    crossterm::terminal::EndSynchronizedUpdate
  )?;
  ui.dirty = false;

  // Main loop
  let mut crashed = false;
  let mut first_frame_submitted = false;

  while !crashed
    && !TERMINATE_REQUESTED.load(std::sync::atomic::Ordering::Relaxed)
  {
    // Poll timeout: 8ms default, shortened when a frame is waiting for its
    // pacing slot
    let now = Instant::now();
    let poll_duration = if has_new_frame {
      frame_interval
        .saturating_sub(now.duration_since(last_submit))
        .min(Duration::from_millis(8))
    } else {
      Duration::from_millis(8)
    };

    if event::poll(poll_duration)? {
      match event::read()? {
        Event::Key(key) => {
          let action = handle_key_event(key, &mut host, &mut ui, &mut input)?;
          if apply_action(action, &mut host, &mut ui) {
            break;
          }
        }
        Event::Mouse(mouse) => {
          handle_mouse_event(
            mouse,
            &host,
            &mut ui,
            page_area,
            (cell_w, cell_h),
          );
        }
        Event::FocusGained => {
          host.focus();
        }
        Event::FocusLost => {
          host.blur();
        }
        Event::Paste(text) => {
          handle_paste(&text, &host, &mut ui);
        }
        Event::Resize(new_cols, new_rows) => {
          pending_resize = Some((
            new_cols,
            new_rows,
            Instant::now() + Duration::from_millis(100),
          ));
        }
      }
    }

    // Handle debounced resize
    if let Some((new_cols, new_rows, deadline)) = pending_resize
      && Instant::now() >= deadline
    {
      pending_resize = None;
      cols = new_cols;
      total_rows = new_rows;
      page_rows = total_rows.saturating_sub(2).max(1);
      page_area = Rect::new(0, 1, cols, page_rows);
      px_w = page_area.width as u32 * cell_w;
      px_h = page_area.height as u32 * cell_h;

      host.resize(PhysicalSize::new(px_w, px_h));
      renderer.set_area(page_area, (cell_w, cell_h))?;
      terminal.autoresize()?;
      ui.dirty = true;
    }

    // Spin Servo once
    if host.pump() {
      has_new_frame = true;
    }

    // Bindings parked behind the page's handled-status report (two-tier
    // dispatch)
    let mut quit = false;
    for action in resolve_pending(&mut input, &mut host, &mut ui) {
      quit |= apply_action(action, &mut host, &mut ui);
    }
    if quit {
      break;
    }

    // Process any link hints arrived from Servo
    if let Some(hints) = host.take_link_hints() {
      if ui.mode == AppMode::Hints {
        if hints.is_empty() {
          ui.mode = AppMode::Normal;
          ui.set_status("No visible clickable links");
        } else {
          ui.active_hints = hints;
          ui.clear_status();
        }
        ui.dirty = true;
      } else {
        host.clear_link_hints();
      }
    }

    if host.crashed() {
      crashed = true;
      break;
    }

    // Update pointer shape via OSC 22
    session.set_cursor_shape(host.cursor());

    // Sync UI chrome state from host
    if let Some(url) = host.url() {
      let u_str = url.to_string();
      if ui.url != u_str {
        ui.url = u_str;
        ui.dirty = true;
      }
    }
    if let Some(title) = host.title()
      && ui.title != title
    {
      ui.title = title;
      ui.dirty = true;
    }
    let ls = host.load_status();
    if ui.load_status != Some(ls) {
      ui.load_status = Some(ls);
      ui.dirty = true;
    }
    let in_focus = host.has_input_focus();
    if ui.has_input_focus != in_focus {
      ui.has_input_focus = in_focus;
      ui.dirty = true;
    }

    // Frame submission paced to requested FPS
    let now = Instant::now();
    if has_new_frame
      && now.duration_since(last_submit) >= frame_interval
      && let Some(frame) = host.frame()
      && frame.width() == px_w
      && frame.height() == px_h
    {
      renderer.submit(frame)?;
      last_submit = now;
      has_new_frame = false;
      submit_count_window += 1;

      if !first_frame_submitted {
        first_frame_submitted = true;
        if std::env::var_os("SERGHO_PANIC_TEST").is_some() {
          panic!("SERGHO_PANIC_TEST triggered after first frame submission");
        }
      }
    }

    // Update FPS estimate
    let window_elapsed = now.duration_since(window_start);
    if window_elapsed >= Duration::from_millis(500) {
      _achieved_fps =
        (submit_count_window as f64) / window_elapsed.as_secs_f64();
      submit_count_window = 0;
      window_start = now;
    }

    // Expire status message after 3 seconds
    if let Some((_, created)) = ui.status_msg
      && created.elapsed() >= Duration::from_secs(3)
    {
      ui.status_msg = None;
      ui.dirty = true;
    }

    // Only redraw Ratatui UI when something in chrome changed
    if ui.dirty {
      execute!(
        terminal.backend_mut(),
        crossterm::terminal::BeginSynchronizedUpdate
      )?;
      terminal.draw(|f| {
        draw_ui(f, &ui, &renderer);
      })?;
      execute!(
        terminal.backend_mut(),
        crossterm::terminal::EndSynchronizedUpdate
      )?;
      ui.dirty = false;
    }
  }

  // Clean exit ordering: delete the image while still on the alternate screen,
  // then
  // restore the terminal. Servo's threads can still print until the host is
  // gone, so
  // stdout and stderr only come back after it is dropped.
  drop(renderer);
  session.restore_terminal();
  drop(host);
  drop(session);

  if crashed {
    eprintln!("Servo pipeline crashed during session.");
    std::process::exit(1);
  }

  Ok(())
}

/// Apply a key-handler action. Returns true when the loop should exit.
fn apply_action(
  action: AppAction,
  host: &mut ServoHost,
  ui: &mut UiState,
) -> bool {
  match action {
    AppAction::Quit => true,
    AppAction::LoadUrl(new_url) => {
      if ui.mode == AppMode::Hints {
        host.clear_link_hints();
        ui.mode = AppMode::Normal;
        ui.hint_input.clear();
        ui.active_hints.clear();
      }
      ui.url = new_url.to_string();
      ui.title.clear();
      ui.dirty = true;
      host.load(new_url);
      false
    }
    AppAction::Continue => false,
  }
}

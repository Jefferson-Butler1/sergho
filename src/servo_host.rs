//! Headless Servo host for sergho. Single-threaded; all methods must be called
//! from the thread that constructed `ServoHost`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use dpi::PhysicalSize;
use euclid::Scale;
use servo::{
  Code, Cursor, DeviceIntPoint, DeviceIntRect, DevicePoint, EmbedderControl,
  EmbedderControlId, EventLoopWaker, InputEvent, InputEventId,
  InputEventResult, JSValue, JavaScriptEvaluationError, Key, KeyState,
  KeyboardEvent, LoadStatus, Location, Modifiers, MouseButton,
  MouseButtonAction, MouseButtonEvent, MouseMoveEvent, Opts, Preferences,
  RenderingContext, RgbaImage, Scroll, Servo, ServoBuilder,
  SoftwareRenderingContext, WebView, WebViewBuilder, WebViewDelegate,
  WebViewPoint, WheelDelta, WheelEvent, WheelMode,
};
use url::Url;

/// Woken from Servo's worker threads; drained by the main loop. `Send + Sync`
/// as required
/// by `EventLoopWaker` (embedder-traits/lib.rs:239).
#[derive(Clone)]
struct Waker(Arc<AtomicBool>);

impl EventLoopWaker for Waker {
  fn clone_box(&self) -> Box<dyn EventLoopWaker> {
    Box::new(self.clone())
  }

  fn wake(&self) {
    self.0.store(true, Ordering::Release);
  }
}

/// The `WebViewDelegate`. Deliberately owns NO `Servo`/`WebView` strong handle,
/// avoiding any `Rc` cycle (see `docs/research/servo-embedding.md` §2.4).
#[derive(Default)]
struct Shared {
  dirty: Cell<bool>,
  crashed: Cell<bool>,
  cursor: Cell<Cursor>,
  handled: RefCell<Vec<(InputEventId, InputEventResult)>>,
  input_focused: Cell<bool>,
  /// Id of the input-method control Servo asked us to show, so that hiding some
  /// other
  /// control (a select popup, a dialog) does not clear focus tracking.
  input_control_id: Cell<Option<EmbedderControlId>>,
}

impl WebViewDelegate for Shared {
  // servo/webview_delegate.rs:952 — called when a new frame is ready to paint.
  fn notify_new_frame_ready(&self, webview: WebView) {
    webview.paint(); // servo/webview.rs:755 (does make_current itself)
    self.dirty.set(true);
  }

  // servo/webview_delegate.rs:975 — called when a pipeline crashes.
  fn notify_crashed(
    &self,
    _webview: WebView,
    reason: String,
    _backtrace: Option<String>,
  ) {
    log::error!("servo pipeline crashed: {reason}");
    self.crashed.set(true);
  }

  // servo/webview_delegate.rs:947 — called when CSS pointer shape changes.
  fn notify_cursor_changed(&self, _webview: WebView, cursor: Cursor) {
    self.cursor.set(cursor);
  }

  // servo/webview_delegate.rs:967 — called when an input event has been
  // handled.
  fn notify_input_event_handled(
    &self,
    _webview: WebView,
    event_id: InputEventId,
    result: InputEventResult,
  ) {
    self.handled.borrow_mut().push((event_id, result));
  }

  // servo/webview_delegate.rs:1054 — called when an editable element is
  // focused.
  fn show_embedder_control(
    &self,
    _webview: WebView,
    embedder_control: EmbedderControl,
  ) {
    if let EmbedderControl::InputMethod(_) = embedder_control {
      self.input_control_id.set(Some(embedder_control.id()));
      self.input_focused.set(true);
    }
    // Every other control (dialogs, selects, pickers) drops here and
    // auto-answers.
  }

  // servo/webview_delegate.rs:1059 — called when a control goes away. Only the
  // input-method control we recorded means the editable element lost focus.
  fn hide_embedder_control(
    &self,
    _webview: WebView,
    control_id: EmbedderControlId,
  ) {
    if self.input_control_id.get() == Some(control_id) {
      self.input_control_id.set(None);
      self.input_focused.set(false);
    }
  }
}

/// Headless Servo host.
///
/// Struct field order determines drop order: webview -> servo -> context.
/// Rust drops struct fields in declaration order (see `docs/PLAN.md` §2 and
/// §8.1).
#[allow(dead_code)]
pub struct ServoHost {
  webview: WebView,
  servo: Servo,
  context: Rc<SoftwareRenderingContext>,
  shared: Rc<Shared>,
  waker: Waker,
  frame: Option<RgbaImage>,
  mouse_pos: Cell<DevicePoint>,
  zoom: Cell<f32>,
  pending_link_hints: Rc<RefCell<Option<Vec<String>>>>,
}

#[allow(dead_code)]
impl ServoHost {
  /// Create a new headless Servo instance loading `url` at `size`.
  ///
  /// Single-threaded: must be called from the main thread.
  pub fn new(url: &str, size: PhysicalSize<u32>) -> anyhow::Result<Self> {
    // paint-api/rendering_context.rs:296. Creating this sets
    // LIBGL_ALWAYS_SOFTWARE=1
    // in the process environment; must happen first thing before threads start.
    let context =
      Rc::new(SoftwareRenderingContext::new(size).map_err(|e| {
        anyhow::anyhow!("Failed to create SoftwareRenderingContext: {e:?}")
      })?);
    context.make_current().map_err(|e| {
      anyhow::anyhow!("Failed to make rendering context current: {e:?}")
    })?;

    // Must be installed before ServoBuilder::build(): Servo::new calls
    // prewarm_tls
    // (servo/servo.rs:999).
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    // Preferences: use default() to pick up proxy from env and populate
    // user_agent.
    // Apply overrides required by the plan (docs/PLAN.md §2).
    let prefs = Preferences {
      layout_grid_enabled: true,
      // layout_writing_mode_enabled stays off (Servo's default). In Servo
      // 0.5 it mis-sizes vertical inline-blocks and can hang layout, so
      // `writing-mode: vertical-*` text is drawn horizontally instead.
      dom_webxr_enabled: false,
      dom_gamepad_enabled: false,
      dom_sharedworker_enabled: false,
      dom_webgpu_enabled: false,
      dom_webgl2_enabled: false,
      media_glvideo_enabled: false,
      accessibility_enabled: true,
      ..Default::default()
    };

    // hard_fail = false: display failure page on content failure instead of
    // aborting.
    let opts = Opts {
      hard_fail: false,
      ..Default::default()
    };

    let waker = Waker(Arc::new(AtomicBool::new(true)));
    let servo = ServoBuilder::default()
      .opts(opts)
      .preferences(prefs)
      .event_loop_waker(Box::new(waker.clone()))
      .build();
    // NOTE: do NOT call servo.setup_logging(); env_logger handles logging.

    let shared = Rc::new(Shared::default());
    let parsed_url = Url::parse(url)?;
    let webview = WebViewBuilder::new(&servo, context.clone())
      .url(parsed_url)
      .hidpi_scale_factor(Scale::new(1.0)) // Terminal: 1.0
      .delegate(shared.clone())
      .build();

    Ok(Self {
      webview,
      servo,
      context,
      shared,
      waker,
      frame: None,
      mouse_pos: Cell::new(DevicePoint::zero()),
      zoom: Cell::new(1.0),
      pending_link_hints: Rc::new(RefCell::new(None)),
    })
  }

  /// Spin the Servo event loop once (non-blocking).
  ///
  /// Returns true when a new frame was read back from the rendering context.
  pub fn pump(&mut self) -> bool {
    self.waker.0.store(false, Ordering::Release);
    self.servo.spin_event_loop();
    if !self.shared.dirty.replace(false) {
      return false;
    }
    // notify_new_frame_ready already called webview.paint().
    // read_to_image reads the back buffer, so no present() call is required.
    let rect = DeviceIntRect::from_origin_and_size(
      DeviceIntPoint::zero(),
      self.context.size2d().to_i32(),
    );
    if let Some(image) = self.context.read_to_image(rect) {
      self.frame = Some(image);
      return true;
    }
    false
  }

  /// True if Servo asked to be spun since the last `pump()`.
  pub fn wants_spin(&self) -> bool {
    self.waker.0.load(Ordering::Acquire)
  }

  /// True if a webview pipeline crashed.
  pub fn crashed(&self) -> bool {
    self.shared.crashed.get()
  }

  /// The latest rendered RGBA frame buffer, if available.
  pub fn frame(&self) -> Option<&RgbaImage> {
    self.frame.as_ref()
  }

  /// Viewport size from the rendering context.
  pub fn size(&self) -> PhysicalSize<u32> {
    self.context.size()
  }

  /// Current URL of the webview.
  pub fn url(&self) -> Option<Url> {
    self.webview.url()
  }

  /// Current page title of the webview.
  pub fn title(&self) -> Option<String> {
    self.webview.page_title()
  }

  /// Current load status of the webview.
  pub fn load_status(&self) -> LoadStatus {
    self.webview.load_status()
  }

  /// Load a new URL.
  pub fn load(&self, url: Url) {
    self.webview.load(url);
  }

  /// Reload the current page.
  pub fn reload(&self) {
    self.webview.reload();
  }

  /// Go back one entry in history if possible.
  pub fn go_back(&self) {
    if self.webview.can_go_back() {
      self.webview.go_back(1);
    }
  }

  /// Go forward one entry in history if possible.
  pub fn go_forward(&self) {
    if self.webview.can_go_forward() {
      self.webview.go_forward(1);
    }
  }

  /// Resize the webview. WebView::resize also resizes the rendering context.
  pub fn resize(&mut self, size: PhysicalSize<u32>) {
    self.webview.resize(size);
    self.frame = None;
  }

  /// Current page zoom factor.
  pub fn zoom(&self) -> f32 {
    self.zoom.get()
  }

  /// Set page zoom factor (clamped to [0.1, 10.0]).
  pub fn set_page_zoom(&self, zoom: f32) {
    let clamped = zoom.clamp(0.1, 10.0);
    self.zoom.set(clamped);
    self.webview.set_page_zoom(clamped);
  }

  /// Focus the webview.
  pub fn focus(&self) {
    self.webview.focus();
  }

  /// Blur the webview.
  pub fn blur(&self) {
    self.webview.blur();
  }

  /// Whether an editable form element (<input>, <textarea>) currently has input
  /// focus.
  pub fn has_input_focus(&self) -> bool {
    self.shared.input_focused.get()
  }

  /// Blur any active editable element in DOM.
  pub fn blur_active_element(&self) {
    self.shared.input_focused.set(false);
    self.evaluate_javascript(
      "if (document.activeElement) document.activeElement.blur()",
      |_| {},
    );
  }

  /// Send a single key event (Down, Up, or Repeat) returning the event ID.
  pub fn send_key_event(
    &self,
    state: KeyState,
    key: Key,
    code: Code,
    modifiers: Modifiers,
    repeat: bool,
  ) -> InputEventId {
    let event = KeyboardEvent::new_without_event(
      state,
      key,
      code,
      Location::Standard,
      modifiers,
      repeat,
      /* is_composing */ false,
    );
    self.webview.notify_input_event(InputEvent::Keyboard(event))
  }

  /// Drain all input event results reported by Servo since the last call.
  pub fn take_handled(&self) -> Vec<(InputEventId, InputEventResult)> {
    std::mem::take(&mut *self.shared.handled.borrow_mut())
  }

  /// Current CSS pointer shape reported by Servo.
  pub fn cursor(&self) -> Cursor {
    self.shared.cursor.get()
  }

  /// Send a key press (down then up).
  pub fn send_key(&self, key: Key, code: Code, modifiers: Modifiers) {
    self.send_key_event(KeyState::Down, key.clone(), code, modifiers, false);
    self.send_key_event(KeyState::Up, key, code, modifiers, false);
  }

  /// Send a printable character.
  pub fn send_char(&self, c: char) {
    let mods = if c.is_uppercase() {
      Modifiers::SHIFT
    } else {
      Modifiers::empty()
    };
    self.send_key(Key::Character(c.to_string()), code_for_char(c), mods);
  }

  /// Send mouse motion and/or button click.
  /// Coordinates are in device pixels relative to the webview top-left.
  pub fn send_mouse(
    &self,
    x: f32,
    y: f32,
    button: Option<MouseButton>,
    down: bool,
  ) {
    let point: WebViewPoint = DevicePoint::new(x, y).into();
    let current_cursor = self.mouse_pos.get();
    let new_cursor = DevicePoint::new(x, y);
    if current_cursor != new_cursor {
      self.mouse_pos.set(new_cursor);
      self
        .webview
        .notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(point)));
    }
    if let Some(button) = button {
      let action = if down {
        MouseButtonAction::Down
      } else {
        MouseButtonAction::Up
      };
      self.webview.notify_input_event(InputEvent::MouseButton(
        MouseButtonEvent::new(action, button, point),
      ));
    }
  }

  /// Scroll the page by pixels using a wheel event.
  ///
  /// Sends ONLY the wheel event: Servo synthesizes the scroll event itself.
  /// Negative dy scrolls down (reveals content below).
  pub fn scroll_by_px(&self, dx: f32, dy: f32) {
    self
      .webview
      .notify_input_event(InputEvent::Wheel(WheelEvent::new(
        WheelDelta {
          x: dx as f64,
          y: dy as f64,
          z: 0.0,
          mode: WheelMode::DeltaPixel,
        },
        WebViewPoint::Device(self.mouse_pos.get()),
      )));
  }

  /// Programmatic scroll to the top of the scrollable area under cursor.
  pub fn scroll_to_top(&self) {
    self.webview.notify_scroll_event(
      Scroll::Start,
      WebViewPoint::Device(self.mouse_pos.get()),
    );
  }

  /// Programmatic scroll to the bottom of the scrollable area under cursor.
  pub fn scroll_to_bottom(&self) {
    self.webview.notify_scroll_event(
      Scroll::End,
      WebViewPoint::Device(self.mouse_pos.get()),
    );
  }

  /// Evaluate JavaScript string with a completion callback.
  pub fn evaluate_javascript<T: ToString>(
    &self,
    script: T,
    callback: impl FnOnce(Result<JSValue, JavaScriptEvaluationError>) + 'static,
  ) {
    self.webview.evaluate_javascript(script, callback);
  }

  /// Trigger a requestAnimationFrame callback to nudge frame generation.
  pub fn nudge_frame(&self) {
    self.evaluate_javascript("window.requestAnimationFrame(() => {})", |_| {});
  }

  /// Request asynchronous generation and display of link hints.
  pub fn request_link_hints(&self) {
    *self.pending_link_hints.borrow_mut() = None;
    let pending = self.pending_link_hints.clone();
    self.show_link_hints(move |hints| {
      *pending.borrow_mut() = Some(hints);
    });
  }

  /// Take any newly arrived link hints from an asynchronous request.
  pub fn take_link_hints(&self) -> Option<Vec<String>> {
    self.pending_link_hints.borrow_mut().take()
  }

  /// Inject link hint badges into DOM and return the list of hint codes.
  pub fn show_link_hints(&self, callback: impl FnOnce(Vec<String>) + 'static) {
    const INJECT_HINTS_JS: &str = r#"
        (() => {
          document.querySelectorAll('.__sergho_hint_badge').forEach(e => e.remove());
          window.__sergho_hints = {};
          const chars = 'asdfjklghweruionmcv';
          const candidates = Array.from(document.querySelectorAll('a[href], button, input:not([type=hidden]), textarea, select, [role="button"], [onclick]'));
          const visible = candidates.filter(el => {
            const r = el.getBoundingClientRect();
            if (r.width <= 0 || r.height <= 0) return false;
            if (r.bottom < 0 || r.top > window.innerHeight) return false;
            if (r.right < 0 || r.left > window.innerWidth) return false;
            const style = window.getComputedStyle(el);
            return style.visibility !== 'hidden' && style.display !== 'none';
          });

          // Deduplicate elements that have nearly identical top-left
          // coordinates
          const deduplicated = [];
          for (const el of visible) {
            const r = el.getBoundingClientRect();
            const dup = deduplicated.some(existing => {
              const er = existing.getBoundingClientRect();
              return Math.abs(r.left - er.left) < 4 && Math.abs(r.top - er.top) < 4;
            });
            if (!dup) deduplicated.push(el);
          }

          const count = deduplicated.length;
          if (count === 0) return "";

          // Prefix-free hint generation:
          // Top elements get 1-letter home-row hints, remaining get 2-letter
          // hints.
          const n = chars.length;
          let hints = [];
          if (count <= n) {
            for (let i = 0; i < count; i++) hints.push(chars[i]);
          } else {
            const p = Math.min(n, Math.floor((count - n + (n - 2)) / (n - 1)));
            const singleChars = chars.slice(0, n - p);
            const prefixChars = chars.slice(n - p);
            for (let i = 0; i < singleChars.length; i++) hints.push(singleChars[i]);
            for (let i = 0; i < prefixChars.length; i++) {
              for (let j = 0; j < n; j++) {
                hints.push(prefixChars[i] + chars[j]);
                if (hints.length === count) break;
              }
              if (hints.length === count) break;
            }
          }

          const result = [];
          deduplicated.forEach((el, idx) => {
            const hint = hints[idx];
            window.__sergho_hints[hint] = el;
            result.push(hint);
            const r = el.getBoundingClientRect();
            const badge = document.createElement('span');
            badge.className = '__sergho_hint_badge';
            badge.dataset.hint = hint;
            badge.textContent = hint.toUpperCase();
            badge.style.cssText = 'position:fixed;z-index:2147483647;background:#fcc21b;color:#111;font-family:monospace;font-size:11px;font-weight:bold;line-height:12px;border:1px solid #111;padding:1px 3px;border-radius:2px;box-shadow:0 1px 3px rgba(0,0,0,0.5);pointer-events:none;';
            badge.style.left = Math.max(0, Math.round(r.left)) + 'px';
            badge.style.top = Math.max(0, Math.round(r.top)) + 'px';
            document.documentElement.appendChild(badge);
          });
          window.requestAnimationFrame(() => {});
          return result.join(",");
        })()
        "#;
    self.evaluate_javascript(INJECT_HINTS_JS, |res| {
      let hints = match res {
        Ok(JSValue::String(s)) => s
          .split(',')
          .filter(|x| !x.is_empty())
          .map(String::from)
          .collect(),
        _ => Vec::new(),
      };
      callback(hints);
    });
    self.nudge_frame();
  }

  /// Filter visible hint badges by prefix and highlight matched character.
  pub fn filter_link_hints(&self, prefix: &str) {
    let clean_prefix = prefix.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!(
      r#"
            (() => {{
              const prefix = "{clean_prefix}".toUpperCase();
              document.querySelectorAll('.__sergho_hint_badge').forEach(b => {{
                const hint = (b.dataset.hint || '').toUpperCase();
                if (hint.startsWith(prefix)) {{
                  b.style.display = 'inline-block';
                  if (prefix.length > 0) {{
                    b.innerHTML = '<span style="color:#666;text-decoration:underline">' + hint.substring(0, prefix.length) + '</span>' + hint.substring(prefix.length);
                  }} else {{
                    b.textContent = hint;
                  }}
                }} else {{
                  b.style.display = 'none';
                }}
              }});
              window.requestAnimationFrame(() => {{}});
            }})()
            "#
    );
    self.evaluate_javascript(script, |_| {});
    self.nudge_frame();
  }

  /// Activate a link hint by key, triggering a click or focus on the matching
  /// element.
  pub fn activate_link_hint(&self, key: &str) {
    *self.pending_link_hints.borrow_mut() = None;
    let clean_key = key.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!(
      r#"
            (() => {{
              const el = window.__sergho_hints ? window.__sergho_hints['{clean_key}'] : null;
              if (el) {{
                el.click();
                if (el.focus) el.focus();
              }}
              document.querySelectorAll('.__sergho_hint_badge').forEach(e => e.remove());
              delete window.__sergho_hints;
              window.requestAnimationFrame(() => {{}});
            }})()
            "#
    );
    self.evaluate_javascript(script, |_| {});
    self.nudge_frame();
  }

  /// Clear all link hint badges from DOM.
  pub fn clear_link_hints(&self) {
    *self.pending_link_hints.borrow_mut() = None;
    self.evaluate_javascript(
            r#"
            (() => {
              document.querySelectorAll('.__sergho_hint_badge').forEach(e => e.remove());
              delete window.__sergho_hints;
              window.requestAnimationFrame(() => {});
            })()
            "#,
            |_| {},
        );
    self.nudge_frame();
  }
}

/// Map a char to its corresponding standard keyboard `Code`.
#[allow(dead_code)]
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

#[cfg(test)]
mod tests {
  use super::*;
  use std::time::{Duration, Instant};

  #[test]
  fn test_servo_handled_status_on_input_vs_body() {
    let size = PhysicalSize::new(800, 600);
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("scratch/test_input.html");
    let url = format!("file://{}", path.display());
    let mut host = ServoHost::new(&url, size).expect("ServoHost::new");

    // Pump until page completes loading
    let start = Instant::now();
    while host.load_status() != LoadStatus::Complete {
      host.pump();
      std::thread::sleep(Duration::from_millis(5));
      if start.elapsed() > Duration::from_secs(10) {
        panic!("Timeout loading test page");
      }
    }
    for _ in 0..10 {
      host.pump();
      std::thread::sleep(Duration::from_millis(10));
    }

    let _ = host.take_handled();

    // 1. Send 'j' key press with focus on body
    let event_id1 = host.send_key_event(
      KeyState::Down,
      Key::Character("j".into()),
      Code::KeyJ,
      Modifiers::empty(),
      false,
    );
    for _ in 0..10 {
      host.pump();
      std::thread::sleep(Duration::from_millis(5));
    }
    let handled1 = host.take_handled();
    let handled1: Vec<_> =
      handled1.into_iter().map(|(id, r)| (id, r.bits())).collect();
    eprintln!("BODY 'j' handled: {handled1:?}, event_id={event_id1:?}");

    // 2. Focus the input field via javascript
    eprintln!("BEFORE FOCUS: has_input_focus={}", host.has_input_focus());
    host.evaluate_javascript(
      "document.getElementById('text-input').focus()",
      |_| {},
    );
    for _ in 0..10 {
      host.pump();
      std::thread::sleep(Duration::from_millis(10));
    }
    eprintln!("AFTER FOCUS: has_input_focus={}", host.has_input_focus());
    let _ = host.take_handled();

    // 3. Send 'j' key press into focused input
    let event_id2 = host.send_key_event(
      KeyState::Down,
      Key::Character("j".into()),
      Code::KeyJ,
      Modifiers::empty(),
      false,
    );
    for _ in 0..10 {
      host.pump();
      std::thread::sleep(Duration::from_millis(5));
    }
    let handled2 = host.take_handled();
    let handled2: Vec<_> =
      handled2.into_iter().map(|(id, r)| (id, r.bits())).collect();
    eprintln!("INPUT 'j' handled: {handled2:?}, event_id={event_id2:?}");

    // 4. Send Backspace into focused input
    let event_id3 = host.send_key_event(
      KeyState::Down,
      Key::Named(servo::NamedKey::Backspace),
      Code::Backspace,
      Modifiers::empty(),
      false,
    );
    for _ in 0..10 {
      host.pump();
      std::thread::sleep(Duration::from_millis(5));
    }
    let handled3 = host.take_handled();
    let handled3: Vec<_> =
      handled3.into_iter().map(|(id, r)| (id, r.bits())).collect();
    eprintln!("INPUT Backspace handled: {handled3:?}, event_id={event_id3:?}");

    // 5. Navigate to test_events.html and verify keydown and keyup for various
    //    keys
    let events_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("scratch/test_events.html");
    let events_url =
      url::Url::parse(&format!("file://{}", events_path.display())).unwrap();
    host.load(events_url);

    let start = Instant::now();
    while host.load_status() != LoadStatus::Complete {
      host.pump();
      std::thread::sleep(Duration::from_millis(5));
      if start.elapsed() > Duration::from_secs(10) {
        panic!("Timeout loading test_events page");
      }
    }
    for _ in 0..10 {
      host.pump();
      std::thread::sleep(Duration::from_millis(10));
    }

    let keys_to_test = [
      (Key::Character("a".into()), Code::KeyA, Modifiers::empty()),
      (
        Key::Named(servo::NamedKey::Enter),
        Code::Enter,
        Modifiers::empty(),
      ),
      (
        Key::Named(servo::NamedKey::Tab),
        Code::Tab,
        Modifiers::empty(),
      ),
      (
        Key::Named(servo::NamedKey::Backspace),
        Code::Backspace,
        Modifiers::empty(),
      ),
      (
        Key::Named(servo::NamedKey::Shift),
        Code::ShiftLeft,
        Modifiers::SHIFT,
      ),
    ];

    for (key, code, mods) in keys_to_test {
      // Key Down
      host.send_key_event(KeyState::Down, key.clone(), code, mods, false);
      for _ in 0..5 {
        host.pump();
        std::thread::sleep(Duration::from_millis(5));
      }
      // Key Up
      host.send_key_event(KeyState::Up, key, code, mods, false);
      for _ in 0..5 {
        host.pump();
        std::thread::sleep(Duration::from_millis(5));
      }
    }

    let log_content = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
    let log_clone = log_content.clone();
    host.evaluate_javascript(
      "document.getElementById('log').innerText",
      move |val| {
        if let Ok(JSValue::String(s)) = val {
          *log_clone.borrow_mut() = s;
        }
      },
    );
    for _ in 0..10 {
      host.pump();
      std::thread::sleep(Duration::from_millis(10));
    }

    let logged = log_content.borrow().clone();
    eprintln!("Recorded events:\n{logged}");

    assert!(logged.contains("DOWN: key='a'"), "Missing DOWN for 'a'");
    assert!(logged.contains("UP: key='a'"), "Missing UP for 'a'");
    assert!(
      logged.contains("DOWN: key='Enter'"),
      "Missing DOWN for Enter"
    );
    assert!(logged.contains("UP: key='Enter'"), "Missing UP for Enter");
    assert!(logged.contains("DOWN: key='Tab'"), "Missing DOWN for Tab");
    assert!(logged.contains("UP: key='Tab'"), "Missing UP for Tab");
    assert!(
      logged.contains("DOWN: key='Backspace'"),
      "Missing DOWN for Backspace"
    );
    assert!(
      logged.contains("UP: key='Backspace'"),
      "Missing UP for Backspace"
    );
    assert!(
      logged.contains("DOWN: key='Shift'"),
      "Missing DOWN for Shift"
    );
    assert!(logged.contains("UP: key='Shift'"), "Missing UP for Shift");

    // 6. Test Vimium link hints on test_input.html
    let input_url =
      url::Url::parse(&format!("file://{}", path.display())).unwrap();
    host.load(input_url);
    let start = Instant::now();
    while host.load_status() != LoadStatus::Complete {
      host.pump();
      std::thread::sleep(Duration::from_millis(5));
      if start.elapsed() > Duration::from_secs(10) {
        panic!("Timeout reloading test_input page");
      }
    }
    for _ in 0..10 {
      host.pump();
      std::thread::sleep(Duration::from_millis(10));
    }

    host.request_link_hints();
    let mut hints = Vec::new();
    let hint_start = Instant::now();
    while hint_start.elapsed() < Duration::from_secs(3) {
      host.pump();
      if let Some(h) = host.take_link_hints() {
        hints = h;
        break;
      }
      std::thread::sleep(Duration::from_millis(5));
    }
    eprintln!("Generated link hints: {hints:?}");
    assert!(!hints.is_empty(), "Link hints should not be empty");

    // Activate the first hint (which targets the text input)
    let first_hint = hints[0].clone();
    host.activate_link_hint(&first_hint);
    for _ in 0..10 {
      host.pump();
      std::thread::sleep(Duration::from_millis(10));
    }
    eprintln!(
      "AFTER ACTIVATE HINT: has_input_focus={}",
      host.has_input_focus()
    );
    assert!(
      host.has_input_focus(),
      "Activating input hint should focus the input"
    );
  }
}

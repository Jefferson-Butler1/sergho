# Task: Servo host module + headless `--screenshot` (PLAN.md milestone 1, step 2)

You are working in the `sergho` repo, a terminal web browser that embeds Servo.
This task is the first real use of the `servo` crate: make it link, render a
page headlessly, and write a PNG. No terminal UI in this step.

Read first, in this order:

1. `docs/PLAN.md` sections 1 (decisions), 2 (architecture, especially the
   `servo_host` bullet and the preference overrides), 3 (milestone 1), 7
   (dependencies), 9 (risks).
2. `docs/research/servo-embedding.md` sections 1 (headless pipeline), 2
   (event loop), 5.2 and 5.3 (preferences and opts), 5.5 (cargo features),
   8 (lifecycle), and 9 (a `servo_host.rs` sketch with file:line references
   into the crate sources). Use section 9 as the starting point; it is
   research, not tested code, so expect to fix details against the real API.
   The servo 0.5.0 sources are in `~/.cargo/registry/src/*/servo-0.5.0/` and
   its sibling `servo-*-0.5.0` crates.

## Deliverables

1. `Cargo.toml` dependencies for this step only (no ratatui, crossterm or
   diesel yet):

   ```toml
   servo = { version = "=0.5.0", default-features = false, features = [
       "baked-in-resources", "bundled_freetype", "js_jit",
   ] }
   dpi = "0.1"
   euclid = "0.22"
   url = "2.5"
   rustls = { version = "0.23", default-features = false, features = ["std", "tls12", "logging", "aws-lc-rs"] }
   image = { version = "0.25", default-features = false, features = ["png"] }
   anyhow = "1"
   log = "0.4"
   env_logger = "0.11"
   clap = { version = "4", features = ["derive"] }
   ```

   Check each version against `Cargo.lock` so nothing pulls a second copy of
   a crate Servo already resolves. Adjust rustls features if the lock shows
   Servo using a different set; the goal is only that
   `rustls::crypto::aws_lc_rs::default_provider().install_default()` works.

2. `src/servo_host.rs`: a `ServoHost` type that owns a headless Servo. Public
   surface, all called from the thread that created it:

   - `new(url: &str, size: dpi::PhysicalSize<u32>) -> anyhow::Result<Self>`
   - `pump(&mut self) -> bool` (spin Servo once, non-blocking; true when a
     new frame was read back)
   - `frame(&self) -> Option<&servo::RgbaImage>`
   - `wants_spin(&self) -> bool`, `crashed(&self) -> bool`
   - `load_status(&self) -> servo::LoadStatus`, `url(&self) -> Option<url::Url>`,
     `title(&self) -> Option<String>`
   - `load(&self, url)`, `reload(&self)`, `go_back(&self)`
   - `resize(&mut self, size)`, `set_page_zoom(&self, f32)`
   - `send_key(&self, key, code, modifiers)`, `send_char(&self, char)`,
     `send_mouse(&self, x, y, button: Option<MouseButton>, down: bool)`
   - `scroll_by_rows(&self, rows: f32)`, `scroll_to_top(&self)`,
     `scroll_to_bottom(&self)`

   Input methods can be minimal in this step but must compile and be shaped
   for the TUI that comes next. Follow the plan's rules: install the rustls
   provider before `ServoBuilder::build`; create the
   `SoftwareRenderingContext` first thing (it sets `LIBGL_ALWAYS_SOFTWARE`
   in the process environment); use `Preferences::default()` and override
   `layout_grid_enabled = true`, `dom_webxr_enabled = false`,
   `dom_gamepad_enabled = false`, `dom_sharedworker_enabled = false`,
   WebGL/WebGPU off; set `Opts::hard_fail = false`; do not call
   `servo.setup_logging()`; the delegate implements only
   `notify_new_frame_ready` (call `webview.paint()`, set a dirty flag) and
   `notify_crashed`, and must not hold a `Servo` or `WebView` (no `Rc`
   cycle); struct field order is webview, servo, rendering context so drops
   happen in that order. Send only wheel events for scrolling, never wheel
   plus scroll.

3. `src/main.rs`: a clap CLI.

   ```
   sergho [URL] --screenshot OUT.png [--width 1280] [--height 800] [--timeout-secs 30]
   ```

   Without `--screenshot`, print "TUI not implemented yet" and exit 2. With
   it: build the host, loop `pump()` with a 2 to 4 ms sleep until
   `load_status()` is `Complete` and at least one frame has arrived after
   that (fall back to the latest frame after a further 500 ms if none comes;
   the research doc shows a `requestAnimationFrame` nudge via
   `evaluate_javascript` if needed), save the frame as PNG, print the final
   URL and title, exit 0. Exit non-zero with a clear message on timeout,
   crash, or an unparseable URL. Logging goes through `env_logger` to stderr
   controlled by `RUST_LOG`.

4. `docs/research/step2-results.md`: a short results note (see below).

## Acceptance checks

Run each and record the outcome in the results note:

1. `cargo build` finishes with zero warnings. Record wall time of the link
   step, binary size, and `ldd target/debug/sergho | wc -l`. The earlier
   hello-world build linked nothing; this is the first real link, so expect
   surprises and fix them.
2. `cargo run -- https://example.com --screenshot /tmp/example.png` produces
   a PNG that shows the "Example Domain" page. Open it with the Read tool to
   confirm visually. Record time from process start to PNG written.
3. The same command under `env -u DISPLAY -u WAYLAND_DISPLAY` also works.
   This confirms Mesa surfaceless EGL, the load-bearing assumption of the
   headless design. If it fails, record the exact error and whether it works
   with the display variables present; do not spend more than 30 minutes on
   it.
4. `cargo run -- https://news.ycombinator.com --screenshot /tmp/hn.png`
   renders the front page.
5. `cargo run -- not-a-url --screenshot /tmp/x.png` exits non-zero quickly
   with a readable message, and the process actually exits (Servo's drop
   blocks while it shuts down; a hang here means a leaked `Rc` cycle).
6. Process exit after a successful screenshot takes under three seconds.

## Constraints

- Do not commit. The project owner writes all commit messages.
- Keep the `js_jit` feature. If you see `mozjs_sys` compiling C++ for many
  minutes, the features are wrong: stop and fix them. The correct build
  downloads a prebuilt SpiderMonkey and finishes in about five minutes cold.
- Do not add the TUI, database, or terminal graphics code yet.
- Do not touch `tools/kitty-probe`, `docs/research/*.md` (other than adding
  your results note), or `docs/PLAN.md`.
- Do not spawn sub-agents.
- Prefer small, readable modules over cleverness. Comments should explain
  Servo's non-obvious behaviours where they bite (cite the research doc
  section), not restate the code.

## Known pitfalls, from the research

- Pixel readback: `notify_new_frame_ready` -> `webview.paint()` ->
  `rendering_context.read_to_image(rect)`. RGBA8, top-down. No `present()`.
- `spin_event_loop()` is where every delegate callback fires. Never call it
  from inside a delegate.
- `WebView::resize` also resizes the rendering context. Do not call both.
- All requests auto-answer on drop, so an otherwise empty delegate does not
  hang. Do not store `EmbedderControl`s you do not intend to answer.
- `Preferences::default()` reads `$http_proxy`; `const_default()` does not
  set the user agent. Use `default()`.
- Fonts come from fontconfig. On this machine that is fine.

## Results note format

Append to `docs/research/step2-results.md`:

- date, rustc version, servo version
- link time, binary size, dynamic library count
- each acceptance check: pass or fail, with numbers and any error text
- anything in the research doc that turned out to be wrong, with the
  corrected fact and a file:line reference
- open questions for the next step

# Embedding Servo 0.5.0 headlessly in `sergho`

Research notes, 2026-09-03. Target: Arch Linux, rustc 1.98.1 stable, `servo = "0.5.0"` from crates.io.

Source locations referenced below:

| Short path | Real path |
|---|---|
| `servo/…` | an unpacked copy of the `servo` 0.5.0 crate from crates.io (`servo-0.5.0/…`) |
| `paint-api/…` | `~/.cargo/registry/src/index.crates.io-*/servo-paint-api-0.5.0/…` |
| `paint/…` | `~/.cargo/registry/src/index.crates.io-*/servo-paint-0.5.0/…` |
| `embedder-traits/…` | `~/.cargo/registry/src/index.crates.io-*/servo-embedder-traits-0.5.0/…` |
| `config/…` | `~/.cargo/registry/src/index.crates.io-*/servo-config-0.5.0/…` |
| `surfman/…` | `~/.cargo/registry/src/index.crates.io-*/surfman-0.13.0/…` |
| `mozjs_sys/…` | `~/.cargo/registry/src/index.crates.io-*/mozjs_sys-140.14.0-0/…` |

---

## TL;DR

- **It builds on stable.** rustc 1.98.1, 620 crates, **4m20s wall / 42m user, 0 errors, 0
  warnings, exit 0**. No nightly features anywhere in the graph. §7.1
- **SpiderMonkey came prebuilt** — an 18.5 MiB tarball from
  `github.com/servo/mozjs/releases/download/mozjs-sys-v140.14.0-0/libmozjs-x86_64-unknown-linux-gnu.tar.gz`,
  fetched with a `curl` subprocess. No Python, clang, libclang, yasm or autoconf needed. §7.2
- **⚠️ Keeping the `js_jit` cargo feature is non-negotiable.** `mozjs_sys/build.rs:496-518` falls
  back to a **20-60 min from-source SpiderMonkey build** unless both `intl` and `jit` are on. Want
  no JIT? Keep the feature and set the runtime pref `js_disable_jit = true`. §7.2
- **Headless works with no display server.** `SoftwareRenderingContext` → surfman's unix
  multi-backend → falls back to `EGL_PLATFORM_SURFACELESS_MESA` when Wayland and X11 both fail.
  Only runtime requirement is Mesa's libEGL + llvmpipe (`pacman -S mesa`). No Xvfb, no compositor.
  §1.6, §7.7
- **But WebRender still needs a real GL context** — "software" means llvmpipe *supplies* the GL, not
  that GL is absent. `create_software_adapter()` sets `LIBGL_ALWAYS_SOFTWARE=1` via `env::set_var`,
  so build the context first thing in `main`, before any threads. §1.6
- **Pixel readback:** `notify_new_frame_ready` → `webview.paint()` → `rendering_context.read_to_image(rect)`.
  **RGBA8, tightly packed, explicitly flipped to top-down** (`paint-api/rendering_context.rs:713-722`).
  `present()` is *not* needed — reads hit the back buffer. §1.4-1.5
- **`spin_event_loop()` is non-blocking** and is where *all* delegate callbacks fire. Block on
  crossterm's `poll(timeout)`, then spin. Never spin in a tight loop, and never call it from
  inside a delegate. §2.2-2.4
- **Everything is `Rc` and `!Send`** — one thread for Servo, the GL context, and readback. Servo
  spawns its own script/layout/net/paint threads plus a 120 Hz refresh timer, so animations keep
  arriving without fast polling. §2.3
- **⚠️ Send only the wheel event, never wheel + scroll.** Servo holds the wheel event pending and
  **synthesizes the scroll itself** if the page didn't `preventDefault()`
  (`paint/webview_renderer.rs:1142-1149`). Sending both double-scrolls. `WheelMode` is ignored by
  that synthesis (pre-multiply to pixels), and the scroll delta is the **negation** of the wheel
  delta. §3.7
- **`notify_input_event` returns an `InputEventId`**; you're called back exactly once per id in
  `notify_input_event_handled` with `DefaultPrevented`/`Consumed`/`DispatchFailed`. Use it for the
  two-tier keybinding split so `j` doesn't scroll while the user types in an `<input>`. §3.6
- **The minimum non-hanging delegate is one method.** Every `WebViewDelegate`/`ServoDelegate`
  method is defaulted, and every async request auto-answers on drop (`IpcResponder::drop`,
  `servo/responders.rs:151-163`) — navigation and unload default to *allow*. Just implement
  `notify_new_frame_ready` (+ `notify_crashed`). Do **not** store `EmbedderControl`s unless you
  intend to answer them. §8.3-8.4
- **⚠️ There is no `Servo::deinit()`** — `Drop for ServoInner` **blocks** while pumping until
  shutdown completes. Restore the terminal *before* dropping, and beware the `Rc` cycle in
  `winit_minimal.rs` (delegate owning `Servo`) which leaks and hangs on exit. §8.1, §2.4
- **⚠️ Default-surprises to fix:** `Opts::hard_fail` defaults **`true`** (kills your TUI on a
  content panic — set false); `layout_grid_enabled` defaults **`false`** (breaks much of the modern
  web); `dom_webxr_enabled`/`dom_gamepad_enabled`/`dom_sharedworker_enabled` default **`true`**;
  `accessibility_enabled` defaults false. Start from `Preferences::default()`, not
  `const_default()` — only the former supplies the UA string and reads `$http_proxy`. And never
  read `opts::get()` before `build()` or your `.opts()` call panics. §5.2-5.3
- **The accesskit tree is not usable for a text renderer yet.** 15 tags mapped, 5 of ~70 properties
  written, **no link URLs, no bounding boxes, no form controls, no heading levels, no alt text, no
  line boxes** — everything else is `GenericContainer`. Use `WebView::evaluate_javascript` +
  `getBoundingClientRect()` instead; that also gives you the geometry needed to synthesize clicks,
  which the a11y tree fundamentally cannot. §6.4-6.5
- **Recommended deps:** `servo = { version = "0.5.0", default-features = false, features =
  ["baked-in-resources", "bundled_freetype", "js_jit"] }` (defaults minus `clipboard`, which has a
  safe in-process fallback), plus `dpi`, `euclid`, `url`, `rustls` (with `aws-lc-rs`). Keep
  `baked-in-resources` or Servo **panics** at startup with "No resource reader registered". §5.4-5.5

---

## 1. Headless pipeline: rendering context, frames, pixels

### 1.1 The five-step embedding contract

`servo/lib.rs:10-42` is the authoritative checklist:

1. implement `EventLoopWaker`
2. build a `Servo` with `ServoBuilder`
3. create a `RenderingContext` (`SoftwareRenderingContext` for us)
4. per `WebView`, use `WebViewBuilder` with a `WebViewDelegate` that at minimum handles
   `notify_new_frame_ready` by calling `WebView::paint()` and then `RenderingContext::present()`
5. run your loop, forward input with `WebView::notify_*`, and **call `Servo::spin_event_loop()`
   after every such call** so the request is actually processed.

### 1.2 `RenderingContext` trait — complete method list

`paint-api/rendering_context.rs:35-88`:

```rust
pub trait RenderingContext {
    fn prepare_for_rendering(&self) {}                                  // :38  (binds the FBO)
    fn read_to_image(&self, source_rectangle: DeviceIntRect) -> Option<RgbaImage>; // :46
    fn size(&self) -> PhysicalSize<u32>;                                // :48  (dpi::PhysicalSize)
    fn size2d(&self) -> Size2D<u32, DevicePixel> { … }                  // :50  (provided)
    fn resize(&self, size: PhysicalSize<u32>);                          // :55
    fn present(&self);                                                  // :58  (swap buffers)
    fn make_current(&self) -> Result<(), surfman::Error>;               // :62
    fn gleam_gl_api(&self) -> Rc<dyn gleam::gl::Gl>;                    // :64
    fn glow_gl_api(&self) -> Arc<glow::Context>;                        // :66
    fn create_texture(&self, _: Surface) -> Option<(SurfaceTexture, u32, Size2D<i32>)> { None } // :69
    fn destroy_texture(&self, _: SurfaceTexture) -> Option<Surface> { None }  // :76
    fn connection(&self) -> Option<surfman::Connection> { None }        // :80
    fn refresh_driver(&self) -> Option<Rc<dyn RefreshDriver>> { None }  // :85
}
```

There is **no** `read_to_buffer`. The only readback API is `read_to_image(DeviceIntRect) -> Option<RgbaImage>`,
which allocates a fresh `image::RgbaImage` each call. `RgbaImage` is re-exported from the `servo`
crate root (`servo/lib.rs:65`), so you don't need your own `image` dependency for the type — but you
*will* want a matching `image` version in `Cargo.toml` if you manipulate it (lock has `image 0.25.10`).

Key doc note at `paint-api/rendering_context.rs:43-45`: in a double-buffered context `read_to_image`
reads the **back buffer**, so it returns what Servo just painted *even before* `present()` is called.

### 1.3 `SoftwareRenderingContext`

`paint-api/rendering_context.rs:284-397`.

```rust
pub struct SoftwareRenderingContext {   // :289
    size: Cell<PhysicalSize<u32>>,
    surfman_rendering_info: SurfmanRenderingContext,
    swap_chain: SwapChain<Device>,
}

impl SoftwareRenderingContext {
    pub fn new(size: PhysicalSize<u32>) -> Result<Self, surfman::Error> { … }  // :296
}
```

`new()` (`:296-320`):
- rejects 0-width/0-height with `Err(Error::Failed)` (`:297-302`, test at `:1007`)
- `surfman::Connection::new()` (`:304`)
- `connection.create_software_adapter()` (`:305`)
- creates a GL 3.2 (desktop GL) or GLES 3.0 context with ALPHA|DEPTH|STENCIL
  (`:122-131`) — **an OpenGL context is always created, even in the "software" path**
- creates a `SurfaceType::Generic` surface (no window), binds it, `make_current()`
- creates an attached `surfman::chains::SwapChain` — i.e. it is **double-buffered**.

`present()` (`:362-369`) does `swap_chain.swap_buffers(…, PreserveBuffer::No)`.
`resize()` (`:344-360`) asserts ≥1×1, no-ops if unchanged, otherwise resizes the swap chain.
`Drop` (`:323-329`) destroys the swap chain; `SurfmanRenderingContext::drop` (`:106-112`)
destroys the GL context.

### 1.4 Frame → pixels: the exact sequence

`servo/tests/common/mod.rs:125-128` and `servo/examples/winit_minimal.rs:126-131` show the shape.
For a headless reader the correct sequence is:

```rust
// in WebViewDelegate::notify_new_frame_ready(&self, webview: WebView)
webview.paint();                 // servo/webview.rs:755 -> paint().render(id)
// optional; needed only if you want the *front* buffer to advance:
self.rendering_context.present();
// then, on the main loop (not necessarily inside the delegate):
let rect = DeviceIntRect::from_origin_and_size(
    DeviceIntPoint::zero(),
    self.rendering_context.size2d().to_i32(),
);
let img: Option<RgbaImage> = self.rendering_context.read_to_image(rect);
```

Notes:
- `WebView::paint()` → `Paint::render(webview_id)` (`servo/webview.rs:755-757`) →
  `Painter::render` (`paint/painter.rs:398-434`). **`render()` calls `make_current()` and
  `prepare_for_rendering()` itself** (`paint/painter.rs:402-407`), so you do *not* have to
  `make_current()` before every paint. You *do* want one `make_current()` right after creating
  the context (`servo/tests/common/mod.rs:43`, `winit_minimal.rs:76`).
- `render()` clears the whole context to `pref!(shell_background_color_rgba)`
  (`paint/painter.rs:436-446`) before compositing, so a page with no background still gives you
  a defined color.
- `render()` resets `needs_repaint` (`paint/painter.rs:430`), which is what
  `webviews_needing_repaint()` (`paint/painter.rs:1469-1478`) reads; if you never call `paint()`
  you'll get `notify_new_frame_ready` on every spin forever.
- Because `read_to_image` reads the back buffer, `present()` is **not required** for readback.
  Calling it is harmless and costs one buffer swap; the simplest correct policy is
  `paint()` then `read_to_image()` and skip `present()` entirely in a terminal app.
- Doing the `read_to_image` inside `notify_new_frame_ready` is fine (the delegate is called
  synchronously from `spin_event_loop`, on your thread), but it means an allocation per frame.
  Prefer setting a `dirty` flag in the delegate and reading once per terminal redraw.

### 1.5 Pixel format and orientation

`RgbaImage` = `image::ImageBuffer<Rgba<u8>, Vec<u8>>` — **RGBA8, 4 bytes/px, tightly packed,
stride = width*4**.

`Framebuffer::read_framebuffer_to_image` (`paint-api/rendering_context.rs:685-729`):
- `gl.read_pixels(x, y, w, h, gl::RGBA, gl::UNSIGNED_BYTE)` (`:700-707`)
- then **explicitly flips vertically** (`:713-722`, comment "flip image vertically (texture is
  upside down)").

So the returned image is **top-down** (row 0 = top of the page) — exactly what a terminal
renderer wants. Alpha is real (the context requests `ContextAttributeFlags::ALPHA`), and the
unit test at `:998-999` confirms the byte order is literally `[R, G, B, A]`.

Also at `:698` there is a `bind_vertex_array(0)` workaround for an OSMesa bug
(servo/servo#18606) — a hint that this path is genuinely exercised headlessly.

### 1.6 Does it need a display server? (the SSH question)

**Short answer: no, but you need Mesa's EGL.**

`SoftwareRenderingContext::new` calls `surfman::Connection::new()` (`:304`). On Linux
(`free_unix`), `surfman::default` is `surfman/src/unix.rs` (`surfman/src/lib.rs:53-54`), and:

```rust
// surfman/src/unix.rs:16
pub type Connection = MultiConnection<HWDevice /* = Multi<Wayland, X11> */, SWDevice /* = mesa_surfaceless */>;
```

`MultiConnection::new` (`surfman/src/multi/connection.rs:66-71`) tries the **Default** (hardware:
Wayland, then X11) and on *any* error falls back to the **Alternate** (`mesa_surfaceless`):

- Wayland: `wl_display_connect(NULL)` (`surfman/src/wayland/connection.rs:37-42`) → fails with no
  `WAYLAND_DISPLAY`.
- X11: `XOpenDisplay(NULL)` (`surfman/src/x11/connection.rs:82-85`) → returns null with no `DISPLAY`
  → `Error::ConnectionFailed`.
- `mesa_surfaceless`: `eglGetPlatformDisplay(EGL_PLATFORM_SURFACELESS_MESA, EGL_DEFAULT_DISPLAY, …)`
  then `eglInitialize` (`surfman/src/mesa_surfaceless/connection.rs:38-64`). **No display server,
  no window system, no X, no Wayland.**

So over SSH with no `DISPLAY`/`WAYLAND_DISPLAY` you land on `mesa_surfaceless` and it works,
provided `libEGL.so.1` + Mesa are installed (`mesa` package on Arch; `EGL_MESA_platform_surfaceless`
has been in Mesa since 17.x). `create_software_adapter()` returns `Adapter::Software`
(`surfman/src/mesa_surfaceless/device.rs:52-54`), and `Adapter::set_environment_variables`
(`:56-75`) does `env::set_var("LIBGL_ALWAYS_SOFTWARE", "1")` — i.e. **llvmpipe**, not OSMesa,
not ANGLE, not mozangle. `mozangle` only appears on Windows (`surfman` feature `sm-angle-builtin`).

Two gotchas:

- **When `DISPLAY` *is* set**, `Connection::new()` succeeds with the X11/Wayland connection and
  `create_software_adapter()` also just sets `LIBGL_ALWAYS_SOFTWARE=1` on that connection
  (`surfman/src/x11/connection.rs:181-183`). Still software, still no window is created
  (`SurfaceType::Generic`), but you now depend on the X server being reachable. If you want
  deterministic behaviour in a terminal app, **unset `DISPLAY`/`WAYLAND_DISPLAY` before creating
  the context**, or accept whichever path is available.
- `Adapter::set_environment_variables` calls `std::env::set_var` — a process-global,
  not-thread-safe mutation. Create the `SoftwareRenderingContext` **first thing in `main`**,
  before you spawn any threads of your own.

**WebRender always needs a GL context.** There is no CPU-only WebRender path in Servo 0.5.0:
`SurfmanRenderingContext::new` unconditionally creates a GL 3.2 / GLES 3.0 context and loads
`gleam` + `glow` function pointers (`paint-api/rendering_context.rs:122-156`), and
`Painter::render` calls `renderer.render(size, 0)` on the WebRender renderer
(`paint/painter.rs:421-424`). "Software" here means *llvmpipe supplies the GL*, not "no GL".

Practical requirement for sergho: **Mesa with llvmpipe + libEGL must be present at runtime.**
On a headless box: `pacman -S mesa` (gives `libEGL`, `swrast`/`llvmpipe`). No X, no Wayland,
no Xvfb needed.

### 1.7 `OffscreenRenderingContext` and `WindowRenderingContext`

- `WindowRenderingContext::new(display_handle, window_handle, size)`
  (`paint-api/rendering_context.rs:414`) — needs a `raw-window-handle` window. Not for us.
- `OffscreenRenderingContext` (`:732-736`) is **derived from a `WindowRenderingContext`**
  (`WindowRenderingContext::offscreen_context(size)`, `:470-475`); it renders to an FBO inside the
  parent window context. It **cannot** be constructed standalone, so it is *not* a headless option.
  `SoftwareRenderingContext` is the only standalone headless context in 0.5.0.

### 1.8 `WebView::take_screenshot`

`servo/webview.rs:795-804`:

```rust
pub fn take_screenshot(
    &self,
    rect: Option<WebViewRect>,     // None = whole viewport
    callback: impl FnOnce(Result<RgbaImage, ScreenshotCaptureError>) + 'static,
)
```

Doc comment `:778-794`: it is **asynchronous and "ready-aware"** — the callback fires only after

- all frames fired `load`,
- render-blocking elements (`<link rel=stylesheet>`) stopped blocking,
- **all images loaded and displayed**,
- all web fonts loaded,
- `reftest-wait`/`test-wait` classes removed from `<html>`,
- rendering is up to date and there are no pending frames.

It is implemented by `paint/screenshot.rs` and hooks into `Painter::render`
(`paint/painter.rs:432`, `screenshot_taker.maybe_take_screenshots`). The servo test suite uses it
precisely as a "wait until the scene is settled" barrier:

```rust
// servo/tests/webview.rs:43-51
fn wait_for_webview_scene_to_be_up_to_date(servo_test: &ServoTest, webview: &WebView) {
    let waiting = Rc::new(Cell::new(true));
    let callback_waiting = waiting.clone();
    webview.take_screenshot(None, move |result| { assert!(result.is_ok()); callback_waiting.set(false); });
    servo_test.spin(move || waiting.get());
}
```

**Recommendation for sergho:** use `notify_new_frame_ready` + `paint()` + `read_to_image()` for the
steady-state live view (cheap, every frame), and use `take_screenshot` for a "give me the finished
page" operation (e.g. an initial render, a `--dump` mode, or after a navigation) where you want to
wait for images/fonts. Don't build the main loop on `take_screenshot` — it can wait indefinitely on
a page that never settles (animations, spinners).


## 2. Event loop and threading

### 2.1 `EventLoopWaker`

`embedder-traits/lib.rs:239-248`:

```rust
pub trait EventLoopWaker: 'static + Send + Sync {
    fn clone_box(&self) -> Box<dyn EventLoopWaker>;
    /// May be called on a *different* thread than the one Servo runs on. The embedder is
    /// expected to call `Servo::spin_event_loop` on the thread where Servo is running.
    fn wake(&self);
}
```

It is `Send + Sync` because Servo clones it into every internal channel
(`servo/servo.rs:915-921`: the paint channel, the embedder channel, the net→embedder channel and
the constellation→embedder channel each get a clone). `wake()` is called from Servo's worker
threads whenever a message is queued for the embedder.

If you don't supply one, `ServoBuilder::default()` installs `DefaultEventLoopWaker`
(`servo/servo.rs:1396-1404`) whose `wake()` is a **no-op** — fine only if you spin on a timer
anyway. The headless unit-test harness uses an `Arc<AtomicBool>` waker
(`servo/tests/common/mod.rs:45-55`).

**For sergho the right waker is a `crossterm`-compatible wakeup.** Two workable designs:

1. **`mpsc` + poll timeout (simplest, recommended for v1).**
   `wake()` does `let _ = self.0.try_send(());` on a bounded(1) `crossbeam`/`std::sync::mpsc`
   channel. The main loop does `crossterm::event::poll(Duration::from_millis(4))`; on timeout or
   on any terminal event, drain the channel and `spin_event_loop()`. You wake at most every 4 ms
   regardless, so a missed wake costs one frame, never a hang.
2. **self-pipe / `eventfd`.** `wake()` writes one byte to a pipe fd; the main loop `poll(2)`s
   `{stdin, pipe}`. Lets you block indefinitely with no polling wakeups. Worth doing in v2 if
   idle CPU matters; crossterm's `event::poll` doesn't take extra fds, so you'd need `mio`/`nix`
   and `crossterm`'s raw-mode reader, or run crossterm's reader on its own thread and funnel both
   into one channel.

Design 1 in ~10 lines beats design 2 for v1.

### 2.2 `Servo::spin_event_loop` — what it does

`servo/servo.rs:1048-1055` (public) → `ServoInner::spin_event_loop` (`:264-339`). One call:

1. drains the `Paint` message receiver and `paint.handle_messages(…)` (`:270-282`)
2. drains three embedder receivers (unknown / net / constellation) and dispatches them, which is
   where **all `WebViewDelegate` and `ServoDelegate` callbacks are invoked synchronously**
   (`:284-301`)
3. flushes `pending_handled_input_events` → `notify_input_event_handled` (`:302-321`)
4. `paint.perform_updates()` (`:329`)
5. `send_new_frame_ready_messages()` (`:330-350`) → calls `delegate().notify_new_frame_ready(webview)`
   for every webview whose `needs_repaint` flag is set
6. `handle_delegate_errors()` (`:331`), `clean_up_destroyed_webview_handles()` (`:332`)

It returns `false` once `ShutdownState::FinishedShuttingDown`, `true` otherwise (the public
wrapper discards the bool). It is **non-blocking** — everything is `try_recv`. So the correct
loop is "block on *your* input source with a timeout, then spin", never "spin in a tight loop".

### 2.3 Main-thread requirement and threading model

- `Servo` is `Servo(Rc<ServoInner>)` (`servo/servo.rs:876`) and `WebView` is
  `WebView(Rc<RefCell<WebViewInner>>)` (`servo/webview.rs:81`). Both are **`!Send` and `!Sync`**.
  `Rc<dyn RenderingContext>` likewise. **Everything Servo-facing must live on one thread**, and
  since the GL context is made current on the creating thread, it must be the *same* thread that
  calls `paint()`/`read_to_image()`.
- There is no hard "must be thread 0 / the process main thread" requirement in the Linux
  headless path (that constraint is a macOS/AppKit and winit thing). But: `Servo::new` calls
  `PipelineNamespace::install` and `script::init()` with a comment that it must happen
  "in a single-threaded fashion" (`servo/servo.rs:937-943`), and surfman mutates process env
  vars. **Use the real main thread.** For a TUI that's natural anyway.
- Servo **does** spawn its own threads: the constellation, one script thread + layout per
  pipeline, the net/resource threads + a tokio runtime (`servo/servo.rs:964-974`), storage
  threads (`:976-980`), the time and memory profilers (`:922-926`), a
  `TimerRefreshDriver` thread at 120 Hz (`paint/refresh_driver.rs:196-248`,
  `FRAME_DURATION = 1000/120 ms`), a background hang monitor, and the SpiderMonkey helper
  threads. Your main thread only pumps messages.
- Because the refresh driver runs on its own timer thread, **animations and `requestAnimationFrame`
  keep producing frames without you polling fast** — the waker will fire. `WebView::animating()`
  (`servo/webview.rs:428`) and `notify_animating_changed` tell you when a page is animating so you
  can throttle terminal redraws.

### 2.4 `Rc` pitfalls

- The delegate is `Rc<dyn WebViewDelegate>` and is called *from inside* `spin_event_loop`.
  If your delegate holds `RefCell`s that the main loop also borrows, you will hit
  `already borrowed` panics. Keep delegate state in `Cell`/`RefCell` cells that are only
  borrowed briefly (that's exactly what `servo/tests/common/mod.rs:88-100` does).
- **Never call `servo.spin_event_loop()` from inside a delegate method** — re-entrancy into
  `ServoInner`'s `RefCell`s (`paint`, `webviews`, `pending_handled_input_events`) will panic.
- The `AppState`-holds-`Servo`-and-is-the-delegate pattern from `winit_minimal.rs:36-47` makes an
  `Rc` cycle (`Rc<AppState>` → `Servo` → delegate `Rc<AppState>`) and leaks. For sergho, keep the
  delegate a **separate small `Rc<SharedState>`** that does *not* own `Servo` (see the sketch in §9).
- `WebView` handles are stored as `Weak` inside `Servo` (`servo/servo.rs:239-243`), so you must
  keep your own strong `WebView` alive or it silently disappears (its `Drop` sends `CloseWebView`,
  `servo/webview.rs:133-140`).

### 2.5 rustls `CryptoProvider`

`winit_minimal.rs:25-27` does:

```rust
rustls::crypto::aws_lc_rs::default_provider().install_default()
    .expect("Failed to install crypto provider");
```

Facts from the dependency graph:

- `servo` itself only depends on rustls as a **dev-dependency** (`servo/Cargo.toml:409-416`:
  `rustls 0.23`, `default-features = false`, features `logging, std, tls12`) — which is why the
  example can name `rustls::crypto::aws_lc_rs`.
- `servo-net` is the real user: `servo-net/Cargo.toml:224-232` →
  `rustls 0.23, default-features = false, features = ["logging", "std", "tls12", "aws-lc-rs"]`,
  plus `rustls-platform-verifier 0.7` (`:237-238`) and `hyper-rustls 0.27` with `webpki-tokio`
  (`:135-144`).
- `Cargo.lock:4984-4997` shows `rustls 0.23.43` resolved with **only** `aws-lc-rs` (no `ring`).

Consequence: exactly one provider feature is enabled on `rustls`, so rustls 0.23's
`get_default_or_install_from_crate_features()` would auto-install aws-lc-rs anyway. **Installing
it explicitly is still recommended** — it's cheap, it's deterministic, and it fails loudly at
startup instead of at the first TLS handshake if a future dependency drags in `ring`.

To call it from *our* crate, add to sergho's `Cargo.toml`:

```toml
rustls = { version = "0.23", default-features = false, features = ["std", "tls12", "logging", "aws-lc-rs"] }
```

Match `servo-net`'s feature set exactly so Cargo's unification adds nothing new.
`aws-lc-rs` → `aws-lc-sys` needs **cmake + a C compiler + (optionally) NASM** at build time; the
observed build already compiled it fine on this machine (see §7). If you'd rather not add the
direct dependency at all, just omit the call — TLS still works via the auto-install path — but then
a provider-ambiguity regression shows up as a runtime panic in the net thread, which is far worse
to debug from a TUI.

`net::connector::prewarm_tls()` is called during `Servo::new` (`servo/servo.rs:999`), so the
provider must be installed **before** `ServoBuilder::build()`.


## 3. Input events

All types live in `embedder-traits/input_events.rs` and are re-exported at the `servo` crate root
via `pub use embedder_traits::*` (`servo/lib.rs:64`).

### 3.1 `InputEvent` variants and their payloads

```rust
// embedder-traits/input_events.rs:53-64
pub enum InputEvent {
    EditingAction(EditingActionEvent),          // :54   Copy | Cut | Paste  (:83-87)
    #[cfg(feature = "gamepad")] Gamepad(GamepadEvent), // :56
    Ime(ImeEvent),                              // :57   Composition(CompositionEvent) | Dismissed (:346)
    Keyboard(KeyboardEvent),                    // :58
    MouseButton(MouseButtonEvent),              // :59
    MouseLeftViewport(MouseLeftViewportEvent),  // :60
    MouseMove(MouseMoveEvent),                  // :61
    Touch(TouchEvent),                          // :62
    Wheel(WheelEvent),                          // :63
}
```

| Payload | Def | Constructor |
|---|---|---|
| `KeyboardEvent { pub event: keyboard_types::KeyboardEvent }` | `:106-109` | `new(kt_event)` `:112`; **`new_without_event(state, key, code, location, modifiers, repeat, is_composing)` `:118`**; `from_state_and_key(state, key)` `:138` |
| `MouseButtonEvent { action, button, point }` | `:147-152` | `new(action, button, point)` `:155` |
| `MouseButton` | `:165-173` | `Left, Middle, Right, Back, Forward, Other(u16)` |
| `MouseButtonAction` | `:203-209` | `Down`, `Up` |
| `MouseMoveEvent { point, .. }` | `:211-218` | `new(point)` `:221` |
| `MouseLeftViewportEvent` | `:237-240` | `::default()` |
| `TouchEvent { event_type, touch_id, point, pointer_type }` | `:270-278` | `new(...)` `:281` |
| `WheelDelta { x: f64, y: f64, z: f64, mode: WheelMode }` | `:319-331` | struct literal |
| `WheelMode` | `:308-316` | `DeltaPixel = 0`, `DeltaLine = 1`, `DeltaPage = 2` |
| `WheelEvent { delta, point }` | `:333-337` | `new(delta, point)` `:340` |
| `InputEventResult` (bitflags u8) | `:26-43` | `DefaultPrevented` `1<<0`, `Consumed` `1<<1`, `DispatchFailed` `1<<2` |

`InputEvent::point() -> Option<WebViewPoint>` (`:90-103`) returns `Some` only for
MouseButton / MouseMove / Touch / Wheel. That branch decides the routing in
`WebView::notify_input_event` (`servo/webview.rs:625`): pointed events go to the paint thread for
hit-testing first; everything else (keyboard, IME, editing actions) goes straight to the
constellation.

### 3.2 Coordinates

```rust
// embedder-traits/lib.rs:61-64
pub enum WebViewPoint {
    Device(DevicePoint),                 // Point2D<f32, DevicePixel> — physical pixels
    Page(Point2D<f32, CSSPixel>),        // CSS pixels
}
pub fn as_device_point(&self, scale: Scale<f32, CSSPixel, DevicePixel>) -> DevicePoint; // :68
```

`From<DevicePoint>` (`:76`), `From<Point2D<f32, CSSPixel>>` (`:88`), so `.into()` works both ways.
Sibling type `WebViewVector { Device(DeviceVector2D), Page(Vector2D<f32,CSSPixel>) }`
(`embedder-traits/lib.rs:138-141`).

- **Origin = top-left of the `WebView`**, which is always the whole `RenderingContext`.
- `Device` points are passed through unscaled; `Page` points are multiplied by
  `device_pixels_per_page_pixel()` = hidpi × page zoom × pinch zoom
  (`paint/webview_renderer.rs:744`).
- **For sergho: hidpi = 1.0 and always send `WebViewPoint::Device`.** Then device px == CSS px
  (as long as page zoom stays 1.0) and terminal-cell → pixel is plain arithmetic.
- `WebViewPoint::Page` becomes useful once you extract element rects with JS
  `getBoundingClientRect()` (§6) — those are CSS px, so `Page` lets Servo do the conversion.

### 3.3 The complete `WebView::notify_*` set

There are exactly four (`grep 'pub fn notify_' servo/webview.rs`):

```rust
pub fn notify_theme_change(&self, theme: Theme);                       // :506
pub fn notify_scroll_event(&self, scroll: Scroll, point: WebViewPoint); // :606
pub fn notify_input_event(&self, event: InputEvent) -> InputEventId;    // :619
pub fn notify_media_session_action_event(&self, event: MediaSessionActionType); // :645
```

Focus/visibility are **not** `notify_*`: `focus()` `:409`, `blur()` `:417`, `focused()` `:379`,
`show()` `:488`, `hide()` `:497`, `set_throttled(bool)` `:718`. "Mouse left the window" is an
input event: `InputEvent::MouseLeftViewport(MouseLeftViewportEvent::default())`.

`Scroll` (`embedder-traits/lib.rs:173-181`) — no phase enum, no `ScrollLocation`:

```rust
pub enum Scroll {
    Delta(WebViewVector),   // :176  positive = reveal content below/right
    Start,                  // :178
    End,                    // :180
}
```

`Scroll::Start` / `Scroll::End` map perfectly onto vim-style `gg` / `G`.

### 3.4 `keyboard_types` 0.8.3 — the split-enum API

Servo pins `keyboard-types = "0.8.3"` (`servo/Cargo.toml:219-224`, features `serde`, `webdriver`).
This is the **new** split form, not the old flat one:

```rust
// keyboard-types/src/key.rs:13-19
pub enum Key { Character(String), Named(NamedKey) }
```

There is no `Key::Enter`; it is `Key::Named(NamedKey::Enter)`. `impl From<NamedKey> for Key` at
`key.rs:47`. `Default` = `Key::Named(NamedKey::Unidentified)` (`key.rs:115`).
**There is no `NamedKey::Space`** — space is `Key::Character(" ".into())` (documented at
`named_key.rs:18-19`).

```rust
// keyboard-types/src/modifiers.rs:15-32   — bitflags<u32>, SCREAMING_SNAKE
const ALT = 0x01; ALT_GRAPH = 0x2; CAPS_LOCK = 0x4;
const CONTROL = 0x8;     // <-- CONTROL, *not* CTRL
const FN = 0x10; FN_LOCK = 0x20; META = 0x40; NUM_LOCK = 0x80;
const SCROLL_LOCK = 0x100; SHIFT = 0x200; SYMBOL = 0x400; SYMBOL_LOCK = 0x800;
// deprecated: HYPER 0x1000, SUPER 0x2000
```
Predicates: `.shift()` `:37`, `.ctrl()` `:42`, `.alt()` `:47`, `.meta()` `:52`.

```rust
pub enum KeyState { Down, Up }                                    // key_state.rs:7-22, Default = Down
pub enum Location { Standard = 0, Left = 1, Right = 2, Numpad = 3 } // location.rs:10, Default = Standard
pub enum Code { /* #[non_exhaustive], Copy */ }                   // code.rs:24+, Default = Unidentified
pub enum NamedKey { /* #[non_exhaustive], Copy */ }               // named_key.rs:24+
```

`Code` values we care about: `KeyA:76`…`KeyZ:131`, `Digit0:43`…`Digit9:61`, `Backspace:151`,
`Enter:162`, `Escape:294`, `Tab:180`, `Space:178`, `ArrowUp:220`/`Down:214`/`Left:216`/`Right:218`,
`Home:206`/`End:202`/`PageUp:212`/`PageDown:210`/`Delete:200`/`Insert:208`,
`ShiftLeft:174`, `ControlLeft:157`, `AltLeft:145`, `MetaLeft:167`, `Minus:133`, `Equal:63`,
`Comma:41`, `Period:135`, `Slash:143`, `Semicolon:141`, `Quote:139`, `Backquote:30`,
`Backslash:35`, `BracketLeft:37`/`Right:39`.

`NamedKey` values we care about: `Enter:70`, `Tab:72`, `ArrowDown:74`, `ArrowLeft:76`,
`ArrowRight:78`, `ArrowUp:80`, `End:82`, `Home:84`, `PageDown:86`, `PageUp:88`, `Backspace:90`,
`Delete:101`, `Insert:108`, `Escape:129`, `ContextMenu:125`, `F1`…`F12`.

**Packaging gotcha:** `servo/lib.rs:66-68` re-exports `Code, CompositionEvent, CompositionState,
Key, KeyState, Location, Modifiers, NamedKey` — but **not** `keyboard_types::KeyboardEvent`, since
`servo::KeyboardEvent` is already taken by the embedder-traits wrapper. So either

1. use `KeyboardEvent::new_without_event(...)` (all argument types are re-exported) and take **no
   direct `keyboard-types` dependency** — recommended; or
2. add `keyboard-types = "0.8.3"` to sergho if you want struct literals or `ShortcutMatcher`
   (`shortcuts.rs:18`, `from_event` `:43`). It must be exactly 0.8.x for the types to unify.

### 3.5 Building keyboard events

```rust
use servo::{Code, InputEvent, Key, KeyState, KeyboardEvent, Location, Modifiers, NamedKey};

fn key_event(state: KeyState, key: Key, code: Code, modifiers: Modifiers) -> InputEvent {
    InputEvent::Keyboard(KeyboardEvent::new_without_event(
        state, key, code, Location::Standard, modifiers,
        /* repeat */ false, /* is_composing */ false,
    ))
}

// 'a'
key_event(KeyState::Down, Key::Character("a".into()), Code::KeyA, Modifiers::empty());
// Shift+'A' — `key` carries the ALREADY-SHIFTED value; `code` stays KeyA
key_event(KeyState::Down, Key::Character("A".into()), Code::KeyA, Modifiers::SHIFT);
// Enter / Backspace / Tab / Escape
key_event(KeyState::Down, Key::Named(NamedKey::Enter),     Code::Enter,     Modifiers::empty());
key_event(KeyState::Down, Key::Named(NamedKey::Backspace), Code::Backspace, Modifiers::empty());
key_event(KeyState::Down, Key::Named(NamedKey::Tab),       Code::Tab,       Modifiers::empty());
key_event(KeyState::Down, Key::Named(NamedKey::Escape),    Code::Escape,    Modifiers::empty());
// arrows
key_event(KeyState::Down, Key::Named(NamedKey::ArrowUp),    Code::ArrowUp,    Modifiers::empty());
key_event(KeyState::Down, Key::Named(NamedKey::ArrowDown),  Code::ArrowDown,  Modifiers::empty());
key_event(KeyState::Down, Key::Named(NamedKey::ArrowLeft),  Code::ArrowLeft,  Modifiers::empty());
key_event(KeyState::Down, Key::Named(NamedKey::ArrowRight), Code::ArrowRight, Modifiers::empty());
// Ctrl+C — logical key stays lowercase "c"; CONTROL is what makes it a shortcut
key_event(KeyState::Down, Key::Character("c".into()), Code::KeyC, Modifiers::CONTROL);
// space
key_event(KeyState::Down, Key::Character(" ".into()), Code::Space, Modifiers::empty());
```

**Always send Down *and* Up.** Servo's built-in text insertion fires on Down, but scripts listening
for `keyup` see nothing if you only send Down:

```rust
let down_id = webview.notify_input_event(key_event(KeyState::Down, k.clone(), c, m));
let up_id   = webview.notify_input_event(key_event(KeyState::Up,   k,         c, m));
servo.spin_event_loop();
```

`KeyboardEvent::from_state_and_key` (`:138`) defaults `code` to `Code::Unidentified` — **avoid it**,
plenty of pages branch on `event.code`. Map crossterm's `KeyCode` to a real `Code`.

### 3.6 `notify_input_event_handled` — "did the page eat this key?"

```rust
// servo/webview_delegate.rs:967-973 (default no-op)
fn notify_input_event_handled(&self, _webview: WebView, _event_id: InputEventId,
                              _result: InputEventResult) {}
```

Flow — `notify_input_event` does **not** take a token, it *returns* one:

1. `let id = webview.notify_input_event(ev);` (`servo/webview.rs:619`) — the id is minted inside
   from a global `AtomicUsize` (`embedder-traits/input_events.rs:18-24`).
2. You stash `id -> original event` in a map.
3. Servo dispatches → script → `EmbedderMsg::InputEventsHandled(webview_id, Vec<InputEventOutcome>)`,
   handled at `servo/servo.rs:518-539` (and the constellation twin at `:800-822`), which calls
   `webview.delegate().notify_input_event_handled(webview, id, result)`.
4. **Failure path**: if the paint thread refuses the event, `notify_input_event` queues a
   `PendingHandledInputEvent` (`servo/webview.rs:627`, struct at `servo/servo.rs:219-222`) and the
   next `spin_event_loop` calls you back with `InputEventResult::DispatchFailed`
   (`servo/servo.rs:304-322`).

So **you are called back exactly once per id, always** — your map never leaks.

Flag semantics (`embedder-traits/input_events.rs:26-43`):
- `DefaultPrevented` — script called `preventDefault()`
- `Consumed` — Servo's own handler acted (e.g. typed a character into an `<input>`)
- `DispatchFailed` — never reached content; treat as consumed

**The sergho pattern is two tiers of keybinding:**

- *Non-overridable* (quit, focus address bar, switch tab) — intercept **before** calling
  `notify_input_event`.
- *Overridable* (`j`/`k` scroll, `/` search, `gg`/`G`) — send to the page first, stash the id, and
  only act in `notify_input_event_handled` when
  `!result.intersects(DefaultPrevented | Consumed)`. This is exactly what stops `j` from scrolling
  the page while the user is typing in a text field, and it is what servoshell does
  (`ports/servoshell/desktop/headed_window.rs:224-250` send side, `:1032-1063` handled side).

### 3.7 Mouse and wheel

The canonical click helper is in Servo's own tests (`servo/tests/common/mod.rs:173-186`):

```rust
pub(crate) fn click_at_point(webview: &WebView, point: DevicePoint) {
    let point = point.into();                       // DevicePoint -> WebViewPoint::Device
    webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(point)));
    webview.notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
        MouseButtonAction::Down, MouseButton::Left, point)));
    webview.notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
        MouseButtonAction::Up, MouseButton::Left, point)));
}
```

A `MouseMove` to the target **before** the button press is required — the hit test that resolves the
click uses the tracked position. Right-click for context menus is the same shape
(`servo/tests/webview.rs:53-66`).

#### Wheel vs. scroll — **send ONLY the wheel event**

This is the biggest behavioural gotcha in the whole API, and it is not in the docs. Servo keeps the
wheel event pending, waits for the script round-trip, and **synthesizes the scroll itself** only if
the page didn't `preventDefault()`:

```rust
// paint/webview_renderer.rs:425-428  (notify_input_event)
if let InputEvent::Wheel(wheel_event) = event_and_id.event {
    self.pending_wheel_events.insert(event_and_id.id, wheel_event);
}

// paint/webview_renderer.rs:1142-1149  (notify_input_event_handled)
if let Some(wheel_event) = self.pending_wheel_events.remove(&id) &&
    !result.contains(InputEventResult::DefaultPrevented)
{
    // A scroll delta for a wheel event is the inverse of the wheel delta.
    let scroll_delta = DeviceVector2D::new(-wheel_event.delta.x as f32,
                                           -wheel_event.delta.y as f32);
    self.notify_scroll_event(Scroll::Delta(scroll_delta.into()), wheel_event.point);
}
```

Both reference embedders send only the wheel event (`servo/examples/winit_minimal.rs:130-152`,
servoshell `headed_window.rs:666-690`). **Sending both double-scrolls and breaks
`preventDefault()` on scroll-jacking pages.**

Two derived rules:

1. **`WheelMode` is ignored by the scroll synthesis** — line `:1147` casts the raw f64 delta
   straight to device pixels regardless of mode. `mode` only reaches script as
   `WheelEvent.deltaMode`. So do the line→pixel multiply yourself and always report
   `WheelMode::DeltaPixel`. servoshell's constant is `LINE_HEIGHT = 76.0` px
   (`winit_minimal.rs:137` uses the same `76.0`).
2. **Sign inversion.** `WheelDelta.y` positive = "view scrolls up, revealing content above"
   (`input_events.rs:324-326`); the synthesized scroll delta is its negation. To move the page
   *down* one screen, send **negative** `y`.

```rust
const LINE_HEIGHT: f64 = 76.0;
webview.notify_input_event(InputEvent::Wheel(WheelEvent::new(
    WheelDelta { x: 0.0, y: -(rows as f64) * LINE_HEIGHT, z: 0.0, mode: WheelMode::DeltaPixel },
    WebViewPoint::Device(cursor),
)));
```

`notify_scroll_event` remains the right call for a *programmatic* scroll with no wheel gesture —
`Home`/`End`, "scroll to top", anchor jumps. The `point` argument is hit-tested to pick *which*
scrollable area moves, so pass the cursor or the viewport centre, not always `zero()`
(the test at `servo/tests/webview.rs:960-963` uses `zero()` only because the page is a single
scroller).

## 4. Sizing, hidpi, zoom

### 4.1 The three sizes

| Thing | Type | Where |
|---|---|---|
| `RenderingContext` size | `dpi::PhysicalSize<u32>` | `paint-api/rendering_context.rs:48,55` |
| `WebView` size | `DeviceSize` (= `Size2D<f32, DevicePixel>`) | `servo/webview.rs:441-443` |
| CSS viewport | derived: `device_size / hidpi_scale_factor / page_zoom` | `servo/webview.rs:248-264` |

`WebView::size()` is literally `rendering_context.size2d().to_f32()` (`servo/webview.rs:442`) —
**a `WebView` is always exactly as big as its `RenderingContext`** (doc at `:449-450`).

### 4.2 `WebView::resize`

`servo/webview.rs:451-461`:

```rust
pub fn resize(&self, new_size: PhysicalSize<u32>) {
    let new_size = PhysicalSize {
        width:  new_size.width.max(MINIMUM_WEBVIEW_SIZE.width  as u32),
        height: new_size.height.max(MINIMUM_WEBVIEW_SIZE.height as u32),
    };
    self.inner().servo.paint().resize_rendering_context(self.id(), new_size);
}
```

Crucially, **`WebView::resize` resizes the `RenderingContext` for you** —
`Paint::resize_rendering_context` (`paint/paint.rs:685-691`) → `Painter::resize_rendering_context`,
which calls `RenderingContext::resize` internally. So you do **not** call
`rendering_context.resize()` yourself; doing both is harmless (the second is a no-op because
`SoftwareRenderingContext::resize` early-returns when the size is unchanged,
`paint-api/rendering_context.rs:350-352`) but redundant.

`MINIMUM_WEBVIEW_SIZE` clamps to ≥1×1; `servo/tests/webview.rs:378-391` asserts that
`resize(PhysicalSize::new(0,0))` is clamped rather than panicking. (`SoftwareRenderingContext::resize`
itself has a hard `assert!` on ≥1×1 at `:345-348`, so never call it directly with 0.)

### 4.3 Sequence to change viewport size at runtime

From `servo/tests/webview.rs:397-430` (`test_webview_resize_interactivity`):

```rust
assert_eq!(webview.size(), Size2D::new(500., 500.));
webview.resize(PhysicalSize::new(600, 600));
// spin until a frame arrives
wait_for_webview_scene_to_be_up_to_date(&servo_test, &webview);   // take_screenshot barrier
webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(
    DevicePoint::new(20., 520.).into())));                        // hit-tests in the NEW area
```

For sergho, on a `SIGWINCH` / crossterm `Event::Resize(cols, rows)`:

```rust
let (w, h) = (cols as u32 * CELL_W, rows as u32 * CELL_H);
webview.resize(PhysicalSize::new(w.max(1), h.max(1)));
servo.spin_event_loop();          // let the resize propagate to layout
// … keep spinning your normal loop; a new `notify_new_frame_ready` will arrive,
//   at which point paint() + read_to_image() with the NEW size.
```

Always re-read `rendering_context.size2d()` when building the `DeviceIntRect` for
`read_to_image` — don't cache the old dimensions, or you'll read a mismatched rect.

### 4.4 HiDPI scale factor

`servo/webview.rs:464-485`:

```rust
pub fn hidpi_scale_factor(&self) -> Scale<f32, DeviceIndependentPixel, DevicePixel>;   // :464
pub fn set_hidpi_scale_factor(&self, s: Scale<f32, DeviceIndependentPixel, DevicePixel>); // :472
```

Also settable at construction: `WebViewBuilder::hidpi_scale_factor(…)` (`servo/webview.rs:1085`),
default `Scale::new(1.0)` (`:1051`). It feeds `ViewportDetails` (`servo/webview.rs:248-264`):
`scaled_viewport_size = rendering_context_size / hidpi_scale_factor`, and it is what the page sees
as part of `devicePixelRatio` (`servo/tests/webview.rs:520-529`).

**For a terminal, keep it at 1.0.** Device pixels == the pixel grid you're going to downsample into
cells; there is no OS scaling to model. If you later want "zoom", use `set_page_zoom` instead
(below), which changes layout, not just magnification.

### 4.5 Zoom

```rust
pub fn set_page_zoom(&self, new_zoom: f32);                 // servo/webview.rs:661, clamped to [0.1, 10.0]
pub fn page_zoom(&self) -> f32;                             // :669
pub fn adjust_pinch_zoom(&self, delta: f32, center: DevicePoint); // :683, clamped to [1.0, 10.0]
pub fn pinch_zoom(&self) -> f32;                            // :691
pub fn device_pixels_per_css_pixel(&self) -> Scale<f32, CSSPixel, DevicePixel>; // :699
```

- **page zoom** changes the page's `devicePixelRatio` and **re-lays-out** (`:656-658`) — this is
  the useful one for a terminal: a smaller page zoom fits more content into the same pixel buffer,
  which means more readable text after downsampling to cells.
- **pinch zoom** is a pure compositor magnification, no relayout (`:676-679`).
- Test coverage of clamping: `servo/tests/webview.rs:476-487`.

`device_pixels_per_css_pixel()` (`:695-704`) combines page zoom, pinch zoom *and* hidpi — use it if
you need to map a CSS coordinate you got from JS back to a pixel in the frame buffer.

Note that changing page zoom needs a spin + a new frame, exactly like a resize.


## 5. Configuration: Preferences, Opts, resources, cargo features

### 5.1 How Opts and Preferences are installed

Both go through `ServoBuilder` (`servo/servo.rs:1407-1451`) and are consumed as the **first two
statements** of `Servo::new` (`servo/servo.rs:880-893`):

```rust
let opts = builder.opts.map(|opts| *opts);
opts::initialize_options(opts.unwrap_or_default());
let opts = opts::get();

let preferences = builder.preferences.map(|opts| *opts);
servo_config::prefs::set(preferences.unwrap_or_default());
```

**The asymmetry matters:**

- **`Opts` is a process-global `OnceLock`** (`config/opts.rs:272`).
  `initialize_options` is `OPTIONS.set(opts).expect("Already initialized")` (`:278-280`), and
  `opts::get()` is `OPTIONS.get_or_init(Default::default)` (`:288-294`). So **any read of
  `opts::get()` before `ServoBuilder::build()` silently locks in the defaults and makes your later
  `.opts(...)` panic**. One `Servo` per process, and never touch `opts::get()` early.
- **`Preferences` is an `RwLock`** (`config/prefs.rs:16`) — `prefs::set` can be called repeatedly,
  and individual prefs can be changed at runtime via
  `Servo::set_preference(&self, name: &str, value: PrefValue)` (`servo/servo.rs:1082`).
  `prefs::set` (`config/prefs.rs:41-88`) diffs, mirrors ~12 layout prefs into Stylo's static pref
  table, then notifies observers. Setting `layout_threads` therefore only takes effect *through*
  `prefs::set`, i.e. before `build()`.

### 5.2 `Preferences` — the macro and the fields that matter

`Preferences` (`config/prefs.rs:110-112`) is ~250 public fields with
`#[derive(..., ServoPreferences)]`. The derive (`servo-config-macro/lib.rs:10-105`) generates
`exists`, `get_value`, `set_value`, `type_of`, `diff`, `all_fields`. **The field name *is* the pref
name** (`layout_threads`, not `layout.threads`). Typed reads use `pref!(name)`
(`config/prefs.rs:91-96`).

**`Preferences::default()` ≠ `Preferences::const_default()`.** `const_default()`
(`config/prefs.rs:396+`) is the pure constant table; `impl Default` (`:608-627`) adds two runtime
behaviours you almost certainly want:

```rust
// config/prefs.rs:608-626
impl Default for Preferences {
    fn default() -> Self {
        let mut preferences = Self::const_default();
        preferences.user_agent = UserAgentPlatform::default().to_user_agent_string(); // :611
        if let Ok(p) = std::env::var("http_proxy").or_else(|_| std::env::var("HTTP_PROXY")) {
            preferences.network_http_proxy_uri = p;                                    // :612-615
        }
        if let Ok(p) = std::env::var("https_proxy").or_else(|_| std::env::var("HTTPS_PROXY")) {
            preferences.network_https_proxy_uri = p;                                   // :616-619
        }
        // ... no_proxy likewise
    }
}
```

**Always start from `Preferences::default()`**, or you lose proxy-from-env and get an empty UA.
(Servo's own test harness deliberately blanks the proxies — `servo/tests/common/mod.rs:59-61`.)

**User agent** — `user_agent: String` (`config/prefs.rs:402`), populated from
`UserAgentPlatform` (`:629-650`, variants `Desktop | Android | OpenHarmony | Ios`,
`to_user_agent_string()` at `:655`). On x86_64 Linux this yields roughly
`Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Servo/0.5.0 Firefox/140.0`. Servo already claims to be
Firefox 140, which is the right call for site compatibility — **don't "fix" it**.

**Prefs whose defaults will surprise you** (all verified against `const_default`):

| Pref | Default | Note |
|---|---|---|
| `dom_webxr_enabled` | **`true`** (`:492`) | plus `dom_webxr_glwindow_enabled`, `_openxr_`, `_hands_` — turn all off |
| `dom_gamepad_enabled` | **`true`** (`:445`) | turn off |
| `dom_sharedworker_enabled` | **`true`** (`:465`) | turn off unless you want them |
| `accessibility_enabled` | `false` (`:510`) | **must be `true`** for `set_accessibility_active` to do anything (`servo/webview.rs:920-922`) |
| `layout_grid_enabled` | **`false`** (`:560`) | CSS Grid **off by default** — this breaks a large fraction of the modern web. Turn it on. |
| `shell_background_color_rgba` | `[1.0,1.0,1.0,1.0]` (`:584`) | the `glClearColor` behind every page |
| `user_agent` | `""` in `const_default` (`:591`) | filled in by `impl Default` only |
| `viewport_meta_enabled` | `false` (`:592`) | enable for mobile-ish reflow (narrow terminals) |

**Other prefs worth setting for sergho:**

- Layout features that default off and matter: `layout_grid_enabled`, `layout_columns_enabled`,
  `layout_container_queries_enabled`, `layout_writing_mode_enabled`,
  `layout_variable_fonts_enabled`. Plus `dom_intersection_observer_enabled`,
  `dom_fontface_enabled`, `dom_adoptedstylesheet_enabled`, `dom_web_animations_enabled`,
  `dom_visual_viewport_enabled`.
- **JavaScript**: there is **no global "disable JS" pref** in 0.5.0. Nearest knobs:
  `js_disable_jit` (default `false`), `js_wasm_enabled` (`true`), `js_mem_max` (`-1` = unlimited —
  set an MB cap for a browser), `js_timers_minimum_duration` (`1000`).
  **`js_disable_jit = true` is the correct way to get an interpreter-only SpiderMonkey** while
  keeping the `js_jit` *cargo* feature — see §7 for why the cargo feature must stay on.
- **Fonts**: `fonts_default`, `fonts_serif`, `fonts_sans_serif`, `fonts_monospace` (all `""` =
  platform pick), `fonts_default_size: 16`, `fonts_default_monospace_size: 13`.
  Set `gfx_text_antialiasing_enabled = false` and `gfx_subpixel_text_antialiasing_enabled = false` —
  antialiasing is actively harmful when you're going to threshold/downsample into cells.
- `editing_caret_blink_time: 600` — set `<= 0` to disable blinking (`config/prefs.rs:597-606`
  returns `Option<Duration>`). A blinking caret means a repaint twice a second forever.
- **Threads**: `layout_threads: 3`, `thread_pool_workers_max: 4`,
  `thread_pool_async_runtime_workers_max: 6`, `thread_pool_webrender_workers_max: 4`. Bump on a
  16-core box.
- **Images**: there is no "don't load images" pref; the lever is
  `WebViewDelegate::load_web_resource` interception (§8.6), or CSS injected via
  `UserContentManager` (`servo/user_content_manager.rs`, `UserScript` re-exported at
  `servo/lib.rs:63`).
- Network: `network_connection_timeout: 15`, `network_http_cache_disabled: false`,
  `network_max_content_length: 5 MiB`, `network_use_webpki_roots: false`
  (false ⇒ `rustls-platform-verifier`, i.e. the system trust store).
- `devtools_server_enabled: false` — if you flip it, `Servo::new` starts a devtools server
  (`servo/servo.rs:928-935`), which is genuinely useful for debugging a headless browser from
  Firefox.

### 5.3 `Opts`

`config/opts.rs:22-91`, 19 fields. Defaults at `:243-267`, everything `None`/`false` **except**:

```rust
hard_fail: true,     // config/opts.rs:248
```

> **`hard_fail: true` means "exit on thread failure instead of displaying about:failure"**
> (`opts.rs:34`). For a TUI you want **`hard_fail = false`** so a panicking content process shows
> an error page instead of killing your terminal app mid-frame.

Fields of interest: `multiprocess` (`:42`), `force_ipc` (`:46`, forces `ipc_channel` even
single-process — good for shaking out serialization bugs), `background_hang_monitor` (`:49`),
`sandbox` (`:52`), `config_dir` (`:66`), `temporary_storage` (`:69`, in-memory storage — nice for a
private-by-default terminal browser), `certificate_path` (`:72`), `ignore_certificate_errors`
(`:81`), `host_file` (`:76`), `unminify_js`/`unminify_css` (`:84`, `:90`).

**There is no `headless` field and no output-file option.** Headless is structural: you build a
`SoftwareRenderingContext` instead of a `WindowRenderingContext`. `OutputOptions`
(`:238-241`, `FileName(String) | Stdout(f64)`) is only the *time profiler's* sink.

`debug: DiagnosticsLogging` (`:183-234`) is a bool array over `DiagnosticsLoggingOption`
(`:108-156`): `style-tree`, `rule-tree`, `flow-tree`, `stacking-context-tree`, `scroll-tree`,
`display-list`, `relayout-event`, `profile-script-events`, `style-stats`, `gc-profile`,
`progressive-web-metrics`, `accessibility-tree`. `DiagnosticsLogging::new()` (`:192`) reads
`$SERVO_DIAGNOSTICS` **only under `cfg(debug_assertions)`**; `Default::default()` does not.
`display-list` and `accessibility-tree` are the two you'll reach for.

**Multiprocess / `run_content_process`:** `pub fn run_content_process(token: String)`
(`servo/servo.rs:1298`, re-exported `servo/lib.rs:111`) is the child entry point; it receives opts
and prefs over IPC and re-installs them (`:1309-1310`), so **you don't re-apply configuration in
children** — but your `main()` must dispatch to it when invoked with the token.
Sandboxing (`create_sandbox`, via `gaol`) **panics** on Windows/iOS/Android/ARM/RISC-V
(`servo/servo.rs:1382-1394`); on x86_64 Linux it works. **For v1 stay single-process** — it's
simpler, `Rc`-friendly, and one less process to shut down cleanly.

### 5.4 Resources: `baked-in-resources` vs `submit_resource_reader`

`embedder-traits/resources.rs`. Readers are registered link-time with the `inventory` crate and
resolved by a `LazyLock`:

```rust
// embedder-traits/resources.rs:60-78
inventory::collect!(ResourceReader);
static RESOURCE_READER: LazyLock<ResourceReader> = LazyLock::new(|| {
    let mut it = inventory::iter::<ResourceReader>.into_iter();
    let Some(resource_reader) = it.next() else { panic!("No resource reader registered"); };
    if it.next().is_some() { log::error!("Multiple resource readers registered. ..."); }
    *resource_reader
});
```

The `baked-in-resources` default feature links `servo-default-resources`, which registers itself,
and `servo/lib.rs:149-150` keeps the linker from dropping it:

```rust
#[cfg(all(feature = "baked-in-resources", not(target_env = "ohos")))]
use servo_default_resources as _;
```

The 11 resources (`resources.rs:96-161`): `BluetoothBlocklist` (gatt_blocklist.txt, 2 KB),
`DomainList` (public_domains.txt, **106 KB** — the PSL, needed for correct cookie scoping),
`HstsPreloadList` (hsts_preload.fstmap, **1.95 MB** — the bulk of the cost), `BadCertHTML`,
`NetErrorHTML`, `BrokenImageIcon` (rippy.png), `CrashHTML`, `DirectoryListingHTML`,
`AboutMemoryHTML`, `DebuggerJS` (29 KB), `JsonViewerHTML`. Total ≈ **2.1 MB** of `include_bytes!`.

**If you provide no reader you get a hard runtime `panic!("No resource reader registered")`** at
first read — which happens during startup, while the constellation builds the resource threads.
There is no graceful fallback. One exception, documented at `resources.rs:122-126`: a *missing*
`BrokenImageIcon` falls back to a baked-in default, but a *provided but invalid* one **crashes**.

**Recommendation: keep `baked-in-resources`.** It is exactly designed for a single static binary —
compile-time embedding, no filesystem, no sandbox file list, works in content processes. 2.1 MB is
cheap. Use `submit_resource_reader!` only to shrink the binary (the realistic win is stubbing
`HstsPreloadList` to `b""`, saving 1.95 MB at the cost of losing HSTS preloading — a real security
regression). If you do, you **must** also set `default-features = false` and omit
`baked-in-resources`, or both readers register and you hit the nondeterministic
"multiple readers" path (`resources.rs:68-74`).

### 5.5 Cargo features

`servo/Cargo.toml:31-104`. `edition = "2024"`, `rust-version = "1.88.0"`.
**Defaults (`:46-51`): `baked-in-resources`, `bundled_freetype`, `clipboard`, `js_jit`.**

| Feature | Line | Default | Effect |
|---|---|---|---|
| `baked-in-resources` | 33 | ✅ | `dep:servo-default-resources` (~2.1 MB) |
| `bundled_freetype` | 42 | ✅ | `freetype-sys/bundled` — compiles FreeType2+libpng from C |
| `clipboard` | 43 | ✅ | `dep:arboard` (→ x11rb, wayland-sys, image) |
| `js_jit` | 60 | ✅ | `script/js_jit` → `mozjs/jit` → **enables the prebuilt SpiderMonkey archive** |
| `background_hang_monitor` | 32 | ❌ | adds the BHM sampling thread (also gated by `Opts::background_hang_monitor`) |
| `bluetooth` / `native-bluetooth` | 34-41 / 65 | ❌ | `native-bluetooth` alone is inert — it doesn't imply `bluetooth` |
| `crown` | 44 | ❌ | Servo's custom rustc lint plugin; needs a bespoke toolchain and is currently broken upstream. **Never enable.** |
| `debugmozjs` | 45 | ❌ | 423 MB archive variant |
| `dynamic_freetype` | 52 | ❌ | dlopen libfreetype — opposite of a static binary |
| `gamepad` | 53-57 | ❌ | |
| `jitspew` | 58 | ❌ | **forces mozjs from source** (`mozjs_sys/build.rs:512`) |
| `js_backtrace` | 59 | ❌ | |
| `media-gstreamer` | 61-64 | ❌ | needs system GStreamer dev packages |
| `no-wgl` | 66-71 | ❌ | Windows/ANGLE only |
| `profilemozjs` | 72 | ❌ | **forces mozjs from source** |
| `testbinding` | 73 | ❌ | WPT-only DOM surface |
| `tracing` | 74-84 | ❌ | `tracing` spans throughout |
| `vello` | 85 | ❌ | GPU canvas via wgpu |
| `webgl_backtrace` | 86-90 | ❌ | |
| `webgpu` | 91-97 | ❌ | `wgpu-core 30` + `wgpu-types` (large) |
| `webxr` | 98-104 | ❌ | also implies `gamepad` via `script/webxr` |

**Features that do NOT exist in 0.5.0:** `multiview`, `raqote`, `webdriver`, `media-dummy`.

- `webdriver` is not a feature — the `webdriver 0.53.0` crate is an *unconditional* dependency of
  `servo-embedder-traits`, `servo-script`, `servo-constellation` and others. You cannot compile it
  out. Runtime entry: `Servo::execute_webdriver_command` (`servo/servo.rs:1076`).
- `raqote` is gone. Canvas is **`vello_cpu`** (unconditional dep of `servo-canvas`) with optional
  GPU **`vello`**, selected at runtime by the `dom_canvas_backend` pref.
- There is no `media-dummy` feature because `servo-media-dummy` is an unconditional dependency
  (`servo/Cargo.toml:318-320`) and is the automatic fallback.

**The dummy media backend** (`servo/servo.rs:142-148`):

```rust
#[cfg(all(not(feature = "media-gstreamer"), not(target_env = "ohos")))]
mod media_platform {
    pub fn init() { ServoMedia::init::<servo_media_dummy::DummyBackend>(); }
}
```

`servo-media-dummy/lib.rs` is a genuine no-op, not a panicking stub: `can_play_type()` returns
`SupportsMediaType::No` (`:116-118`), every `DummyPlayer` method returns `Ok(())` (`:155-234`) and
it **never emits a `PlayerEvent`** — so `<video>`/`<audio>` elements are created, attach, and then
sit inert; nothing fires `loadedmetadata`, nothing crashes. `DummyAudioSink` (`:289-307`) lets
WebAudio graphs run silently. **For a terminal browser this is exactly right.**

#### Recommended dependency line

```toml
servo = { version = "0.5.0", default-features = false, features = [
    "baked-in-resources",
    "bundled_freetype",
    "js_jit",
] }
```

That is the default set **minus `clipboard`**. Per-decision risk:

| Decision | Rationale / risk |
|---|---|
| **`js_jit` KEPT — non-negotiable** | Dropping it flips `mozjs_sys` to a from-source SpiderMonkey build (20-60 min, needs Python + clang to cooperate with an ESR140 tree). See §7. If you want no JIT, keep the feature and set `js_disable_jit = true` at runtime. |
| **`bundled_freetype` KEPT** | Unbundled makes `freetype-sys/build.rs` do `pkg_config…probe("freetype2").unwrap()` — a hard build failure if absent. Bundled costs ~30 s of C compilation and gives a portable binary. (`harfbuzz-sys` is bundled unconditionally anyway.) |
| **`baked-in-resources` KEPT** | Otherwise a startup panic unless you write a reader. §5.4. |
| **`clipboard` DROPPED — safe** | `servo/clipboard_delegate.rs:159-177` provides a `fallback_clipboard` (an in-process `OnceLock<Mutex<String>>`) used whenever the feature is off, so in-page copy/paste still works; it just doesn't reach the system clipboard. And you're overriding `ClipboardDelegate` for OSC 52 anyway — all three of its methods have default bodies (`clipboard_delegate.rs:47-58`), so a partial impl is legal. Saves `arboard`, `x11rb`, `x11rb-protocol`. |
| `media-gstreamer` OFF | Dummy backend no-ops cleanly. No audio/video — a feature, not a bug, in a terminal. |
| `webxr` OFF | Also set `dom_webxr_enabled = false` (it defaults **true**). `servo-webxr-api` still compiles — it's a hard dep of `servo-canvas-traits`, just type definitions. |
| `webgpu` OFF | Saves `wgpu-core`. `navigator.gpu` absent; the pref already defaults false. |
| `vello` OFF | `<canvas>` still works via `vello_cpu`. A GPU path would need a real adapter — wrong for headless. |
| `tracing` OFF | `servo_tracing::instrument` compiles to nothing. Turn on only when profiling. |
| `background_hang_monitor` OFF | Also gated by `Opts::background_hang_monitor` (default false), so it costs nothing either way. |

`default-features = false` is safe here: the only things it removes are those four defaults. There
is no hidden default backend, because `servo-media-dummy` and `vello_cpu` are unconditional deps.

> **Caveat:** the observed successful build used **plain defaults**
> (`servo = "0.5.0"`). This exact `default-features = false` list has not been compiled on this
> machine. Both flips are low-risk by inspection, but budget one verification build.

## 6. Accessibility tree (text-mode reader feasibility)

### 6.1 The API

```rust
// servo/webview_delegate.rs:1085-1090
fn notify_accessibility_tree_update(&self, _webview: WebView,
                                    _tree_update: accesskit::TreeUpdate) {}

// servo/webview.rs:901
pub fn accesskit_tree_id(&self) -> Option<TreeId>;

// servo/webview.rs:919
pub fn set_accessibility_active(&self, active: bool) -> Option<TreeId>;
```

`accesskit` itself is re-exported at `servo/lib.rs:62`, so no direct dependency is needed for the
types (you *will* want `accesskit_consumer` — see §6.3).

`set_accessibility_active` (`servo/webview.rs:919-942`):

- **Returns `None` unconditionally unless `pref!(accessibility_enabled)`** (`:920-922`). That pref
  defaults to **`false`** (`config/prefs.rs:407`, default at `:510`). Servo's own test sets it
  explicitly (`servo/tests/accessibility.rs:544-556`).
- Idempotent (`:924-926`); mints a fresh `TreeId(Uuid::new_v4())` (`:929`); sends
  `EmbedderToConstellationMessage::SetAccessibilityActive`.
- **The doc comment at `:906-917` is a load-bearing warning**: you must graft the returned `TreeId`
  into your app's root AccessKit tree (via `accesskit::Node::set_tree_id`) *before* forwarding any
  update from this webview, "otherwise you may violate AccessKit's subtree invariants and
  **panic**". If your delegate can't do that yet, it must queue the updates.

### 6.2 Three-level graft structure

Servo emits **two** trees and you must supply a third:

1. **Your root tree** (`TreeId::ROOT`) — yours to build; must contain a node with
   `set_tree_id(webview.accesskit_tree_id().unwrap())`.
2. **The WebView tree**, emitted by `WebView::notify_document_accessibility_tree_id`
   (`servo/webview.rs:944-976`):
   ```rust
   let root_node_id = NodeId(0);
   let mut root_node = AccesskitNode::new(Role::ScrollView);
   let graft_node_id = NodeId(1);
   let mut graft_node = AccesskitNode::new(Role::GenericContainer);
   graft_node.set_tree_id(grafted_tree_id);        // -> the document's tree
   root_node.set_children(vec![graft_node_id]);
   self.delegate().notify_accessibility_tree_update(self.clone(), TreeUpdate { … });
   ```
3. **The document tree** from layout, rooted at a `Role::RootWebArea` node (that's `<body>`).

Net shape: `ROOT → graft → ScrollView → graft → RootWebArea → …`.

### 6.3 Updates are incremental deltas, not snapshots

`accesskit::TreeUpdate` is a delta: "Each node in this list will overwrite any existing node with
the same ID… fields that are unchanged from the previous version must still be set to the same
values as before." `tree: Option<Tree>` is only required on the first update per `tree_id`.

Servo's layout side does real damage tracking —
`LocalAccessibilityDamage { SubtreeChanged, RoleChanged, TextChanged }`
(`servo-layout-0.5.0/accessibility_tree.rs:26-38`) and `AccessibilityUpdate`
(`:41-53`) — and the deltas are genuinely minimal, per the tests:

- delete an `<h2>` → **1 node** in the update (`servo/tests/accessibility.rs:291-295`)
- append text to an `<h1>` → **2 nodes**: the `TextRun` and its `Heading` parent (`:380-385`)
- two `moveBefore`/`appendChild` calls → **3 nodes** (`:336-344`)

**Consequence: you must maintain a persistent consumer-side tree.** Use `accesskit_consumer`
(servo dev-depends on `accesskit_consumer = "0.35.0"`, `servo/Cargo.toml:385-386`) —
`Tree::new(root_update, is_host_focused)` then `tree.update_and_process_changes(update, &mut h)`,
exactly as `servo/tests/accessibility.rs:627-631`.

### 6.4 What the tree actually contains — and doesn't

The decisive evidence is the *producer*, `servo-layout-0.5.0/accessibility_tree.rs`, because it
bounds what can ever appear. The role map is **15 HTML tags, total** (`:1152-1172`):

```rust
static HTML_ELEMENT_ROLE_MAPPINGS: LazyLock<FxHashMap<LocalName, Role>> = LazyLock::new(|| {
    [ (local_name!("article"), Role::Article),
      (local_name!("aside"),   Role::Complementary),
      (local_name!("body"),    Role::RootWebArea),
      (local_name!("footer"),  Role::ContentInfo),
      (local_name!("h1"), Role::Heading), … (local_name!("h6"), Role::Heading),
      (local_name!("header"),  Role::Banner),
      (local_name!("hr"),      Role::Splitter),
      (local_name!("main"),    Role::Main),
      (local_name!("nav"),     Role::Navigation),
      (local_name!("p"),       Role::Paragraph),
    ].into_iter().collect()
});
```

with the fallback (`role_from_dom_node`, `:832-843`) mapping any other element to
`Role::GenericContainer` and any text node to `Role::TextRun`.

**So `a`, `img`, `input`, `button`, `select`, `textarea`, `ul`, `ol`, `li`, `table`, `td`, `form`,
`div`, `span`, `code`, `em`, `strong`, `section`, `figure` are ALL `Role::GenericContainer`.**
Confirmed by test assertions (`servo/tests/accessibility.rs:321`, `:326`, `:449`, `:473`, `:513`).

The complete set of node properties Servo ever writes — **5 of accesskit's ~70**:

| Property | Setter | Written when |
|---|---|---|
| `role` | `:874-881` | always |
| `label` | `:887-903` | **only for `Role::Heading`** |
| `html_tag` | `:909-915` | at node creation, for any element |
| `value` | `:921-928` | **only for text nodes** |
| `children` | `:762` | structural |
| `tree_id` | `webview.rs:961` | graft nodes only |

A grep across every servo 0.5.0 crate for `set_url(`, `set_bounds(`, `set_level(`,
`set_character_lengths`, `set_toggled`, `set_placeholder`, `set_description(` finds **zero hits in
any accessibility code path**.

Point by point:

- **Text runs?** Yes — one `Role::TextRun` per DOM text node, with `value` = raw
  `text_content()` (`accessibility_tree.rs:778-784`); asserted at
  `servo/tests/accessibility.rs:94-99`. **But no character positions**: `character_lengths`,
  `character_positions`, `character_widths`, `word_starts` are never set. And a `TextRun` is one
  **DOM text node**, not one **line box** — it carries no wrapping information.
- **Links with URLs?** **No.** `<a>` is an anonymous `GenericContainer`; `set_url` is never called.
  You cannot get an `href` out of this tree at all.
- **Headings with level?** **No.** `h1`–`h6` all collapse to `Role::Heading`; `set_level` is never
  called. You can only recover the level from `html_tag()` (`"h1"`…`"h6"`).
- **Form fields with values/labels?** **No.** No `TextInput`/`CheckBox`/`Button` roles, no `value`,
  no `toggled`, no `placeholder`, no `labelled_by`. There is not a single form-control test in the
  681 lines.
- **Bounding boxes?** **None whatsoever.** `set_bounds` is never called; `Node::bounds` is always
  `None`. No `transform`, no `scroll_x`/`scroll_y`. **The tree has zero coordinate information.**
- **Images with alt text?** **No.** `<img>` → `GenericContainer`, no `label`, no `description`.
- **Lists, tables?** **No.** All `GenericContainer`. No `List`/`ListItem`/`Table`/`Row`/`Cell`,
  no `row_index`/`column_index`.

The `label` computation is heading-only by construction (`accessibility_tree.rs:1174-1176`):

```rust
/// <https://w3c.github.io/aria/#namefromcontent>
static NAME_FROM_CONTENTS_ROLES: LazyLock<FxHashSet<Role>> =
    LazyLock::new(|| [(Role::Heading)].into_iter().collect());
```

That set contains exactly **one** role. It concatenates descendant `TextRun` values
(`label_from_descendants`, `:814-836`) with naive `push_str` and a single outer `.trim()` — which
leaks a **whitespace bug** you would inherit; `servo/tests/accessibility.rs:533-536` asserts
`Some("We really really  like owls")`, note the double space.

Also: nothing in `accessibility_tree.rs` prunes `display:none` / `visibility:hidden` /
`aria-hidden` subtrees, so you would likely surface hidden nav drawers and possibly
`<script>`/`<style>` text.

### 6.5 Verdict: not viable for v1; use `evaluate_javascript` instead

Roles that actually appear: 11 DOM-mapped (`RootWebArea`, `TextRun`, `Heading`, `Paragraph`,
`Article`, `Complementary`, `ContentInfo`, `Banner`, `Main`, `Navigation`, `Splitter`) plus
`ScrollView`, `GenericContainer` and the transient `Unknown`. Properties used: 5 of ~70. Servo's
a11y implementation in 0.5.0 is a **structural skeleton** — enough to graft into AccessKit and pass
mutation tests, not enough to drive a screen reader, let alone a renderer.

What you could build today is a reader mode limited to those 15 tags. What blocks it:

1. **No links** — fatal. A browser you can't navigate is not a browser.
2. **No geometry** — fatal for interaction. With `bounds` always `None` you cannot map a tree node
   to a viewport position, so you **cannot synthesize a click** on a link from the tree. Your
   render layer and your input layer (§3) would be completely disconnected.
3. **No form controls, no images/alt, no lists, no tables.**
4. **No line-box information** — no way to reproduce actual line breaking, columns, floats, or
   visual order. You get DOM order, wrapped by you.

**The better path is `WebView::evaluate_javascript`** (`servo/webview.rs:766-776`):

```rust
pub fn evaluate_javascript<T: ToString>(
    &self,
    script: T,
    callback: impl FnOnce(Result<JSValue, JavaScriptEvaluationError>) + 'static,
)
```

Plumbing in `servo/javascript_evaluator.rs:36-51` (`evaluate`) and `:53-63`
(`finish_evaluation`); completion routed at `servo/servo.rs:795-799`.
`JSValue` (`embedder-traits/lib.rs:1038-1050`): `Undefined, Null, Boolean, Number, String,
Element(String), ShadowRoot, Frame, Window, Array(Vec<JSValue>), Object(HashMap<..>)`.
Errors (`:1083-1099`) include **`WebViewNotReady`**, which fires while a load is in flight — so
gate on `LoadStatus::Complete`. The sync wrapper pattern is
`servo/tests/common/mod.rs:191-211`.

Why JS wins decisively:

- Full DOM: `href`, `alt`, `value`, `checked`, `aria-*`, `<title>`.
- **`getBoundingClientRect()` / `elementFromPoint()`** — real layout geometry in CSS pixels. This
  is the killer feature: it lets you lay out the terminal view in the page's actual visual order,
  *and* synthesize a `MouseMove` + `MouseButton` Down/Up at a link's rect centre using
  `WebViewPoint::Page(...)`, which Servo scales for you (`embedder-traits/lib.rs:68`).
  **That closes the loop between renderer and input, which the a11y tree fundamentally cannot.**
- `getComputedStyle` gives real visibility filtering and styling hints.
- `Range.getClientRects()` gives genuine inline text segmentation with positions.
- Return one `JSON.stringify`'d string and parse with serde — cleaner than unpacking nested
  `JSValue`, and it dodges Servo's serialization limits.
- Servo's own a11y tests drive every mutation through `evaluate_javascript`
  (`servo/tests/accessibility.rs:284`, `:329`, `:374`, `:426`, `:475`, `:519`) — it is
  well-exercised.

**Recommended staging:**

- **v1** — JS extraction. On `LoadStatus::Complete`, inject a reader script that
  `JSON.stringify`s `{tag, role, text, href, rect, styles}` per node; lay out to the terminal grid;
  keep a `cell -> CSS rect` map so `Enter` on a focused link becomes a synthesized click at
  `WebViewPoint::Page(rect.centre)`. Scroll via `InputEvent::Wheel` and `Scroll::Start`/`End`.
- **v2** — keep the JS path; optionally enable the a11y tree purely as a **cheap change signal**
  (`notify_accessibility_tree_update` tells you the DOM moved without polling), then re-run the JS
  extraction. That is a genuinely good use of the incremental tree that doesn't depend on any of
  its missing data.
- **v3+** — revisit once upstream lands `Role::Link` + `url`, `bounds`, and form-control roles.
  Track `tests/wpt/mozilla/tests/accessibility-tree/` (referenced at
  `servo/tests/accessibility.rs:539-542`).

One handy pref seen in the a11y test setup: `dom_servo_helpers_enabled`
(`config/prefs.rs:210`, default `false`) exposes bare element-id globals — useful for debugging
injected scripts.

## 7. Build reality

### 7.1 Verdict up front

**The build succeeded**, on stable rustc 1.98.1, in **4m20s wall / 42m24s user** (≈9.8× parallel
efficiency on 16 cores), with **zero errors, zero warnings, zero `cargo:warning=` lines**, and
**SpiderMonkey came from a prebuilt archive** (no source build).

```
   Compiling servo v0.5.0
   Compiling sergho v0.1.0 (/path/to/sergho)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 4m 20s
real 4m20.705s   user 42m24.699s   sys 3m39.724s   exit=0
```

195 crates downloaded, **620 compiled**, 819 packages in `Cargo.lock`.

### 7.2 `mozjs_sys` 140.14.0-0: prebuilt by default — but conditionally

`mozjs_sys/build.rs` (1307 lines). `main()` (`:75-116`) calls `should_build_from_source()` and, if
false, downloads and unpacks a prebuilt tarball.

```rust
// mozjs_sys/build.rs:496-518
fn should_build_from_source() -> bool {
    if env::var_os("MOZJS_FROM_SOURCE").is_some() { true }
    else if env::var_os("MOZJS_CREATE_ARCHIVE").is_some() { true }
    else if env::var_os("MOZJS_ARCHIVE").is_some() { false }
    else if env::var_os("CARGO_FEATURE_INTL").is_none() {
        println!("intl feature is disabled. Building from source directly."); true }
    else if !env::var_os("CARGO_FEATURE_JIT").is_some() {
        println!("jit feature is NOT enabled. Building from source directly."); true }
    else if env::var_os("CARGO_FEATURE_JITSPEW").is_some() { true }
    else { false }
}
```

> **This is the single most important build fact in the whole document.** The prebuilt archive is
> used only when **both `intl` AND `jit` are on** and `jitspew` is off.
>
> `intl` is always on (`servo-script-0.5.0/Cargo.toml:262-269` and
> `servo-script-bindings-0.5.0/Cargo.toml:78-84` both request
> `js = { package = "mozjs", default-features = false, features = ["intl", "libz-sys"] }`).
> `jit` arrives **only** via servo's `js_jit` feature → `script/js_jit` → `js/jit` →
> `mozjs_sys/jit`. Because servo-script sets `default-features = false`, mozjs's own
> `default = ["jit","libz-sys","intl"]` is bypassed.
>
> **Therefore: `default-features = false` on `servo` without re-adding `js_jit` silently switches
> to a full from-source SpiderMonkey build.** This is the #1 trap, and it is why §5.5 marks
> `js_jit` non-negotiable.

**Archive URL** (`build.rs:1215-1250`, name at `:1092-1101`):

```
https://github.com/servo/mozjs/releases/download/mozjs-sys-v{CARGO_PKG_VERSION}/libmozjs-{TARGET}[-debugmozjs-O{level}].tar.gz
```

For this box:
`https://github.com/servo/mozjs/releases/download/mozjs-sys-v140.14.0-0/libmozjs-x86_64-unknown-linux-gnu.tar.gz`
— **19,381,532 bytes (18.5 MiB)**, unpacking to **75 MB**. It is fetched with a **`curl` subprocess**
(`curl -L -f -s -o …`), not a Rust HTTP client, so `curl` must be on `PATH`.

Downloaded artifacts on disk after this build:

```
target/debug/build/mozjs_sys-*/out/build/
  libjs_static.a   72,781,830   (mtime Aug 20 01:48 — servo CI build date, not today)
  libjsapi.a        1,279,272
  libjsglue.a       2,039,038
  jsapi.rs          1,436,400
  gluebindings.rs      55,306
```

Scale for other targets: aarch64-linux 19.8 MB, x86_64-windows-msvc 87 MB, and the
`debugmozjs-O3` linux variant **423 MB**.

**Every env var `build.rs` reads.** Declared rerun list at `:14-32`:
`AR AS CC CFLAGS CPP CPPFLAGS CXX CXXFLAGS MAKE MOZBUILD_STATE_PATH MOZTOOLS_PATH MOZJS_ARCHIVE
MOZJS_CREATE_ARCHIVE MOZJS_FORCE_RERUN MOZJS_FROM_SOURCE PYTHON STLPORT_LIBS`.

| Var | Line | Effect |
|---|---|---|
| `MOZJS_FROM_SOURCE` | 496 | force full SpiderMonkey source build |
| `MOZJS_CREATE_ARCHIVE` | 113, 499 | build from source **and** emit `libmozjs-<target>.tar.gz` (`compress_static_lib`, `:1013-1087`); strips first (`:1049-1059`) — unstripped `libjs_static.a` is ~1.6 GB |
| `MOZJS_ARCHIVE` | 81-86, 504 | tried as a **URL base** first, else a local path. Failure **panics** ("specified manually", comment at `:84`) |
| `MOZJS_ATTESTATION` | 1145-1213 | `0/off/false` = **default, disabled**; `1/on/true/lenient` = verify with `gh attestation verify -R servo/mozjs`, fall back to source on failure; `2/strict/force` = panic on failure. Needs the `gh` CLI. |
| `MOZJS_FORCE_RERUN` | 119 | suppresses all rerun-if-changed emission (always rerun) |
| `MOZBUILD_STATE_PATH` | 169-173 | mozbuild venv/state dir; defaults inside `$OUT_DIR` so `cargo clean` reclaims it |
| `MAKE` | 740 | else prefers `gmake`, falls back to `make` (`find_make`, `:738-747`) |
| `CXXSTDLIB` | 470, 599 | overrides `-lstdc++` / `-lc++` |
| `MOZTOOLS_PATH`, `MOZILLABUILD` | 713, 728 | Windows only |
| `CLANG_PATH` | 382-387 | macOS only, when the compiler is bare `c++` |
| `WASI_SDK_PATH` / `WASI_SYSROOT` | 63-71 | wasm only |
| `NUM_JOBS`, `CARGO_MAKEFLAGS` | 231-235 | Make 4.4+ jobserver workaround (`is_buggy_make_version`, `:304-321`). **Arch's Make 4.4.1 is on the "buggy" list**, so build.rs passes `--jobs=$NUM_JOBS` instead of inheriting cargo's jobserver. |
| `DEP_ENCODING_C_MEM_INCLUDE_DIR`, `DEP_Z_ROOT`, `DEP_Z_INCLUDE` | 186, 201, 215 | from sibling `-sys` crates |
| `CARGO_FEATURE_{INTL,JIT,JITSPEW,DEBUGMOZJS,PROFILEMOZJS}` | 506-513, 558, 587 | see the gate above |
| `SM_TARGET_ENV_VARS` | 33-47, 175-179 | `AR AS CC CFLAGS CPP CPPFLAGS CXX CXXFLAGS READELF OBJCOPY WASI_SDK_PATH`, resolved cc-rs style (`<VAR>_<target>` → `TARGET_<VAR>` → `<VAR>`; `:1284-1307`) |
| `STRIP` | 1050 | used by `MOZJS_CREATE_ARCHIVE` |
| set unconditionally | 58, 61, 184 | `MOZCONFIG=""`, `MOZ_NO_DEBUG_RTL=1`, `PYTHONDONTWRITEBYTECODE=1` |

`libz-rs` and `libz-sys` are mutually exclusive and one is **mandatory** — `build.rs:192-197`
panics otherwise. Servo picks `libz-sys`.

### 7.3 System tool requirements, per path

**Prebuilt path (the default):** `curl` on `PATH`, a C++ toolchain for *linking* only
(`-lstdc++`, `build.rs:472-479`), and `make`'s presence is merely *probed*
(`is_buggy_make_version` warns, doesn't fail). **No Python. No autoconf2.13. No yasm. No
llvm-config. No cmake** (for mozjs — other crates like `aws-lc-sys` and `libsqlite3-sys` do need
cmake).

**Does bindgen run on the prebuilt path? No.** `main()` at `:96-97` calls only
`link_static_lib_binaries` + `link_bindgen_static_lib_binaries`; `build_bindings()`
(`:339-445`) is exclusively inside the `if build_from_source` branch (`:102-105`). The tarball
ships pre-generated `jsapi.rs` and `gluebindings.rs`. `bindgen 0.72.1` is still *compiled* as a
build-dependency but never *invoked* — and because `mozjs_sys` declares it
`default-features = false, features = ["runtime"]`, clang-sys `dlopen`s libclang lazily, so
**libclang is not needed at build time on the prebuilt path at all**.

**From-source path** additionally needs `python3` (mozbuild builds its own virtualenv;
`mozjs/js/src/configure` is a `sh` shim onto `configure.py`), `clang`/`clang++` or gcc, GNU
`make`/`gmake`, and **libclang at build time** because bindgen actually runs.
`autoconf2.13` is **not** needed (modern mozbuild uses the checked-in `configure.py`), and `yasm`
is **not** needed for x86_64 SpiderMonkey 140. Configure flags from `makefile.cargo`:
`--disable-jemalloc --disable-js-shell --disable-tests --disable-export-js --disable-shared-js
--build-backends=RecursiveMake`. Budget **20-60 min** on 16 cores plus ~1.6 GB of disk for the
unstripped static lib.

### 7.4 Stable vs nightly — **stable, confirmed**

- `grep -rn '#!\[feature('` across all `servo-*-0.5.0`, `mozjs-0.21.6`, `mozjs_sys/src`,
  `stylo-0.20.0`: **zero hits**.
- Every servo crate declares `rust-version = "1.88.0"`; none ships a `rust-toolchain.toml`.
- Empirically: the whole 620-crate graph compiled on **stable 1.98.1**.
- The only nightly-adjacent thing is the `crown` feature (Servo's custom lint driver), which is
  currently broken upstream. Leave it off.

### 7.5 rustc 1.98 / clang 22 / Python 3.14

This machine has clang 22.1.8, Python 3.14.7, cmake 4.4.3, Make 4.4.1, and **no** `llvm-config`,
`yasm`, or `autoconf2.13` — and it built servo 0.5.0 cleanly. That's the strongest evidence
available, though note it exercised only the *prebuilt* path, so clang and Python were never asked
to compile SpiderMonkey.

- **Python 3.14** — there *was* a real breakage (`AttributeError: module 'ast' has no attribute
  'Str'`), filed as servo/mozjs#673 and fixed by PR #674. **The fix is present in 140.14.0-0**:
  `mozjs_sys/mozjs/python/mozbuild/mozbuild/frontend/reader.py:473` now uses `ast.Constant`, not
  the removed `ast.Str`. So even the from-source path should survive Python 3.14.
- **clang 22** — no matching open servo/mozjs issue; the clang-version issues in that tracker are
  Windows/MSVC-specific. Residual risk is confined to the from-source path, where SpiderMonkey 140
  ESR predates clang 22 and new `-W…` errors are the usual failure mode.

**Recommendation: pin yourself to the prebuilt path and never leave it.** Optionally set
`MOZJS_ATTESTATION=1` in CI for supply-chain verification (needs `gh`; off by default).

### 7.6 What the log tells us about active features

`Cargo.toml` is bare (`servo = "0.5.0"`), so only servo's **defaults** were
exercised: `baked-in-resources`, `bundled_freetype`, `clipboard`, `js_jit`. Corroborating evidence:

| Log evidence | Meaning |
|---|---|
| `arboard v3.6.1`, `x11rb`, `x11rb-protocol`, `x11-dl`, `wayland-sys` | `clipboard` ON |
| `servo-default-resources v0.5.0` | `baked-in-resources` ON |
| `freetype-sys v0.23.0`, no pkg-config probe | `bundled_freetype` ON |
| prebuilt mozjs archive downloaded | `js_jit` ON |
| `servo-media-dummy v0.5.0`, **no** `servo-media-gstreamer` anywhere | dummy media backend |
| `vello_cpu 0.0.9`, `vello_common`, but no `vello`/`wgpu` | CPU canvas only |
| no `wgpu-core`, no `servo-webgpu` | `webgpu` OFF |
| `servo-webxr-api` present but no `servo-webxr`/`openxr` | `webxr` OFF (the API crate is a hard dep of `servo-canvas-traits`) |
| `webdriver v0.53.0` | **unconditional** — not feature-gated, cannot be removed |
| `gaol v0.2.1` | sandbox support, unconditional on linux x86_64 |

Heavyweights visible: `aws-lc-sys 0.45.0`, `mozangle 0.6.0`, `glslopt 0.1.14`, `webrender 0.70.0`,
`stylo 0.20.0`, `harfbuzz-sys 0.7.0` (bundled unconditionally), `icu_capi 1.5.0`,
`libsqlite3-sys 0.36.0`, `zstd-sys`, `tikv-jemalloc-sys`.

### 7.7 Two important caveats about this "success"

**1. Nothing was linked.** `src/main.rs` is
`fn main() { println!("Hello, world!"); }` — it never references `servo`. The resulting 4.5 MB
binary shows only `libc`, `libgcc_s`, `linux-vdso` under `ldd`. So the build proves
**compilation** of the full graph but proves **nothing about linking**: `libjs_static.a` (72 MB),
fontconfig, freetype, EGL and the rest were all dropped by the linker. **Expect the first real
`use servo::…` build to surface link-time issues, a much larger binary, and a noticeably longer
link step.**

**2. A widely-repeated claim about surfman is wrong — and I checked.** Reading only
`servo/Cargo.toml:348-350` (`surfman = { features = ["chains"] }`) suggests `sm-x11` is never
enabled, which would make `wayland_default` true (`surfman/build.rs:33`) and select the
**Wayland-only** backend — implying `SoftwareRenderingContext::new()` fails with
`Error::ConnectionFailed` on a bare TTY or SSH session. **That conclusion is incorrect.**

`servo-paint-api-0.5.0/Cargo.toml:140-145` requests surfman with `sm-x11`:

```toml
[dependencies.surfman]
version = "0.13.0"
features = ["chains", "sm-x11"]
```

and `servo-paint-api` is a hard dependency of `servo`. Cargo unifies features across the graph, so
`sm-x11` **is** on. Confirmed empirically in `Cargo.lock:7210-7233`, where the resolved `surfman`
dependency list includes **`x11-dl`** (and `sm-x11 = ["x11-dl"]` is the only way that appears);
`x11-dl 2.21.0` also shows up in the build log.

Therefore `x11_platform = true`, `wayland_default = all(true, any(not(true), false)) = false`, and
`surfman/src/lib.rs:53-54` selects `pub use unix as default` — the multi-backend
`MultiConnection<Multi<Wayland, X11>, mesa_surfaceless>` whose `new()` falls back to
**`EGL_PLATFORM_SURFACELESS_MESA`** when neither display server answers. See §1.6 for the full
chain. **Headless over SSH with no `DISPLAY`/`WAYLAND_DISPLAY` works, with Mesa's libEGL as the
only runtime requirement** (`pacman -S mesa`). No compositor, no Xvfb.

This is worth re-verifying empirically the moment sergho actually links, since it is the
load-bearing assumption of the whole design: run with `env -u DISPLAY -u WAYLAND_DISPLAY` and
assert `SoftwareRenderingContext::new()` returns `Ok`.

## 8. Lifecycle, delegates, shutdown

### 8.1 Shutdown

There is **no `Servo::deinit()`** in 0.5.0. Shutdown is entirely `Drop`-driven:

```rust
// servo/servo.rs:856-865
impl Drop for ServoInner {
    fn drop(&mut self) {
        self.constellation_proxy.send(EmbedderToConstellationMessage::Exit);
        self.shutdown_state.set(ShutdownState::ShuttingDown);
        while self.spin_event_loop() {
            std::thread::sleep(Duration::from_micros(500));
        }
    }
}
```

So dropping the last `Servo` handle **blocks the calling thread** until the constellation reports
`FinishedShuttingDown`. Implications:

- **Restore the terminal before dropping `Servo`.** If you drop it while in raw mode / alt screen
  and shutdown takes a second, the user stares at a frozen screen. Do
  `disable_raw_mode(); LeaveAlternateScreen;` then `drop(host)`.
- **Drop order matters:** drop your `WebView`s first (their `Drop` sends `CloseWebView` and
  removes them from the painter, `servo/webview.rs:133-140`), then `Servo`, then the
  `Rc<SoftwareRenderingContext>`. If you put them in one struct, declare the fields in that order
  (Rust drops struct fields in declaration order).
- Do **not** drop `Servo` from inside a delegate callback (re-entrant `spin_event_loop`).
- `Servo` is `Rc`, so a stray clone (or an `Rc` cycle through the delegate — see §2.4) means
  `Drop` never runs and the process hangs on exit with live Servo threads. Use
  `std::process::exit()` as a last-resort escape hatch only if you've already flushed the terminal.

### 8.2 `ServoDelegate` — complete trait

`servo/servo_delegate.rs:21-47`. **Every method has a default no-op body**, so
`impl ServoDelegate for MyThing {}` is legal, and `DefaultServoDelegate` (`:49-50`) is installed
automatically by `Servo::new` (`servo/servo.rs:1006`). You only need `set_delegate` if you care
about:

```rust
fn notify_error(&self, _error: ServoError) {}                       // :23
fn notify_devtools_server_started(&self, _port: u16, _token: String) {} // :26
fn request_devtools_connection(&self, _request: AllowOrDenyRequest) {}  // :29
fn load_web_resource(&self, _load: WebResourceLoad) {}              // :37
fn show_notification(&self, _notification: Notification) {}         // :40
fn show_console_message(&self, _level: ConsoleLogLevel, _message: String) {} // :46
```

`ServoError` (`:9-19`): `LostConnectionWithBackend` (unrecoverable — the engine is gone; surface it
and quit), `DevtoolsFailedToStart`, `ResponseFailedToSend`.
`spin_event_loop` also raises `LostConnectionWithBackend` proactively if the constellation channel
disconnects (`servo/servo.rs:323-327`) — **worth handling, it's your "servo died" signal.**

### 8.3 `WebViewDelegate` — complete trait, all defaulted

`servo/webview_delegate.rs:917-1090`. Every method has a default empty body; `DefaultWebViewDelegate`
is used if you don't supply one (`servo/webview.rs:1052`). Full list with line numbers:

```
screen_geometry(webview) -> Option<ScreenGeometry>             :922
notify_url_changed(webview, url)                               :927
notify_page_title_changed(webview, Option<String>)             :930
notify_status_text_changed(webview, Option<String>)            :933
notify_focus_changed(webview, bool)                            :936
notify_animating_changed(webview, bool)                        :941
notify_load_status_changed(webview, LoadStatus)                :944
notify_cursor_changed(webview, Cursor)                         :947
notify_favicon_changed(webview)                                :950
notify_new_frame_ready(webview)                                :952   <-- REQUIRED in practice
notify_history_changed(webview, Vec<Url>, usize)               :956
notify_traversal_complete(webview, TraversalId)                :958
notify_closed(webview)                                         :962
notify_input_event_handled(webview, InputEventId, InputEventResult) :967
notify_crashed(webview, reason: String, backtrace: Option<String>)  :975
notify_media_session_event(webview, MediaSessionEvent)         :978
notify_fullscreen_state_changed(webview, bool)                 :984
request_navigation(webview, NavigationRequest)                 :988
request_unload(webview, AllowOrDenyRequest)                    :991
request_move_to(webview, DeviceIntPoint)                       :993
request_protocol_handler(...)                                  :999
request_resize_to(webview, DeviceIntSize)                      :1011
request_create_new(parent, CreateNewWebViewRequest)            :1031
request_permission(webview, PermissionRequest)                 :1035
request_authentication(...)                                    :1038
show_bluetooth_device_dialog(...)                              :1046
show_embedder_control(webview, EmbedderControl)                :1055
hide_embedder_control(webview, EmbedderControlId)              :1061
load_web_resource(webview, WebResourceLoad)                    :1070
show_notification(webview, Notification)                       :1073
show_console_message(webview, ConsoleLogLevel, String)         :1077
notify_accessibility_tree_update(webview, accesskit::TreeUpdate) :1085
```

### 8.4 The "does it deadlock?" question — answer: no

**All async requests auto-respond on drop.** The mechanism is `IpcResponder`:

```rust
// servo/responders.rs:151-163
impl<T> Drop for IpcResponder<T> {
    fn drop(&mut self) {
        if !self.response_sent {
            let response = self.default_response.take().expect("Guaranteed by inherent impl");
            let _ = self.response_sender.send(response);
        }
    }
}
```

`NavigationRequest` has its own equivalent (`servo/webview_delegate.rs:61-62` + `:41-58`), with the
doc "**If not handled, the request will automatically be allowed**" (`:31`). Defaults per the trait
docs:

- `request_navigation` → **allowed** by default (`:987`)
- `request_unload` → **allowed** by default (`:990`)
- `request_protocol_handler` → **denied** by default (`:996`)
- alerts/prompts/`SimpleDialog` → auto-dismissed when the `SimpleDialog` value is dropped
- `request_create_new` → responds `None` (no new webview) if the request is dropped

So the **minimum viable delegate that cannot hang** is:

```rust
struct Delegate { /* flags */ }
impl WebViewDelegate for Delegate {
    fn notify_new_frame_ready(&self, webview: WebView) { webview.paint(); self.dirty.set(true); }
}
```

That is genuinely it. Everything else is optional.

**The one real trap** is the opposite of a deadlock — it's *keeping* controls alive. From
`servo/tests/common/mod.rs:141-144`:

> `// Even if not used, controls must be stored so that they do not automatically reply when dropped.`

If you store `EmbedderControl` values (e.g. to render a `<select>` picker in the TUI later) you
**own the obligation to answer them**. `hide_embedder_control(webview, EmbedderControlId)`
(`:1061`) tells you when Servo has withdrawn one — drop your stored copy then, or you'll leak
and the page will wait forever. For v1: **do not store them.** Implement
`show_embedder_control` as an empty body (or log it) and let each control drop immediately with its
default answer.

`EmbedderControl` variants (`servo/webview_delegate.rs:340-359`): `SelectElement`, `ColorPicker`,
`FilePicker`, `InputMethod`, `SimpleDialog`, `ContextMenu`. `.id()` at `:363`.

### 8.5 `request_navigation`

```rust
// servo/webview_delegate.rs:32-58
pub struct NavigationRequest { pub url: Url, /* private */ }
impl NavigationRequest {
    pub fn allow(mut self);   // :41
    pub fn deny(mut self);    // :51
}
```

Because the default is *allow*, sergho only needs to implement this if it wants a URL allowlist,
a "confirm before leaving" prompt, or to intercept `mailto:`-style schemes. Note the request is
also delivered for `<iframe>` navigations, not just top-level.

### 8.6 `load_web_resource`

Present on both delegates: `ServoDelegate::load_web_resource` (`servo/servo_delegate.rs:37`) for
loads **not** tied to a webview, and `WebViewDelegate::load_web_resource`
(`servo/webview_delegate.rs:1070`) for loads that are. If not handled the load proceeds normally;
`WebResourceLoad::intercept` lets you substitute the response. Useful later for blocking trackers,
stubbing images (a terminal browser has little use for a 3 MB hero JPEG), or offline caching.
Not needed for v1.

### 8.7 `notify_crashed`

`servo/webview_delegate.rs:975` — called when a *pipeline* in this webview panics, with a reason
string and optional backtrace. Routed from `ConstellationToEmbedderMsg::Panic`
(`servo/servo.rs:837-843`). **Implement it in v1**: a panicked pipeline leaves the webview
displaying stale pixels forever with no other signal. Show the message in the status bar and offer
`reload()`.

Related: `net::image_cache::should_panic_hook_suppress_termination` is re-exported
(`servo/lib.rs:72`) for embedders that install a custom panic hook — Servo expects some panics
in the image cache to be non-fatal.

### 8.8 Minimum viable setup, in order

```
1. rustls provider install_default()
2. SoftwareRenderingContext::new(size)  -> Rc<...>    (before spawning any threads!)
3. rendering_context.make_current()
4. ServoBuilder::default().preferences(p).opts(o).event_loop_waker(w).build()
5. (optional) servo.setup_logging()   // installs a global logger; do NOT if you have your own
6. WebViewBuilder::new(&servo, ctx.clone()).url(u).delegate(d).build()
7. loop { poll terminal; spin_event_loop(); if dirty { paint(); read_to_image(); draw } }
8. on exit: restore terminal; drop webview; drop servo; drop ctx
```

`setup_logging()` (`servo/servo.rs:1057-1068`) calls `log::set_boxed_logger` and will **panic** if a
logger is already installed (`.expect("Failed to set logger.")`). In a TUI you almost certainly want
your own file logger instead — skip `setup_logging()` and install `env_logger` writing to a file
before creating `Servo`, or Servo's `log::warn!`s will scribble over your terminal.


## 9. Proposed `servo_host.rs`

### 9.1 Cargo.toml additions

Servo does **not** re-export `dpi`, `euclid` or `url`, so we need them directly (versions from
`Cargo.lock`, chosen to unify with what servo already resolves):

```toml
[dependencies]
servo  = { version = "0.5.0", default-features = false, features = [/* see §5 */] }
dpi    = "0.1"       # PhysicalSize                      (lock: 0.1.2)
euclid = "0.22"      # Scale, Point2D, Size2D            (lock: 0.22.14)
url    = "2.5"       # Url
rustls = { version = "0.23", default-features = false, features = ["std", "tls12", "logging", "aws-lc-rs"] }
crossterm = "0.29"
```

Types we can take from the `servo` root instead of adding crates
(`servo/lib.rs:62-121`): `RgbaImage`, `RenderingContext`, `SoftwareRenderingContext`,
`Key`, `Code`, `KeyState`, `Location`, `Modifiers`, `NamedKey`, `DevicePoint`, `DeviceIntPoint`,
`DeviceIntRect`, `DeviceVector2D`, `Preferences`, `Opts`, `UserAgentPlatform`, and everything from
`embedder_traits::*` (`InputEvent`, `KeyboardEvent`, `MouseButtonEvent`, `MouseMoveEvent`,
`WheelEvent`, `Scroll`, `WebViewPoint`, `WebViewVector`, `EventLoopWaker`, `LoadStatus`, …).

### 9.2 `src/servo_host.rs`

```rust
//! Headless Servo host for sergho. Single-threaded; all methods must be called
//! from the thread that constructed `ServoHost`.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use dpi::PhysicalSize;
use euclid::Scale;
use servo::{
    Code, DeviceIntPoint, DeviceIntRect, DevicePoint, DeviceVector2D, EventLoopWaker, InputEvent,
    Key, KeyState, KeyboardEvent, LoadStatus, Location, Modifiers, MouseButton, MouseButtonAction,
    MouseButtonEvent, MouseMoveEvent, Preferences, RenderingContext, RgbaImage, Scroll, Servo,
    ServoBuilder, SoftwareRenderingContext, WebView, WebViewBuilder, WebViewDelegate, WebViewPoint,
    WebViewVector, WheelDelta, WheelEvent, WheelMode,
};
use url::Url;

/// Woken from Servo's worker threads; drained by the main loop. `Send + Sync` as required
/// by `EventLoopWaker` (embedder-traits/lib.rs:239).
#[derive(Clone)]
struct Waker(Arc<AtomicBool>);
impl EventLoopWaker for Waker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> { Box::new(self.clone()) }
    fn wake(&self) { self.0.store(true, Ordering::Release); }
}

/// The `WebViewDelegate`. Deliberately owns NO `Servo`/`WebView` strong handle,
/// so there is no `Rc` cycle (see §2.4).
#[derive(Default)]
struct Shared {
    dirty: Cell<bool>,
    crashed: Cell<bool>,
}
impl WebViewDelegate for Shared {
    // servo/webview_delegate.rs:952 — the one method we actually must implement.
    fn notify_new_frame_ready(&self, webview: WebView) {
        webview.paint();               // servo/webview.rs:755 (does make_current itself)
        self.dirty.set(true);
    }
    // servo/webview_delegate.rs:975
    fn notify_crashed(&self, _w: WebView, reason: String, _bt: Option<String>) {
        log::error!("servo pipeline crashed: {reason}");
        self.crashed.set(true);
    }
    // Everything else defaults. In particular we do NOT store `EmbedderControl`s
    // (servo/tests/common/mod.rs:141-144): letting them drop auto-answers the page.
}

/// Field order is the drop order: webview -> servo -> context. See §8.1.
pub struct ServoHost {
    webview: WebView,
    servo: Servo,
    context: Rc<SoftwareRenderingContext>,
    shared: Rc<Shared>,
    waker: Waker,
    frame: Option<RgbaImage>,
    cursor: DevicePoint,
}

impl ServoHost {
    pub fn new(url: &str, size: PhysicalSize<u32>) -> anyhow::Result<Self> {
        // Must happen before ServoBuilder::build(): Servo::new calls prewarm_tls
        // (servo/servo.rs:999).
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

        // paint-api/rendering_context.rs:296. Creating this mutates process env
        // (LIBGL_ALWAYS_SOFTWARE) — do it before spawning our own threads.
        let context = Rc::new(SoftwareRenderingContext::new(size)?);
        context.make_current()?;

        let mut prefs = Preferences::default();      // config/prefs.rs:608
        prefs.dom_webgpu_enabled = false;
        prefs.dom_webgl2_enabled = false;
        prefs.dom_webxr_enabled = false;
        prefs.media_glvideo_enabled = false;
        prefs.accessibility_enabled = true;          // needed for set_accessibility_active
        // prefs.user_agent = UserAgentPlatform::Desktop.to_user_agent_string();
        // http_proxy/https_proxy are already picked up from env (config/prefs.rs:612-620).

        let waker = Waker(Arc::new(AtomicBool::new(true)));
        let servo = ServoBuilder::default()          // servo/servo.rs:1425
            .preferences(prefs)
            .event_loop_waker(Box::new(waker.clone()))
            .build();
        // NOTE: no `servo.setup_logging()` — it calls log::set_boxed_logger and panics if a
        // logger is already installed (servo/servo.rs:1066). We install our own file logger.

        let shared = Rc::new(Shared::default());
        let webview = WebViewBuilder::new(&servo, context.clone())   // servo/webview.rs:1046
            .url(Url::parse(url)?)
            .hidpi_scale_factor(Scale::new(1.0))                     // terminal: always 1.0
            .delegate(shared.clone())
            .build();
        // No `webview.show()` needed: WebViewRenderer starts with `hidden: false`
        // (paint/webview_renderer.rs:157).

        Ok(Self { webview, servo, context, shared, waker,
                  frame: None, cursor: DevicePoint::zero() })
    }

    /// Non-blocking. Call once per iteration of the terminal loop (and after every
    /// `send_*`/`resize`/`load`). Returns true if `frame()` changed.
    pub fn pump(&mut self) -> bool {
        self.waker.0.store(false, Ordering::Release);
        self.servo.spin_event_loop();          // servo/servo.rs:1053; runs all delegates
        if !self.shared.dirty.replace(false) {
            return false;
        }
        // `notify_new_frame_ready` already called `webview.paint()`. read_to_image reads the
        // BACK buffer (paint-api/rendering_context.rs:43-45), so no `present()` is required.
        let rect = DeviceIntRect::from_origin_and_size(
            DeviceIntPoint::zero(),
            self.context.size2d().to_i32(),    // re-read: may have just been resized
        );
        if let Some(image) = self.context.read_to_image(rect) {   // RGBA8, top-down (:713-722)
            self.frame = Some(image);
            return true;
        }
        false
    }

    /// True if Servo asked to be spun since the last `pump()`; lets the loop use a long
    /// poll timeout while idle.
    pub fn wants_spin(&self) -> bool { self.waker.0.load(Ordering::Acquire) }
    pub fn crashed(&self) -> bool { self.shared.crashed.get() }
    pub fn frame(&self) -> Option<&RgbaImage> { self.frame.as_ref() }
    pub fn size(&self) -> PhysicalSize<u32> { self.context.size() }
    pub fn url(&self) -> Option<Url> { self.webview.url() }              // servo/webview.rs:318
    pub fn title(&self) -> Option<String> { self.webview.page_title() }  // :348
    pub fn load_status(&self) -> LoadStatus { self.webview.load_status() } // :304
    pub fn load(&self, url: Url) { self.webview.load(url); }             // :520
    pub fn reload(&self) { self.webview.reload(); }                      // :545
    pub fn go_back(&self) { if self.webview.can_go_back() { self.webview.go_back(1); } }

    /// `WebView::resize` also resizes the RenderingContext (paint/paint.rs:685); do not call
    /// `context.resize()` as well. Clamped to >=1x1 (servo/webview.rs:452-455).
    pub fn resize(&mut self, size: PhysicalSize<u32>) {
        self.webview.resize(size);      // servo/webview.rs:451
        self.frame = None;              // old buffer has the wrong dimensions
    }

    /// Page zoom re-lays-out (servo/webview.rs:661); clamped to [0.1, 10.0].
    pub fn set_page_zoom(&self, z: f32) { self.webview.set_page_zoom(z); }

    /// One logical key press: down then up. `key`/`code` per keyboard-types 0.8.3, where
    /// `Key` is `Character(String) | Named(NamedKey)` (keyboard-types/src/key.rs:13-19).
    pub fn send_key(&self, key: Key, code: Code, modifiers: Modifiers) {
        for state in [KeyState::Down, KeyState::Up] {
            // embedder-traits/input_events.rs:118 — avoids naming keyboard_types::KeyboardEvent.
            let event = KeyboardEvent::new_without_event(
                state,
                key.clone(),
                code,
                Location::Standard,
                modifiers,
                /* repeat */ false,
                /* is_composing */ false,
            );
            self.webview.notify_input_event(InputEvent::Keyboard(event));
        }
    }

    /// Map a printable char. Note we resolve a real `Code` — `Code::Unidentified` breaks
    /// pages that branch on `event.code` (see §3.5).
    pub fn send_char(&self, c: char) {
        let mods = if c.is_uppercase() { Modifiers::SHIFT } else { Modifiers::empty() };
        self.send_key(Key::Character(c.to_string()), code_for_char(c), mods);
    }

    /// `point` is in **device pixels relative to the webview's top-left**.
    /// Mirrors `click_at_point` (servo/tests/common/mod.rs:173-186).
    pub fn send_mouse(&mut self, x: f32, y: f32, button: Option<MouseButton>, down: bool) {
        let point: WebViewPoint = DevicePoint::new(x, y).into();
        if self.cursor != DevicePoint::new(x, y) {
            self.cursor = DevicePoint::new(x, y);
            self.webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(point)));
        }
        if let Some(button) = button {
            let action = if down { MouseButtonAction::Down } else { MouseButtonAction::Up };
            self.webview.notify_input_event(InputEvent::MouseButton(
                MouseButtonEvent::new(action, button, point),
            ));
        }
    }

    /// Scroll the page by `rows` terminal rows. Send ONLY the wheel event: servo keeps it
    /// pending and synthesizes the scroll itself once script has had its say
    /// (paint/webview_renderer.rs:425-428 and :1142-1149). Sending a scroll event too would
    /// double-scroll and defeat `preventDefault()`.
    ///
    /// Sign: WheelDelta.y positive reveals content ABOVE, so scrolling down is negative.
    /// WheelMode is ignored by the scroll synthesis, so pre-multiply to pixels ourselves.
    pub fn scroll_by_rows(&self, rows: f32) {
        const LINE_HEIGHT: f64 = 76.0;   // servoshell's constant; winit_minimal.rs:137
        self.webview.notify_input_event(InputEvent::Wheel(WheelEvent::new(
            WheelDelta {
                x: 0.0,
                y: -(rows as f64) * LINE_HEIGHT,
                z: 0.0,
                mode: WheelMode::DeltaPixel,
            },
            WebViewPoint::Device(self.cursor),
        )));
    }

    /// Programmatic scroll with no wheel gesture: `gg` / `G` / anchor jumps.
    /// `notify_scroll_event` at servo/webview.rs:606; `Scroll::{Delta, Start, End}` at
    /// embedder-traits/lib.rs:173-181. The point is hit-tested to pick WHICH scrollable
    /// area moves, so pass the cursor, not always zero.
    pub fn scroll_to(&self, scroll: Scroll) {
        self.webview.notify_scroll_event(scroll, WebViewPoint::Device(self.cursor));
    }
    pub fn scroll_to_top(&self)    { self.scroll_to(Scroll::Start); }
    pub fn scroll_to_bottom(&self) { self.scroll_to(Scroll::End); }
    pub fn scroll_delta_px(&self, dx: f32, dy: f32) {
        self.scroll_to(Scroll::Delta(WebViewVector::Device(DeviceVector2D::new(dx, dy))));
    }
}
```

### 9.3 Main loop shape

```rust
let mut host = ServoHost::new("https://example.com", PhysicalSize::new(1200, 800))?;
loop {
    // Block on terminal input, but never longer than one frame, so Servo still gets spun.
    if crossterm::event::poll(Duration::from_millis(8))? {
        match crossterm::event::read()? {
            Event::Key(k)              => { translate_and_send(&host, k); }
            Event::Resize(cols, rows)  => { host.resize(cells_to_px(cols, rows)); }
            Event::Mouse(m)            => { /* host.send_mouse(..) / host.scroll_by_rows(..) */ }
            _ => {}
        }
    }
    if host.pump() {                  // true => new RGBA frame
        renderer.draw(host.frame().unwrap());
    }
    if host.crashed() { break; }
}
// §8.1: restore the terminal BEFORE dropping the host — Drop for ServoInner blocks.
terminal::restore()?;
drop(host);
```

`pump()` is cheap when there is nothing to do (all `try_recv`), so an unconditional call per
iteration is correct. If idle CPU matters, gate the poll timeout on
`host.wants_spin() || webview.animating()`.


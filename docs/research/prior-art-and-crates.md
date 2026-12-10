# Sergho: Prior Art & Crate Survey

Research date: 2026-09-03. All version numbers and dates below were current as of this date; re-check before pinning `Cargo.toml` if this report is read later.

## TL;DR

- **Nobody has shipped a Servo-in-a-terminal browser.** The closest thing that exists — [awrit](https://github.com/chase/awrit) (Chromium + Kitty graphics protocol, with mouse/keyboard) — was **archived April 25, 2026** by its author for lack of maintenance time. [casty](https://github.com/sanohiro/casty) (Chrome DevTools Protocol screencast → Kitty graphics) is a small, newer, still-experimental Node.js project. Sergho embedding Servo specifically via Kitty graphics would be a first.
- **Servo just became embeddable as a library.** The `servo` crate hit crates.io as v0.1.0 on **2026-04-13** (current max version **0.5.0**), with a clean `ServoBuilder → Servo + RenderingContext → WebViewBuilder → WebView` API, pure-software (no-GPU) rendering, and `RenderingContext::read_to_image()` / `WebView::take_screenshot()` for pixel readback — exactly the framebuffer path sergho needs. [servo.org blog](https://servo.org/blog/2026/04/13/servo-0.1.0-release/), [Simon Willison's writeup + servo-shot demo](https://simonwillison.net/2026/Apr/13/servo-crate-exploration/).
- **Servo's accesskit pipeline is real but immature.** [PR #41924](https://github.com/servo/servo/pull/41924) (merged 2026-01-16) plumbs AccessKit-format accessibility tree updates from layout to *any* embedder, not just servoshell. [PR #42338](https://github.com/servo/servo/pull/42338) (merged 2026-04-14) builds the actual tree (RootWebArea/GenericContainer/TextRun nodes) but **the tree only rebuilds on activation/navigation — it is not yet responsive to live DOM mutations.** Sergho's accesskit-based reader mode should plan around stale-tree-on-dynamic-page-updates as a known gap, not a bug in sergho's own code.
- **Verso (Servo-based browser/webview project) is archived** (2025-10-08) — Servo's release cadence outpaced the maintainers' capacity. Don't build on it; go straight to `libservo`.
- **Carbonyl** (Chromium-in-terminal) is the best rendering-technique reference: it renders true 24-bit color using Unicode block glyphs — originally half-blocks (▄, 2 sub-pixels/cell), now **"quadrant binarization"** (▄▖▗▝▘▞▐▌▚, 4 sub-pixels/cell) as of v0.0.3. It deliberately avoids the Kitty graphics protocol entirely, favoring glyph tricks that work in any true-color terminal. Its maintenance has slowed (a "community fork" issue was opened) but it's not archived.
- **Browsh** (headless Firefox via WebExtension + Go) is effectively dormant — one maintainer, stable release 1.8.3 is from January 2024. Text-mode DOM-to-terminal-text prior art is more useful there than its ANSI-graphics mode.
- **Chafa's core algorithm has no mature pure-Rust reimplementation.** The `chafa` crate on crates.io (v0.1.1) is a thin FFI wrapper needing system `libchafa`, not something you can vendor into a single static binary cleanly. `ratatui-image`'s built-in halfblocks fallback is a simpler fixed 4:8-pixel-ratio averaging scheme, not chafa-style symbol-coverage matching. For a cell-based fallback renderer, sergho likely needs to hand-roll (or FFI-bind and vendor) glyph fitting — no drop-in exists.
- **`ratatui-image` (v11.0.7, released today) is the right image widget**: supports Sixel/Kitty/iTerm2/halfblocks with auto-detection and fallback, but its `StatefulImage` re-encodes on resize/change and its docs explicitly say to offload encode to a worker thread for anything approaching 10-30fps — plan for a `ThreadProtocol`-style background encode loop from day one.
- **`ratatui` (0.30.2) + `crossterm` (0.29.0)** both support what sergho needs: crossterm has `BeginSynchronizedUpdate`/`EndSynchronizedUpdate` (mode 2026), full Kitty keyboard protocol enhancement flags including key-release events, bracketed paste, and focus events — but **no pixel-position (mode 1016) mouse support**, and its `window_size()` pixel fields are unreliable on Unix ("unused" per the underlying ioctl) and unimplemented on Windows. Ratatui's diff renderer can be made to coexist with raw escape sequences (crossterm/termion backends pass raw bytes through buffer cells untouched; termwiz does not), and `Terminal::insert_before` was specifically patched (PR #1341) to stop flickering when used for exactly this kind of side-channel drawing.
- **No dedicated crate reliably gives pixel-geometry from XTWINOPS** — `terminal-size`/`termsize`/`terminfo`/`termini` are all cell-only; `crossterm::terminal::window_size()` is the closest thing but is unreliable for pixels on Linux terminals including Ghostty/Kitty. Expect to hand-roll an XTWINOPS (`CSI 14 t`) query with a raw read, or use `termina` (a newer, lower-level crossterm/termwiz hybrid) if it exposes it — unconfirmed, needs a spike.
- **No `libsqlite3-sys`/Servo links conflict — verified directly against sergho's own `Cargo.lock` and the cached crate manifests.** Servo *does* pull in SQLite: `servo-storage 0.5.0`'s own `Cargo.toml` depends directly on `rusqlite = { version = "0.38", features = ["bundled"] }` (matching Servo's workspace-root pin). This resolves in sergho's actual lockfile to `rusqlite 0.38.0` → `libsqlite3-sys 0.36.0` (a single unified instance, satisfying the `links = "sqlite3"` one-native-lib-per-graph rule), already compiled with the `bundled` feature (statically vendored SQLite C source) thanks to `servo-storage`'s own feature request. Diesel's bound on `libsqlite3-sys`, read from its `Cargo.toml`, is `>=0.17.2, <0.39.0` — **0.36.0 falls inside that range**, so `diesel = { version = "2.3", features = ["sqlite"] }` needs *no separate `libsqlite3-sys` line at all*: it transparently reuses the same statically-bundled SQLite Servo already pulled in, with zero version bump. The one real (if distant) fragility: a future Servo `rusqlite` bump whose `libsqlite3-sys` requirement moves outside diesel's `<0.39.0` ceiling before diesel's ceiling is raised to match — mitigate with a `cargo tree -i libsqlite3-sys` CI check, not a defensive version pin.
- **Diesel is defensible but not free.** `diesel` 2.3.12 + `diesel_migrations` 2.3.2, riding on the `libsqlite3-sys` **0.36.0** that Servo's own `servo-storage → rusqlite 0.38.0` dependency already resolves to and bundles (see §3 — no separate version needed), gives a genuinely static binary with compile-time-checked queries and `embed_migrations!` for zero-runtime-file migrations. The honest tradeoff: it's the heaviest proc-macro/compile-time cost of the three options surveyed; `rusqlite` + `refinery` is materially lighter for an app with only history+settings tables and no complex joins. Recommend keeping diesel (matches the README; verified no conflict against the project's actual `Cargo.lock`) but noting the compile-time cost as a real, not hypothetical, tradeoff.
- **Ghostty supports Kitty graphics, Kitty keyboard protocol, and synchronized-output mode 2026** — the target terminal is capable of everything sergho's rendering plan needs — but community reports say Ghostty's Kitty graphics implementation **doesn't support animation frames**, which is irrelevant for a single-buffer browser framebuffer but worth knowing if any UI chrome wants animated glyphs.
- **Servo needs fontconfig + real font files on Linux**, same as any Chromium/Firefox-class engine; a from-scratch minimal container with zero fonts installed will render tofu/blank boxes for the pixel path (this only matters if sergho ever ships the raw Kitty-graphics pixel view — the accesskit/reader-mode text path doesn't need Servo's font rasterizer at all).

---

## 1. Prior art

### carbonyl (fathyb/carbonyl)

**Architecture.** Chromium's headless shell (C++, upstream, unmodified aside from patches) does the actual page rendering; a Rust core drives it and talks to the terminal. Per the author's own writeup ([fathy.fr/carbonyl](https://fathy.fr/carbonyl)) and the [GitHub repo](https://github.com/fathyb/carbonyl): instead of round-tripping through Chromium's normal compositor → GPU → `CapturePaintPreview` screenshot path (slow), carbonyl implements a custom `HostDisplayClient` and `SoftwareOutputDevice` inside the Chromium process that write frames directly into shared memory, with the browser process notified via lightweight IPC. Threaded compositing is explicitly disabled (`--disable-threaded-scrolling`, `--disable-threaded-animation`) so bitmap updates and text data (pulled via `GetPaintRecord()` off a privately-cast `blink::WebViewImpl`) stay in sync.

**Rendering to terminal cells.** True 24-bit color, no Kitty graphics protocol at all. The original technique renders each cell as a lower half-block glyph `▄` (U+2584) with the background color set from the top logical pixel and the foreground from the bottom, doubling vertical resolution for free (a 1:2 cell aspect ratio maps naturally to two stacked square sub-pixels). As of **v0.0.3** ([changelog](https://github.com/fathyb/carbonyl/blob/main/changelog.md), [discussion #130](https://github.com/fathyb/carbonyl/discussions/130)) this was upgraded to **"quadrant binarization"**: 4 pixels are binarized into a foreground color, background color, and one of the Unicode quadrant-block glyphs (▄▖▗▝▘▞▐▌▚), giving 4 visible sub-pixels per cell. True-color support is detected at runtime by sending a DCS query and checking the terminal's response; if unavailable it falls back to a 256-color palette via `16 + r*36 + g*6 + b` style quantization with dedicated grayscale detection.

**DPI/aspect ratio.** Handled entirely by the sub-pixel glyph trick above rather than any DPI negotiation — carbonyl assumes a fixed device-scale-factor override (the author mentions forcing device scale factor to **1/7** as a "LoDPI" optimization, rendering ~49x faster by shrinking the virtual viewport before rasterizing rather than downscaling a full-res frame afterward).

**Input.** Standard xterm/SGR mouse reporting (`\x1b[<btn;x;yM`/`m`) is parsed and re-injected into Chromium's input pipeline via `TaskRunner` message posting to the renderer process; keyboard input goes through a custom escape-sequence parser mapping arrow keys and friends to Chromium's native virtual key codes. No Kitty keyboard protocol usage found.

**Performance tricks.** Shared-memory frame handoff instead of screenshot RPCs; forced low device-scale-factor; disabled threaded compositing to avoid text/bitmap desync; true-color capability probing done once at startup.

**Maintenance status.** Not archived, BSD-3-Clause, ~19.5k stars / 579 forks, 88 commits on main, 81 open issues as of this survey. Activity has clearly slowed — a "Community fork of carbonyl" issue (#210) was opened citing low recent activity, and issues from March–April 2026 remain open. Treat as maintained-but-slow, not actively developed.

**Lessons for sergho.**
- *Steal*: the shared-memory/direct-framebuffer-write pattern (avoid screenshot-RPC round trips) maps directly onto Servo's `RenderingContext::read_to_image()` — pull frames the same cheap way.
- *Steal*: quadrant-glyph sub-pixel rendering is the right default for the cell-fallback renderer when no Kitty graphics support is detected — better fidelity than half-blocks, still just ANSI true-color, no protocol negotiation needed.
- *Steal*: disable/avoid anything analogous to threaded compositing tearing text and bitmap updates apart, if Servo has an equivalent knob.
- *Avoid*: carbonyl never adopted Kitty graphics protocol even though it targets Kitty/Alacritty as best-performing terminals — sergho explicitly wants Kitty graphics as the primary path (real pixels, not sub-pixel glyph tricks) with the glyph approach only as fallback, which is the *inverse* priority from carbonyl. Don't assume carbonyl's input-mapping code is reusable; it's tightly coupled to Chromium's specific renderer IPC, not a general pattern.

Sources: [github.com/fathyb/carbonyl](https://github.com/fathyb/carbonyl), [fathy.fr/carbonyl](https://fathy.fr/carbonyl), [changelog.md](https://github.com/fathyb/carbonyl/blob/main/changelog.md), [discussion #130](https://github.com/fathyb/carbonyl/discussions/130), [issue #210](https://github.com/fathyb/carbonyl/issues/210).

### browsh (browsh-org/browsh)

**Architecture.** Headless Firefox running a WebExtension, talking over a websocket to a Go program (`interfacer`) that owns the terminal rendering and (in its browser-client mode) a web frontend too. Historically relied on tmux for terminal mouse-event passthrough since Firefox's WebExtension APIs don't get raw terminal mouse coordinates directly.

**Rendering.** Produces "a purely text-based version of web pages" — the README frames it as fundamentally a text-based renderer rather than a pixel-art tool, though it also has an ANSI-graphics capable mode for image content; primary source didn't yield a crisp technical split between "DOM/CSS box layout reflowed as text" vs "screenshot downsampled to ANSI art" — worth spiking against the actual source (`webext/` and `interfacer/` directories) if browsh's text layout algorithm specifically is going to be mined for sergho's reader mode.

**Input.** "Most keys and mouse gestures should work as you'd expect on a desktop browser" per the README; historically needed tmux for scroll/mouse passthrough in a raw terminal (pre-dating crossterm-style native mouse protocols becoming ubiquitous).

**Maintenance status.** Effectively dormant: one funded maintainer, stable release **1.8.3 dates to January 29, 2024**, and the latest GitHub release artifact is a Firefox extension bundle rather than a refreshed native CLI binary. Treat as a design reference only, not a dependency or fork base.

**Lessons for sergho.** *Steal*: the core idea of using a real engine's *layout* output (not pixels) to drive a reflowable terminal text view is exactly what sergho's accesskit-tree-to-ratatui reader mode should do — browsh validates the approach is viable UX, even if its specific implementation (Go, WebExtension messaging) isn't reusable. *Avoid*: don't lean on tmux as an input-passthrough crutch; crossterm's native mouse/keyboard/Kitty-keyboard support (see §2) makes that unnecessary in 2026.

Sources: [github.com/browsh-org/browsh](https://github.com/browsh-org/browsh), [browsh-org/browsh README](https://github.com/browsh-org/browsh/blob/master/README.md), [brow.sh](https://www.brow.sh/).

### Text-mode browsers (brief)

- **chawan** — a from-scratch browser engine written in Nim (own CSS layout engine, QuickJS for JS), hosted primarily on [SourceHut](https://git.sr.ht/~bptato/chawan/) with GitHub mirrors (e.g. [sourcehut-mirrors/chawan](https://github.com/sourcehut-mirrors/chawan)). Supports inline images in-terminal and CSS layout reflowed to terminal cells. Actively developed (Nim 2.0+ required, docs reference Nim 2.2.10). The closest existing project to "reflow a real layout tree into terminal cells" outside of browsh — worth reading its layout/render code for the reader-mode renderer, even though sergho gets its tree from accesskit rather than writing a layout engine.
- **w3m** — stable 0.5.6 (2026-01-23); listed "unmaintained" in most comparisons but a community fork keeps shipping releases. Renders inline images via terminal-specific hacks (historically via its own image protocol on certain terminals). One sentence: DOM→text with ad hoc image extensions, still around, low-velocity.
- **lynx** — stable 2.9.3 (2026-05-27), the oldest continuously maintained text browser (since 1992), text-only, no image support. Confirms the format is durable but offers little rendering-technique novelty for sergho.
- **elinks** — stable 0.19.1 (2026-02-07) under a fork revived December 2020 after the original went unmaintained; text/forms-focused, no meaningful in-terminal image story.

Sources: [Wikipedia: W3m](https://en.wikipedia.org/wiki/W3m), [Wikipedia: Lynx](https://en.wikipedia.org/wiki/Lynx_(web_browser)), [Wikipedia: ELinks](https://en.wikipedia.org/wiki/ELinks), [chawan.net](https://chawan.net/), [git.sr.ht/~bptato/chawan](https://git.sr.ht/~bptato/chawan/).

### Servo in a terminal / Servo headless

**servoshell.** The official demo embedder in `servo/servo`, built on winit + egui. Supports `--headless`, which produces no window at all — appropriate for screenshot/CI use but not a foundation for a custom TUI frontend; servoshell is a reference embedder, not a library sergho should depend on directly.

**The new `servo` crate (libservo).** As of **2026-04-13**, Servo publishes an embeddable library to crates.io ([announcement](https://servo.org/blog/2026/04/13/servo-0.1.0-release/)) — first release v0.1.0, **current max version 0.5.0** ([crates.io/crates/servo](https://crates.io/crates/servo)). API shape, per Simon Willison's exploration ([simonwillison.net/2026/Apr/13/servo-crate-exploration](https://simonwillison.net/2026/Apr/13/servo-crate-exploration/)) and the in-repo docs ([doc.servo.org/servo/struct.WebView.html](https://doc.servo.org/servo/struct.WebView.html)):

```
ServoBuilder → (Servo, RenderingContext) → WebViewBuilder → WebView
```
with a `WebViewDelegate` trait receiving load/paint/navigation callbacks and `Servo::spin_event_loop()` driving the pipeline forward. Pixel readback is first-class: `RenderingContext::read_to_image(rect: Box2D<i32, DevicePixel>) -> Option<ImageBuffer<Rgba<u8>, Vec<u8>>>` and the newer, higher-level `WebView::take_screenshot()` ([PR #39583](https://github.com/servo/servo/pull/39583)) which is async and waits for fonts/images/render-blocking stylesheets before capturing — this is very likely the right primitive for sergho's per-frame framebuffer pull. Servo's software rendering path is explicitly built to run **without a GPU**, which is exactly the deployment target for a headless terminal browser.

**servo-shot — this already exists.** Simon Willison had Claude Code build exactly the "does anyone screenshot via Servo" tool the brief asked about: [`simonw/research/tree/main/servo-crate-exploration/servo-shot`](https://github.com/simonw/research/tree/main/servo-crate-exploration/servo-shot) — a small Rust CLI that renders a URL or local HTML file to PNG using Servo 0.1.0's `SoftwareRenderingContext` + `WebView`, builds on stable Rust 1.94. It's a proof-of-concept/demo, not a maintained library, but it's a working reference for the minimal amount of code needed to get Servo producing an RGBA buffer headlessly.

**Verso.** [versotile-org/verso](https://github.com/versotile-org/verso) (mirrored from GitLab) built a multi-webview browser on top of Servo, communicating via Servo's `EmbedderMsg`/`EmbedderEvent` channels, explicitly to explore what Servo needed to become embeddable — the same problem the new `servo` crate has now solved more directly. **Archived 2025-10-08**; maintainers cited being unable to keep pace with Servo's rate of internal API change given limited funding/manpower. Not a foundation to build on; superseded by libservo itself.

**Has anyone built a Kitty-graphics browser?** Yes, twice, neither with Servo:
- **[awrit](https://github.com/chase/awrit)** (chase/awrit) — "a full graphical web browser for Kitty terminal with mouse and keyboard support," actual Chromium rendered via the Kitty graphics protocol, ~1,369 stars. Repo structure shows a JS/TS frontend plus a Rust native component (`awrit-native-rs`); the exact embedding mechanism (CEF vs. another Chromium embedding API) isn't confirmed by the README and would need a source read to pin down. **Archived by the owner on 2026-04-25** with an explicit note: *"I no longer have time to maintain my hobby projects and with the rising number of security issues, I would advise you to look at a more actively maintained fork."* The maintainer points at [manaflow-ai/cmux](https://github.com/manaflow-ai/cmux) as a macOS-only alternative.
- **[casty](https://github.com/sanohiro/casty)** (sanohiro/casty) — drives real Chrome over the DevTools Protocol, using a hybrid capture strategy ("low-res Screencast triggers change detection, then `Page.captureScreenshot` grabs hi-res frames"), transmitted via Kitty graphics with adaptive JPEG-during-motion/PNG-when-settled encoding and file-vs-inline transfer mode chosen by terminal-capability detection. Full mouse/keyboard/scroll input, Vimium-style hint mode for link selection. Node.js, ~1,200 LOC, 66 commits, 38 stars — small and experimental but a genuinely useful reference for the "detect terminal capability → choose encode strategy → choose transfer mode" decision tree sergho will also need.

**Bottom line:** nothing combines Servo + Kitty graphics protocol today. Sergho would be the first.

**Servo's accessibility/accesskit pipeline.** Two relevant, recent, merged PRs:
- [servo/servo#41924](https://github.com/servo/servo/pull/41924) (merged **2026-01-16**) — adds the plumbing (`layout → script thread → libservo → embedder`) to deliver AccessKit-format accessibility tree updates to *any* embedder, not just servoshell's windowing code. This generalizes what [servo/servo#37519](https://github.com/servo/servo/pull/37519) (merged 2025-06-25) had earlier wired up only for servoshell's own UI chrome screen-reader support.
- [servo/servo#42338](https://github.com/servo/servo/pull/42338) (merged **2026-04-14**) — adds the actual `accessibility_tree` module building a real tree for web content: `RootWebArea` → per-DOM-element `GenericContainer` nodes → `TextRun` leaves, with an epoch system to sequence updates against navigation. **Explicitly noted limitation: "it's not responsive to changes in the page"** — the tree is rebuilt from scratch on accessibility activation and on navigation, not incrementally on DOM mutation.

**Risk to flag for sergho's design:** the whole "get an accesskit tree per frame" premise is *plausible and wired up as of April 2026*, but is young (5 months old at time of writing) and known to lag live page mutations. A reader-mode view driven purely off this tree may go stale during client-side-rendered/dynamic pages until Servo's incremental-update work lands; sergho should probably poll/rebuild on a timer or on `WebView::take_screenshot()`-adjacent paint events rather than assuming push-based freshness, at least for the first milestone.

### Image-to-terminal-glyph tools (chafa, timg, viu, icat)

**chafa** (the C library/CLI, [hpjansson.org/chafa](https://hpjansson.org/chafa/)). Symbol selection works by matching image tiles against a `ChafaSymbolMap` — each candidate Unicode glyph is pre-rasterized (via FreeType, from any TTF/OTF/PCF font) into a monochrome coverage bitmap (opaque-white-on-transparent-black), optionally upgraded to a 16×16 grayscale coverage pixmap "at high work factors to maximize quality" per [the reference docs](https://hpjansson.org/chafa/ref/chafa-ChafaSymbolMap.html); the best-matching symbol for each cell is chosen by coverage similarity, with configurable symbol ranges (block elements, quadrants, sextants, braille, "legacy computing" block, ASCII, etc.) and per-cell fg/bg color chosen from the source pixels under that symbol's ink/no-ink mask. Runs from block/half-block quality up through Sixel/Kitty/iTerm2 true pixel output when the terminal supports it — chafa itself *does* speak Kitty graphics protocol directly for terminals that support it, falling back to symbol art otherwise, decided via terminal auto-detection.

**timg / viu** — both are thin, terminal-detecting wrappers around the same idea: prefer a native graphics protocol (Sixel/Kitty/iTerm2) when detected, else fall back to Unicode block glyphs with per-cell average-color fg/bg. `viuer` ([crates.io/viuer](https://crates.io/crates/viuer), backing the `viu` CLI at [atanunq/viu](https://github.com/atanunq/viu)) defaults to lower half-blocks (▄) and upgrades to Kitty/iTerm2 automatically if detected, with Sixel behind a feature flag (`sixel`/`icy_sixel`).

**kitty icat** (`kitten icat` / `kitty +kitten icat`) is a first-party Kitty graphics protocol client — pure pixel transmission, no glyph-fitting logic at all, since it only runs where the protocol is guaranteed available.

**Is there a reusable Rust chafa-style glyph-fitting crate?** No mature one. Findings:
- [`chafa` on crates.io](https://crates.io/crates/chafa) — v0.1.1, "Safe wrapper around chafa," a small (124-line) FFI binding requiring the **system** `libchafa` — not vendorable into a single static binary without a much larger C-toolchain vendoring effort, and not what sergho wants.
- [`chafa-rust`](https://github.com/wong-justin/chafa-rust) — another FFI-binding project, same caveat.
- `ratatui-image`'s halfblocks fallback is a simpler, fixed **4:8 pixel-ratio averaging** into half-block glyphs — not chafa's coverage-matching algorithm, no symbol-set selection, no sextant/braille/legacy-computing-symbol support.
- `termfoto` ([crates.io](https://crates.io/crates/termfoto), GitHub: raconworks/termfoto) is described as "chafa-rendered" but appears to shell out to or bind the real chafa rather than reimplementing it.
- A "pure-Rust port of chafa's symbol-rendering core" was found referenced via lib.rs search snippets (keywords: `graphics-rendering`, `symbols`, `chafa`, `port`, `unicode`, `cell-grid`) but the exact crate name could not be confirmed through a working primary-source page during this pass (lib.rs returned a 503 on the category page); worth a direct crates.io keyword search (`cargo search` or the crates.io UI) for `keyword:chafa` and `keyword:cell-grid` before concluding nothing exists.

**Recommendation:** budget for hand-rolling the fallback renderer's glyph selection (start with half-block/quadrant, matching carbonyl's approach, which needs no font-glyph-coverage database at all — just 2×2 or 2×1 pixel-block averaging into a fixed small glyph set) rather than waiting on or vendoring a chafa port. True chafa-style broad Unicode symbol-set matching (sextants, braille, legacy computing symbols) is a nice-to-have upgrade path, not a v1 requirement.

Sources: [hpjansson.org/chafa](https://hpjansson.org/chafa/), [ChafaSymbolMap reference](https://hpjansson.org/chafa/ref/chafa-ChafaSymbolMap.html), [crates.io/crates/chafa](https://crates.io/crates/chafa), [crates.io/crates/viuer](https://crates.io/crates/viuer), [github.com/atanunq/viu](https://github.com/atanunq/viu), [crates.io/crates/termfoto](https://crates.io/crates/termfoto).

---

## 2. Rust TUI stack (versions as of 2026-09-03)

### ratatui
- **Latest: 0.30.2**, most recent version published **2026-06-19**. [crates.io/crates/ratatui](https://crates.io/crates/ratatui) · [ratatui.rs](https://ratatui.rs)
- Backends: crossterm is the default/first-party recommendation; termion and termwiz are supported alternative feature flags; **termina** (see below) is being adopted by at least one major TUI app (Helix) as a further alternative ([helix-editor/helix#13307](https://github.com/ratatui/ratatui)).
- No first-party image/graphics-protocol support inside ratatui core — that's entirely delegated to the separate `ratatui-image` crate.
- **Reserving a region for raw escape sequences:** confirmed viable. Per [ratatui.rs rendering internals](https://ratatui.rs/concepts/rendering/under-the-hood/) and a ratatui GitHub discussion, "it is possible to write any escape sequence into a buffer cell, and crossterm and termion will flush them to the terminal" — the diff renderer treats the escape bytes as opaque cell content and won't clobber them as long as you re-write the same cell content on every frame (the diff only skips *unchanged* cells; if your image-carrying cell's content is stable between frames, it's simply never touched). **termwiz backend explicitly escapes the escape character and breaks this trick** — do not use the termwiz backend if hand-rolling raw Kitty graphics sequences this way.
- `Terminal::insert_before` is the more robust/purpose-built mechanism for opening a fixed region above the normal viewport for out-of-band content; it was patched specifically to use terminal scrolling regions and stop flickering when used this way ([PR #1341](https://github.com/ratatui/ratatui/pull/1341)) — this is effectively the maintainers acknowledging and hardening exactly sergho's use case (image/side-channel content inserted alongside diffed widget content).
- `Frame::set_cursor` exists as the cursor-position API (current ratatui API surface — exact signature should be re-checked against 0.30.2 docs at implementation time, as ratatui has renamed this method across versions).
- **Synchronized output (mode 2026):** not implemented in ratatui itself, but its crossterm backend can call crossterm's `BeginSynchronizedUpdate`/`EndSynchronizedUpdate` directly around a render pass to prevent tearing — this needs to be wired manually in sergho's render loop, not something ratatui does automatically.

### crossterm
- **Latest: 0.29.0**, published **2025-04-05**. [crates.io/crates/crossterm](https://crates.io/crates/crossterm)
- Kitty keyboard protocol: full `KeyboardEnhancementFlags` support — `DISAMBIGUATE_ESCAPE_CODES`, `REPORT_EVENT_TYPES` (enables `KeyEventKind::Repeat`/`::Release`, i.e. **key release is supported**), `REPORT_ALTERNATE_KEYS`, `REPORT_ALL_KEYS_AS_ESCAPE_CODES` (required to get repeat/release for plain-text keys). `supports_keyboard_enhancement()` exists and queries the terminal to check support before you enable flags.
- Mouse: SGR mode (1006) supported via `EnableMouseCapture`/`MouseEvent`/`MouseEventKind`. **No pixel-position mode 1016 support found** in the docs — treat as unsupported; if sub-cell mouse precision is ever needed, expect to hand-roll the 1016 escape sequence parsing yourself on top of crossterm's raw-mode plumbing.
- Bracketed paste: `EnableBracketedPaste`/`DisableBracketedPaste`. Focus events: `EnableFocusChange`/`DisableFocusChange`.
- `window_size()` returns a `WindowSize { columns, rows, width, height }` but **pixel `width`/`height` are unreliable**: the docs note they "may not be reliably implemented or default to 0," citing the underlying Unix `ioctl` documenting the pixel fields as "unused," and stating they're simply "not implemented" on Windows. **This is the single biggest open risk for the Kitty-graphics rendering path** — sergho cannot rely on crossterm alone to learn cell-size-in-pixels; plan to send a raw XTWINOPS `CSI 14 t` (or `CSI 16 t` for cell pixel size) query and parse the reply directly, bypassing crossterm's abstraction for this one query. **Synchronized output**: crossterm has `BeginSynchronizedUpdate`/`EndSynchronizedUpdate` structs in `crossterm::terminal` implementing mode 2026 directly — confirmed present in current docs.

### ratatui-image
- **Latest: 11.0.7**, published **2026-09-03** (today). [crates.io/crates/ratatui-image](https://crates.io/crates/ratatui-image) · [github.com/ratatui/ratatui-image](https://github.com/ratatui/ratatui-image) (now under the official `ratatui` GitHub org, not a third-party fork — a good maintenance signal)
- Protocols: Sixel, Kitty, iTerm2, unicode-halfblocks, with automatic terminal-capability querying and fallback to halfblocks when nothing better is available.
- **Kitty Unicode placeholders (virtual placement):** not confirmed as supported by ratatui-image itself — its compatibility notes call out that *Ghostty* implements Kitty graphics "with unicode placeholders" as a terminal-side feature, but nothing in the accessible docs states ratatui-image emits placeholder-based placement rather than absolute-position placement. Needs a source read (`src/protocol/kitty.rs` or similar) before assuming placeholder support.
- **Caching/retransmission:** the stateless `Image` widget encodes once at construction ("cheap" to render repeatedly afterward); the stateful `StatefulImage` widget **re-encodes at render time whenever its area changes** (resize-driven, not per-frame-driven) — so a static image redrawn every frame at a fixed size is *not* re-encoded, but a video-like changing-content stream would need the caller to swap in new image data and pay the encode cost every time regardless of which widget is used.
- **Suitability for 10-30fps:** the docs are explicit that resize/encode is a *blocking* operation on the calling thread and recommend offloading to a worker thread (`ThreadProtocol`, with `examples/thread.rs` and `examples/tokio.rs` in the repo) for responsive UIs. Read this as: **ratatui-image is workable for sergho's frame-rate target, but only with a background encode thread from day one** — treating it as render-thread-safe at 10-30fps out of the box will stutter.

### Other terminal-graphics crates
| Crate | What it is | Notes |
|---|---|---|
| [`viuer`](https://crates.io/crates/viuer) | Standalone terminal-image display lib (backs the `viu` CLI) | Kitty/iTerm2 auto-detected + used by default, Sixel behind a feature flag, halfblocks fallback. Simpler API surface than ratatui-image but not a ratatui widget — would need manual integration into the render loop rather than composing as a `Widget`. |
| `termwiz` image support | wezterm's terminal library includes some image-protocol support | Not deeply investigated this pass; termwiz backend is explicitly incompatible with the "raw escape sequence in a buffer cell" trick ratatui relies on for out-of-band content, which argues against using the termwiz backend regardless of its image feature. |
| [`icy_sixel`](https://crates.io/crates/icy_sixel) | 100%-Rust Sixel encoder/decoder (mkrueger/icy_sixel) | Wu's-algorithm + Floyd-Steinberg quantization, SIMD decoder, no C deps. Good building block if Sixel ever becomes a target protocol (Ghostty/Kitty prioritize Kitty graphics over Sixel, so likely low priority for sergho). |
| [`tui-term`](https://crates.io/crates/tui-term) | Pseudoterminal widget for ratatui | Unrelated to image rendering — renders a running PTY's VT output as a ratatui widget. Explicitly "active development / work in progress." Not relevant to sergho's browser-framebuffer path, noted only because it was in scope of this survey. |

### Terminal capability / pixel-geometry detection
- **`terminal-size`** and **`termsize`** — confirmed cell-only (rows/cols), no pixel geometry, as expected.
- **`terminfo`** — depends on a terminfo database being present; capability querying, not live pixel geometry.
- **`termini`** (note: distinct from `termina`) — "minimal terminfo library," v1.0.0, last meaningfully active roughly 3 years ago per download-recency signals; static terminfo-database reading, not a live XTWINOPS query tool.
- **`termina`** — a newer (crossterm/termwiz hybrid) lower-level terminal library explicitly designed to expose raw escape codes/VT extensions (Kitty keyboard protocol, Contour dark/light-mode detection, etc.) rather than crossterm's more opinionated abstraction; being adopted by Helix as a crossterm alternative. Whether it exposes XTWINOPS pixel-geometry queries directly wasn't confirmed this pass — worth a docs.rs read before deciding between "hand-roll the XTWINOPS query over crossterm's raw-mode read" vs. "switch the whole backend to termina."
- **`xterm-query`** — exists specifically "for querying your terminal" (DCS/OSC/CSI query-response round trips); this is the most promising building block for a hand-rolled XTWINOPS pixel-size query regardless of which main backend (crossterm/termina) sergho picks. Needs a closer read of its exact query support before committing.
- **Bottom line:** plan on writing a small, explicit `CSI 14 t` / `CSI 16 t` query-and-parse routine (via raw mode + crossterm's `execute!`/read, or via `xterm-query` if it covers this) rather than expecting any single crate to hand you pixel geometry turnkey.

Sources: [crates.io/crates/ratatui](https://crates.io/crates/ratatui), [crates.io/crates/crossterm](https://crates.io/crates/crossterm), [crates.io/crates/ratatui-image](https://crates.io/crates/ratatui-image), [ratatui.rs/concepts/rendering/under-the-hood](https://ratatui.rs/concepts/rendering/under-the-hood/), [ratatui PR #1341](https://github.com/ratatui/ratatui/pull/1341), [docs.rs/crossterm KeyboardEnhancementFlags](https://docs.rs/crossterm/latest/crossterm/event/struct.KeyboardEnhancementFlags.html), [docs.rs/crossterm window_size](https://docs.rs/crossterm/latest/crossterm/terminal/fn.window_size.html), [docs.rs/crossterm BeginSynchronizedUpdate](https://docs.rs/crossterm/latest/crossterm/terminal/struct.BeginSynchronizedUpdate.html), [crates.io/crates/termina](https://crates.io/crates/termina), [crates.io/crates/xterm-query](https://crates.io/crates/xterm-query), [crates.io/crates/icy_sixel](https://crates.io/crates/icy_sixel), [crates.io/crates/tui-term](https://crates.io/crates/tui-term).

---

## 3. Data layer: diesel + SQLite

### Versions, as of 2026-09-03
- **diesel**: 2.3.12, published 2026-08-07. [crates.io/crates/diesel](https://crates.io/crates/diesel) — SQLite backend via `features = ["sqlite"]`.
- **diesel_migrations**: 2.3.2, published 2026-04-24. Supports `embed_migrations!` to compile migration SQL directly into the binary — no runtime-loaded migration files needed, which matters for the single-binary requirement.
- **libsqlite3-sys**: 0.38.2 (also seen as 0.38.1 depending on exact fetch instant — treat as "current 0.38.x"), published early August 2026. `bundled` feature compiles SQLite from a vendored amalgamation via the `cc` crate (pinned to `cc` 1.2.27 in the current Cargo.toml) — **no system libsqlite3 needed**. The bundled SQLite version tracks upstream fairly closely; a recent `libsqlite3-sys` 0.38.0 changelog entry bumped the vendored amalgamation to **SQLite 3.51.1**.
- **Important:** diesel itself has **no** `*-bundled`-style feature of its own (a feature request for one, [diesel-rs/diesel discussion #3255](https://github.com/diesel-rs/diesel/discussions/3255), and a re-export request, [issue #3587](https://github.com/diesel-rs/diesel/issues/3587), are both still open asks). The correct pattern, confirmed from diesel's own example Cargo.toml files and community guides, is to add `libsqlite3-sys` as a **direct** dependency alongside diesel with the `bundled` feature turned on:
  ```toml
  diesel = { version = "2.3.12", features = ["sqlite"] }
  libsqlite3-sys = { version = "0.38.2", features = ["bundled"] }
  diesel_migrations = "2.3.2"
  ```

### Honest comparison for a small app (history + settings only)
| | diesel | rusqlite + refinery | sqlx |
|---|---|---|---|
| Query safety | Compile-time-checked DSL/macros | Runtime-checked (plain SQL strings) | Compile-time-checked macros, but need either a live DB at build time or an offline query cache file |
| Async | No (sync only) | No (sync only) | Yes — **async-only**, pulls in an async runtime (tokio) |
| Migrations | `diesel_migrations`, `embed_migrations!` compiles them in | `refinery`, separate crate, also supports embedding | Built-in `sqlx::migrate!` |
| Dependency/compile weight | Heaviest — DSL macros generate substantial codegen | Lightest — thin, fairly direct SQLite binding | Heavy if pulling in tokio just for DB access |
| SQLite bundling | Via `libsqlite3-sys` `bundled` (as above) | Also via `libsqlite3-sys` `bundled` — same mechanism, same version | Also supports a bundled SQLite feature |

Current community sentiment (2026 comparison posts, e.g. [Rustify's SQLx vs Diesel vs SeaORM](https://rustify.rs/articles/rust-sqlx-vs-diesel-vs-seaorm-2026), [dev.to Diesel vs SQLx](https://dev.to/godofgeeks/diesel-vs-sqlx-rust-orms-1m34)) converges on: *"choose rusqlite if SQLite alone is enough and you want minimal overhead; choose diesel if you want the compiler to catch query mistakes; choose sqlx if you need async or multi-backend."* Given sergho is explicitly sync/threaded (not building on tokio for its main loop) and has a genuinely small schema, **rusqlite + refinery is the objectively lighter-weight choice on pure technical merits** — smaller dependency tree, faster incremental compiles, no DSL to learn. Diesel's compile-time query checking is real value but is arguably more valuable on a schema that's likely to grow and get refactored across a larger app, less so for two-or-three fixed tables.

**Recommendation:** no *strong enough* reason to override the README's existing choice of diesel — there's no dependency conflict (see below) and diesel's `embed_migrations!` cleanly satisfies the single-binary requirement — but flag clearly that diesel's proc-macro compile-time cost is a real, measurable tradeoff (not hypothetical) on top of an already-heavy Servo build, and rusqlite+refinery remains the fallback if diesel's build-time impact turns out to be painful in practice once Servo is in the same workspace.

### Conflict check against Servo's dependency tree

**Correction — Servo does depend on SQLite, and this was verified directly against sergho's own `Cargo.lock` and the actual cached crate manifests (not speculation).** An earlier pass incorrectly reported zero SQLite references in Servo's tree; the real dependency chain, read directly from `Cargo.lock` and the crates.io-cached `Cargo.toml` files under `~/.cargo/registry/src/`, is:

```
servo-storage 0.5.0
  └─ rusqlite = { version = "0.38", features = ["bundled"] }      # servo-storage's own Cargo.toml, confirmed
       └─ rusqlite 0.38.0's own manifest declares:
            libsqlite3-sys = "0.36.0"      (caret req: >=0.36.0, <0.37.0)
            bundled = ["libsqlite3-sys/bundled", "modern_sqlite"]  # rusqlite's "bundled" feature turns ON libsqlite3-sys's own "bundled" (vendor+compile C amalgamation)
            └─ libsqlite3-sys 0.36.0  (package declares `links = "sqlite3"`)
```

Resolved in the lockfile today: **`rusqlite 0.38.0` → `libsqlite3-sys 0.36.0`**, already built with the `bundled` feature active (statically vendored SQLite C source) because `servo-storage` itself requests `rusqlite`'s `bundled` feature directly — this is not just Servo's workspace-root default, it's requested at the leaf crate too.

**diesel's own bound**, read from `diesel/diesel/Cargo.toml`: `libsqlite3-sys = { version = ">=0.17.2, <0.39.0", optional = true, features = ["bundled_bindings"] }`. **0.36.0 satisfies this range** (0.17.2 ≤ 0.36.0 < 0.39.0), so adding diesel does **not** trigger a second, conflicting `links = "sqlite3"` package — Cargo unifies onto the single already-resolved `libsqlite3-sys 0.36.0` instance and unions every requested feature onto it (`bundled` from rusqlite's path + `bundled_bindings` from diesel's path). **Practical result: diesel needs no separate `libsqlite3-sys` line at all** — it will transparently reuse the same statically-bundled SQLite that Servo's own `servo-storage` crate already pulls in.

```toml
# Minimal, correct manifest — no explicit libsqlite3-sys entry needed:
diesel = { version = "2.3", features = ["sqlite"] }
diesel_migrations = "2.3"
```

If you want an explicit safety net against future drift (e.g. Servo bumping `rusqlite` to a version whose `libsqlite3-sys` requirement moves outside diesel's `<0.39.0` ceiling before diesel's own ceiling is raised to match), add a loose, non-conflicting pin rather than an exact one:

```toml
libsqlite3-sys = { version = ">=0.36, <0.39", features = ["bundled"] }   # matches diesel's own tolerance; documents the constraint, doesn't fight it
```

Do **not** pin `libsqlite3-sys` to an exact newer version (e.g. today's latest standalone release, 0.38.x) — that would force a second, incompatible resolution of a `links = "sqlite3"` crate and hard-fail the build, since only one version of a `links`-declaring crate may exist in the graph. The one genuinely fragile point is a *future* version bump on either side (Servo's `rusqlite` pin, or diesel's `libsqlite3-sys` ceiling) that stops overlapping — mitigate by adding `cargo tree -i libsqlite3-sys` to CI so any such drift surfaces immediately as a visible duplicate/conflict rather than a cryptic native-link error at release time. **Fallback if it ever does break:** since `rusqlite 0.38.0` is already compiled into the binary via Servo, sergho could drop diesel's SQLite backend and talk to the same already-open `rusqlite` connection directly (with `refinery` for migrations) rather than carrying two separate SQLite bindings — noted as an escape hatch, not a recommendation to switch now.

Sources: `Cargo.lock` (project lockfile, read-only), `~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/servo-storage-0.5.0/Cargo.toml`, `~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/rusqlite-0.38.0/Cargo.toml`, `~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/libsqlite3-sys-0.36.0/Cargo.toml`, [github.com/servo/servo/blob/main/components/storage/Cargo.toml](https://github.com/servo/servo/blob/main/components/storage/Cargo.toml), [github.com/servo/servo/blob/main/Cargo.toml](https://github.com/servo/servo/blob/main/Cargo.toml) (workspace `rusqlite = { version = "0.38", features = ["bundled"] }` pin), [github.com/diesel-rs/diesel/blob/master/diesel/Cargo.toml](https://github.com/diesel-rs/diesel/blob/master/diesel/Cargo.toml), [crates.io/crates/diesel](https://crates.io/crates/diesel), [crates.io/crates/diesel_migrations](https://crates.io/crates/diesel_migrations), [crates.io/crates/libsqlite3-sys](https://crates.io/crates/libsqlite3-sys), [diesel-rs/diesel discussion #3255](https://github.com/diesel-rs/diesel/discussions/3255), [diesel-rs/diesel issue #3587](https://github.com/diesel-rs/diesel/issues/3587), [Rustify 2026 ORM comparison](https://rustify.rs/articles/rust-sqlx-vs-diesel-vs-seaorm-2026).

---

## 4. Fonts (brief)

Servo, like any Chromium/WebKit/Gecko-class engine, resolves system fonts through **fontconfig** on Linux (Servo's `font-kit`/`servo-fontconfig-sys` crates wrap it — see [servo/font-kit issues](https://github.com/servo/font-kit/issues/181) for known fontconfig-version compatibility friction, and the long-running [servo/servo#371 "Fix font rendering on Linux"](https://github.com/servo/servo/issues/371)). In a from-scratch minimal container with **no fonts installed and no fontconfig cache**, expect the standard failure mode for this whole class of engine: missing glyphs render as tofu/empty boxes rather than a hard crash — the general Docker-headless-rendering fix is installing at least one font package (e.g. `fonts-dejavu-core`/`fonts-liberation` on Debian, `ttf-dejavu` on Alpine) plus `fontconfig` itself and rebuilding the font cache with `fc-cache -f`.

**This only matters for sergho's pixel/Kitty-graphics rendering path** — if the accesskit-tree-driven reader mode is the only thing running (e.g. inside a minimal container or CI), Servo's text rasterizer is never invoked and no font packages are needed at all, since accesskit exposes text content, not rendered glyphs.

Sources: [servo/font-kit#181](https://github.com/servo/font-kit/issues/181), [servo/servo#371](https://github.com/servo/servo/issues/371), general Docker font-install guidance ([oneuptime.com font guide](https://oneuptime.com/blog/post/2026-02-08-how-to-install-fonts-in-docker-images/view)).

---

## Recommended dependency list for milestone 1

```toml
[dependencies]
# Servo embedding
servo = "0.5"                       # libservo — ServoBuilder/WebView/RenderingContext, software rendering, read_to_image()/take_screenshot()

# TUI chrome
ratatui = "0.30.2"
crossterm = "0.29.0"                # Kitty keyboard protocol, sync-output (mode 2026), bracketed paste, focus events
ratatui-image = "11.0.7"            # Sixel/Kitty/iTerm2/halfblocks, needs a worker-thread encode loop for 10-30fps

# Hand-rolled Kitty graphics protocol fallback / XTWINOPS querying (if not fully covered by crossterm/ratatui-image)
xterm-query = "*"                   # verify exact query coverage (XTWINOPS CSI 14 t / 16 t) before committing
base64 = "0.22"                     # Kitty graphics protocol payloads are base64-chunked
flate2 = "1"                        # optional zlib compression for Kitty graphics payloads (protocol supports it)

# Data layer
diesel = { version = "2.3.12", features = ["sqlite"] }
diesel_migrations = "2.3.2"         # embed_migrations! for a single static-ish binary
# No explicit libsqlite3-sys line needed: diesel's own bound (>=0.17.2, <0.39.0) already accepts
# the libsqlite3-sys 0.36.0 that Servo's servo-storage->rusqlite 0.38.0 already resolves to and
# bundles (verified against sergho's Cargo.lock). Optional explicit safety net instead of a bare
# omission:
# libsqlite3-sys = { version = ">=0.36, <0.39", features = ["bundled"] }

# Error handling / logging
anyhow = "1"
thiserror = "2"
tracing = "0.1"
tracing-subscriber = "0.3"
```

Open spikes before locking this in:
1. Confirm exact `servo` crate 0.5.x API surface hasn't shifted meaningfully since the `simonw/research` exploration (it's a very young, fast-moving crate — re-check `WebView::take_screenshot()`'s current signature at implementation time).
2. Confirm whether `termina` or `xterm-query` actually exposes an XTWINOPS pixel-geometry query end-to-end, or whether that needs to be hand-written against raw crossterm raw-mode read/write.
3. Read `ratatui-image`'s Kitty backend source directly to confirm/deny Unicode-placeholder (virtual placement) support before deciding whether to use it as-is or hand-roll Kitty graphics transmission for the primary pixel path.
4. Prototype the accesskit-tree-to-reader-mode path against Servo's current "rebuilds only on activation/navigation, not on DOM mutation" limitation ([servo/servo#42338](https://github.com/servo/servo/pull/42338)) to decide on a polling/refresh strategy.

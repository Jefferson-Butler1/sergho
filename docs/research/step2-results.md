# Step 2 Results: Servo host module + headless `--screenshot`

## Environment & Versions

- **Date:** 2026-09-03
- **rustc:** 1.98.1 (48a229cea 2026-09-01)
- **servo:** 0.5.0 (exact pin `=0.5.0`)

## Build Metrics

- **Cold build time:** 1m 43s (clean compilation from crates cache)
- **Link step wall time:** 5.29s (`touch src/main.rs && cargo build`)
- **Binary size:** 1,282,281,760 bytes (~1.2 GB unstripped debug with full DWARF info for SpiderMonkey, WebRender, and Servo)
- **Dynamic library count (`ldd target/debug/sergho | wc -l`):** 14 libraries
  - `linux-vdso.so.1`
  - `libstdc++.so.6`
  - `libz.so.1`
  - `libfontconfig.so.1`
  - `libgcc_s.so.1`
  - `libm.so.6`
  - `libc.so.6`
  - `ld-linux-x86-64.so.2`
  - `libfreetype.so.6`
  - `libexpat.so.1`
  - `libbz2.so.1.0`
  - `libpng16.so.16`
  - `libbrotlidec.so.1`
  - `libbrotlicommon.so.1`

## Acceptance Checks

1. **`cargo build` with zero compiler warnings:**
   - **PASS.** Build succeeds with 0 warnings.
2. **`cargo run -- https://example.com --screenshot /tmp/example.png`:**
   - **PASS.** Renders Example Domain page. Process start to exit took 0.791s (direct binary) / 1.195s (via `cargo run`). Visual confirmation via Read tool verified page layout, headings, and link styling.
3. **`env -u DISPLAY -u WAYLAND_DISPLAY` headless verification:**
   - **PASS.** Process succeeds with exit code 0. Mesa surfaceless EGL (`EGL_PLATFORM_SURFACELESS_MESA`) works out-of-the-box with no display server present.
4. **`cargo run -- https://news.ycombinator.com --screenshot /tmp/hn.png`:**
   - **PASS.** Hacker News front page renders cleanly in 2.040s total runtime. Verified orange top bar, story items, metadata, and fonts visually.
5. **`cargo run -- not-a-url --screenshot /tmp/x.png`:**
   - **PASS.** Exits with code 1 in 0.134s printing `Error: relative URL without a base`. Servo shuts down cleanly via Drop without hanging.
6. **Process exit time:**
   - **PASS.** Process exits immediately upon writing PNG (0.79s for example.com, 2.04s for HN), well under the 3-second ceiling.

## Research Doc Corrections & Notes

1. **`surfman::error::Error` error trait:**
   - In `docs/research/servo-embedding.md` §9.2 (line 1866), `SoftwareRenderingContext::new(size)?` uses `?` expecting `anyhow::Error` conversion. However, `surfman::error::Error` does not implement `std::error::Error`, causing compiler error `E0277`.
   - **Fix:** Map the error explicitly using `.map_err(|e| anyhow::anyhow!("Failed to create SoftwareRenderingContext: {e:?}"))?`.
2. **`ServoBuilder` opts chaining:**
   - In `docs/research/servo-embedding.md` §9.2 (lines 1879–1882), `ServoBuilder` was sketched without `.opts(opts)`. Setting `Opts::hard_fail = false` requires `.opts(opts)`.
3. **`code_for_char` definition:**
   - In `docs/research/servo-embedding.md` §9.2 (line 1965), `code_for_char(c)` is referenced in `send_char` but was omitted from the sketch. Implemented mapping ASCII letters, digits, and common punctuation to their respective `Code` variants.
4. **`send_mouse` signature & mutability:**
   - In `docs/research/servo-embedding.md` §9.2 (line 1970), `send_mouse` was defined as `&mut self` to update `cursor: DevicePoint`. Using `cursor: Cell<DevicePoint>` allows `send_mouse` to take `&self` to match the deliverable requirement.

## Open Questions for Step 3 (Terminal Capabilities & Geometry)

1. Should the initial headless screenshot capability be preserved as a permanent subcommand/flag alongside the TUI, or remain a test/debug flag?
2. During window resize in TUI mode, should we debounce `host.resize()` calls to avoid re-allocating render surfaces during continuous drag resizes?
3. When Ghostty light/dark theme reporting is active, should we dynamically adjust `shell_background_color_rgba`?

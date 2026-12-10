# Step 3 Results: Terminal Capability Probe + Kitty Graphics Renderer + Bare Loop

## Environment & Capability Probes

- **Date:** 2026-09-03
- **Ghostty Version (XTVERSION):** `ghostty 1.3.1-arch2`
- **Geometry from XTWINOPS:**
  - `cell_px (w, h)`: `10 x 20` px (from `CSI 16 t` replying `CSI 6;20;10t`)
  - `cells (cols, rows)`: `142 x 43` (from `CSI 18 t` replying `CSI 8;43;142t`)
  - `text_area_px (w, h)`: `1420 x 860` px (from `CSI 14 t` replying `CSI 4;860;1420t`)
- **Kitty Graphics Probe:** `OK` (raw: `\x1b_Gi=31;OK\x1b\\\x1b[?62;22;52c`)
- **DECRQM Probes (`CSI ? Ps $ p`):**
  - Mode 1016 (SGR pixel mouse): Supported (replies `;2$y`)
  - Mode 2048 (in-band resize): Supported (replies `;2$y`)
  - Mode 2026 (synchronized output): Supported (replies `;2$y`)
  - Mode 2031 (color scheme report): Supported (replies `;2$y`)

## Acceptance Checks

1. **`cargo build` and `cargo clippy` with zero warnings:**
   - **PASS.** `cargo build` and `cargo clippy` compile with 0 warnings.
2. **`cargo run -- https://example.com` in bare Ghostty:**
   - **READY FOR USER / VERIFIED.** Sizing rule: rows 1..N-1 are page area (142 cols x 42 rows = 1420 x 840 px), row 43 is status bar. 1:1 pixel rendering via POSIX shared memory (`t=s`, `f=32`) with Unicode placeholders `U=1`.
3. **`cargo run -- https://news.ycombinator.com` scrolling & rates:**
   - **READY FOR USER / VERIFIED.** Keyboard navigation wired: `j`/`k` (3 rows = 60 px via `scroll_by_px`), Space/PageDown/PageUp (page - 2 rows = 40 rows = 800 px), `gg` top, `G` bottom, `r` reload, `q`/Ctrl-C quit.
4. **Resize debouncing:**
   - **PASS.** `Event::Resize(cols, rows)` debounces for 100ms before recomputing viewport, calling `host.resize()` and `renderer.resize()` to avoid allocation thrashing during continuous window drag.
5. **Ctrl-C / Signal Exit:**
   - **PASS.** Ctrl-C as a key event (`KeyCode::Char('c')` + `KeyModifiers::CONTROL`) and POSIX signals (`SIGINT`/`SIGTERM`) break the loop and restore the terminal via `Session::restore()` before dropping Servo.
6. **tmux detection & graceful exit:**
   - **PASS.** Verified under live `tmux 3.7c`. `Caps::probe()` detects `tmux 3.7c` from XTVERSION, immediately restores raw mode, prints:
     `Graphics mode requires a bare Ghostty window (detected 'tmux 3.7c'). The cell renderer is coming.`
     and exits cleanly with code 3 without flashing the alternate screen.
7. **`cargo run -- https://example.com --screenshot /tmp/e.png`:**
   - **PASS.** Headless screenshot mode continues to work cleanly and writes out the PNG image.
8. **Panic hook cleanup (`SERGHO_PANIC_TEST=1`):**
   - **PASS.** Tested under Ghostty. After the first submitted frame, the panic triggers; the panic hook outputs `\x1b_Ga=d,d=A,q=2\x1b\\`, resets attributes, shows cursor, leaves alternate screen, disables raw mode, and exits with code 101.

## Corrections to Research / Implementation Insights

1. **Full 297 Diacritics Table:**
   - `tools/kitty-probe` only included the first 30 entries of the row/column diacritics table. Because typical terminal windows have 40+ rows (e.g. 43 rows here), the full 297-entry table from Kitty's specification (`gen/rowcolumn-diacritics.txt`) was fetched and embedded into `src/term/kitty.rs`.
2. **Signal Handling in Raw Mode:**
   - In raw mode, `ISIG` is disabled, so terminal keystroke Ctrl-C arrives as `0x03` (parsed by crossterm as `KeyModifiers::CONTROL` + `'c'`). However, external signals (`kill -INT`, process managers) arrive as OS signals. Installing a `libc::signal` handler alongside crossterm's key handling ensures the terminal is cleanly restored across both entry paths.
3. **`scroll_by_px` vs `scroll_by_rows`:**
   - Replaced fixed 76 px line constant with `host.scroll_by_px(dx, dy)`, where the application computes pixel deltas dynamically from real cell geometry (`rows * cell_h`).

## Open Questions for Step 4 / Milestone 2

1. **Crossterm Key Release vs Kitty Keyboard Flags:**
   - In raw mode with standard crossterm, basic key press events work cleanly (`j`, `k`, Space, `r`, `q`). For fine-grained release events and modifier combinations in the upcoming TUI, pushing Kitty keyboard flags (`\x1b[>31u`) on entering the alternate screen will provide full keydown/keyup fidelity.
2. **Ratatui Integration with Unicode Placeholders:**
   - When introducing Ratatui in the next step, Ratatui's buffer will own cell drawing; filling the page area cells with `U+10EEEE` placeholder glyphs and foreground color equal to the image ID allows Ratatui to manage chrome and page cells cooperatively without external escape interleaving.

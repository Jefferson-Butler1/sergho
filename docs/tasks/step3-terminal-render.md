# Task: terminal capability probe + Kitty graphics renderer + bare loop (PLAN.md milestone 1, steps 3 and 4)

You are working in the `sergho` repo, a terminal web browser that embeds Servo.
Step 2 gave us `src/servo_host.rs` (headless Servo, RGBA frames) and a working
`--screenshot` mode. This task puts the live page on screen inside Ghostty.
No ratatui, no database, no cell-glyph fallback yet; those are the next task.

Read first, in this order:

1. `docs/PLAN.md` sections 2 (architecture: `term::caps`, `term::render`,
   `input`, sizing rule), 3 (milestone 1, especially step 4's renderer text),
   8 (Ghostty feature inventory) and 9 (probe results and decisions).
2. `docs/research/ghostty-terminal.md` sections 1a (Kitty graphics: transfer
   mediums, Unicode placeholders, deletion, quiet levels, memory limits, the
   1.3.x bug list), 1e (geometry), 1h (runtime identification), the
   "Recommendation for v1" section (detection ladder), and tables 6a to 6c.
3. `tools/kitty-probe/src/main.rs`: a working reference for everything below
   (raw tty reads with timeouts, XTVERSION and XTWINOPS parsing, the graphics
   probe bounded by DA1, shared-memory transmit, U=1 virtual placement,
   placeholder grid). Lift code from it freely, but the app must not depend
   on that crate.
4. `docs/research/kitty-probe-results.md`: the measured behaviour these
   decisions rest on. In particular: never rely on transmit-only updates of
   a normal placement; use a U=1 placement; pace frame submissions.
5. Kitty graphics protocol spec, Unicode placeholders section:
   https://sw.kovidgoyal.net/kitty/graphics-protocol/#unicode-placeholders
   The full row/column diacritics table (297 entries) is linked from there
   (kitty repo `gen/rowcolumn-diacritics.txt`). You need it: this terminal
   has 43 rows and the probe tool only carries the first 30 entries.

## Deliverables

1. `Cargo.toml`: add `crossterm = "0.29"`, `base64 = "0.22"`, `libc = "0.2"`.
   Nothing else. Check versions against `Cargo.lock` so nothing duplicates.

2. `src/term/caps.rs`: startup capability probe, run after entering raw mode
   and before crossterm reads any events (read stdin directly with
   `libc::poll` and `read`, every step with a timeout, exactly like the probe
   tool). Produces a `Caps` struct:

   - `terminal: String` from XTVERSION (`CSI > 0 q`). If it says `tmux`, stop
     and report tmux; do not probe further.
   - `kitty_graphics: bool` from the `a=q` probe followed by DA1 (DA1 is
     always answered and bounds the wait).
   - `cell_px: (w, h)` from `CSI 16 t`; `text_area_px: (w, h)` from
     `CSI 14 t`; `cells: (cols, rows)` from `CSI 18 t`. Fall back to
     `TIOCGWINSZ` for cells if `CSI 18 t` is silent; never use
     `ws_xpixel`/`ws_ypixel` for anything but a sanity check.
   - `modes: {1016, 2048, 2026, 2031}` via DECRQM (`CSI ? Ps $ p`), where
     `;0` or a timeout means absent. Record them; only 2026 is used in this
     task.
   - Never use `GHOSTTY_*` or `TERM_PROGRAM` for detection; children inherit
     them through tmux. `TERM` may be logged but not trusted.

3. `src/term/kitty.rs`: the Kitty graphics page renderer.

   - `KittyRenderer::new(area: CellRect, cell_px, image_id: u32)` creates the
     shared-memory ring (four names, `/sergho-<pid>-N`), transmits a blank
     first frame with `a=t,i=ID,f=32,s=W,v=H,t=s,q=2`, creates one virtual
     placement `a=p,i=ID,U=1,c=COLS,r=ROWS,q=2`, and draws the placeholder
     grid over `area`: each cell is U+10EEEE followed by the row diacritic
     and the column diacritic from the full table (omit the column diacritic
     only beyond entry 297; the terminal infers "previous column + 1"), with
     the foreground colour set to the image id (`CSI 38;5;ID m`, so keep
     `ID <= 255`). Wrap the grid draw in mode 2026 when available.
   - `submit(&mut self, frame: &RgbaImage)` writes the pixels into the next
     shm object and sends the transmit command. The frame must be exactly
     `COLS*cell_w` by `ROWS*cell_h`; assert it. No acks are read: `q=2`
     always after the probe.
   - `resize(&mut self, area, cell_px)` deletes the image (`a=d,d=I,i=ID`),
     recreates image, placement and grid at the new size. Never use `d=r` or
     `d=R` (they delete everything on Ghostty 1.3.1), and never re-issue a
     normal placement with the same `p=` (tracked-pin leak on 1.3.1).
   - `Drop` deletes the image and removes leftover shm files.

4. `src/term/mod.rs`: `Session` guard that enters raw mode and the alternate
   screen, hides the cursor, and restores all of it on drop. Install a panic
   hook that writes `a=d,d=A,q=2`, shows the cursor, leaves the alt screen
   and disables raw mode before printing the panic. Ctrl-C arrives as a key
   event in raw mode; treat it as quit.

5. `src/app.rs`: the loop for `sergho [URL]` (no `--screenshot`).

   - Layout: rows 1 to N-1 are the page area, row N is a plain status line:
     final URL, page title, load status, and the achieved submit rate.
   - Viewport pixels: page area cols times cell width by rows times cell
     height, hidpi 1.0. Create the `ServoHost` at that size.
   - Loop: `crossterm::event::poll` with a short timeout (8 ms, or the time
     until the next allowed submit), handle events, `host.pump()`, and when
     a new frame exists and at least `1/fps` seconds have passed since the
     last submit, submit the newest frame. Default `--fps 30`. Drop older
     frames; never queue them.
   - Keys: `j`/Down scroll 3 rows, `k`/Up scroll up 3 rows, Space/PageDown a
     page minus 2 rows, PageUp the reverse, `g` then `g` top, `G` bottom,
     `r` reload, `q` and Ctrl-C quit. Scrolling goes through a new
     `ServoHost::scroll_by_px(dx, dy)` that replaces the 76 px "row" helper;
     the app multiplies rows by the real cell height. Wheel events only,
     never wheel plus scroll (see `docs/research/servo-embedding.md` 3.7).
   - Resize: on `Event::Resize(cols, rows)`, debounce about 100 ms, then
     recompute the viewport, `host.resize()`, `renderer.resize()`. Cell
     pixel size is taken once at startup; mid-session font-size changes are
     out of scope for this task (mode 2048 will cover them later).
   - Status line updates at most a few times per second and is redrawn
     inside mode 2026 when available.
   - Exit paths: `q`, Ctrl-C, Servo crash (message on stderr after the
     terminal is restored). Restore the terminal *before* dropping the host;
     Servo's drop blocks while it shuts down.
   - Not Ghostty or no Kitty graphics or inside tmux: restore the terminal
     and print one line explaining that graphics mode needs a bare Ghostty
     window and that the cell renderer is coming, exit code 3.

6. `src/main.rs`: dispatch. `--screenshot` keeps working exactly as today.

7. `docs/research/step3-results.md`: results note (format below).

## Acceptance checks

Run in a bare Ghostty window unless stated. Record each in the results note.

1. `cargo build` with zero warnings. `cargo clippy` with no new warnings.
2. `cargo run -- https://example.com` shows the page filling the page area
   at the terminal's real pixel geometry, with the status line below. Text
   is crisp (1:1 pixels, no scaling). `q` exits, the shell prompt is usable,
   no image fragments remain, no raw-mode weirdness.
3. `cargo run -- https://news.ycombinator.com`: `j`/`k`/Space/PageUp scroll
   the page; report subjective smoothness and the status line's submit rate
   while holding `j`. Measure sergho's CPU with `top` while idle on the page
   and while scrolling; report both.
4. Resize the Ghostty window twice, larger and smaller. The page re-lays-out
   to the new size within about 200 ms and nothing stale remains outside the
   new area.
5. Ctrl-C mid-scroll restores the terminal cleanly.
6. Under tmux, `cargo run -- https://example.com` prints the explanation and
   exits with code 3, leaving the terminal clean.
7. `cargo run -- https://example.com --screenshot /tmp/e.png` still works.
8. Optional but valuable: with an env var such as `SERGHO_PANIC_TEST=1`,
   panic after the first submitted frame and confirm the panic hook restores
   the terminal and prints the panic.

## Constraints

- Do not commit. The project owner writes all commit messages.
- Do not add ratatui, diesel, or the cell fallback renderer yet.
- Do not touch `tools/kitty-probe`, `docs/research/*.md` (other than your
  results note), or `docs/PLAN.md`.
- Keep the `js_jit` Servo feature. If `mozjs_sys` starts compiling C++ for
  many minutes, stop and fix the features.
- Do not spawn sub-agents.
- Keep `servo_host.rs` changes to the scroll API and anything strictly
  required; do not restructure it.
- Only `q=2` after the startup probe. Ghostty's outbound mailbox blocks when
  full, so a client that never reads responses can deadlock the terminal.
- Log to a file (`--log PATH`, default off) never to stdout or stderr while
  the alt screen is active.

## Results note format

Append to `docs/research/step3-results.md`:

- date, Ghostty version string from XTVERSION, cell px, cells, text area px,
  DECRQM results for 1016/2048/2026/2031
- each acceptance check: pass or fail, with numbers (submit rate, CPU idle,
  CPU scrolling, resize latency) and any error text
- anything in the research docs or PLAN.md that turned out wrong, with the
  corrected fact
- crossterm friction: did it parse anything it should not have, did key
  events arrive as expected, would owning the input parser be simpler
- open questions for the next task (ratatui chrome, Kitty keyboard flags,
  pixel mouse, cell fallback renderer)

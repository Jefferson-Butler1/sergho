# Task: cell-glyph fallback renderer (PLAN.md milestone 1, step 5)

You are working in the `sergho` repo, a terminal web browser that embeds Servo.
Today the page is shown only through Kitty graphics in a bare Ghostty window;
anywhere else (tmux, other terminals) the app refuses with exit code 3. This
task adds the fallback: render the RGBA frame as coloured block glyphs in the
ratatui buffer, and pick the renderer automatically.

Read first:

1. `docs/PLAN.md` sections 1 (decisions table, "Rendering, fallback" and
   "tmux"), 2, 3 (status table), 8 (the last row of the integration table:
   Ghostty draws half, quadrant, sextant and octant blocks from its own
   sprite font), 9.
2. `docs/research/ghostty-terminal.md` section "Cell-based fallback renderer"
   and the tier ladder in "Recommendation for v1"; measured: 241 fps for a
   full truecolour repaint.
3. `docs/research/prior-art-and-crates.md` section 1 on carbonyl (quadrant
   binarisation) and chafa (symbol fitting), and why no Rust chafa exists.
4. The code: `src/term/render.rs` (the `PageRenderer` trait), `src/term/kitty.rs`
   (the other implementation), `src/app.rs` (renderer selection, draw loop),
   `src/term/caps.rs` (probe; under tmux it returns early).

## Deliverables

1. `src/term/cells.rs`: `CellRenderer` implementing `PageRenderer`.

   - `submit` keeps the newest frame and marks itself dirty; `draw` converts
     the frame into cells for `area`. Add `fn needs_draw(&self) -> bool` to the
     trait (Kitty returns false; cells returns true after a new frame) so the
     loop redraws the page area only when a renderer asks for it.
   - Glyph sets, chosen once from the outer terminal:
     - `Octants` when the outer terminal is Ghostty (also inside tmux, since
       Ghostty still draws the glyphs): 2x4 sub-cells per cell using
       Unicode 16 Symbols for Legacy Computing Supplement (U+1CD00 to
       U+1CDE5) plus the existing half, quadrant and sextant blocks where they
       coincide. Per cell: downsample the frame to 2x4 samples, split them by
       luminance around the cell mean into "on" and "off" sets, choose the
       glyph whose bit pattern matches, foreground is the mean colour of the
       "on" set, background the mean of the "off" set. Cells with tiny
       contrast use a space with the mean as background.
     - `HalfBlocks` everywhere else: `▄` with background = top half colour,
       foreground = bottom half colour. Universal and cheap.
   - Colour: 24-bit `Color::Rgb`. No palette quantisation in this task.
   - Performance target: a 142x41 page area at 30 fps in a debug build must
     not saturate a core. Work per frame is small (about 6000 cells, 8 samples
     each), so plain loops over `frame.as_raw()` with integer maths should do;
     avoid per-pixel allocation and avoid `image` crate resampling.
   - Unit tests: a synthetic frame with a known pattern produces the expected
     glyph and colours for both sets.

2. Renderer selection in `src/app.rs`:

   - `--graphics auto|kitty|cells`. `auto` picks Kitty on a bare Ghostty (or
     kitty terminal) that passed the graphics probe, otherwise cells. Remove
     the exit-3 refusal. Log which renderer was chosen and why.
   - Under tmux, `Caps::probe` currently stops after XTVERSION. Extend it to
     still query cell size and cells (tmux 3.7 answers XTWINOPS 18; check
     whether it answers 14 and 16, and fall back to 10x20 with a log line if
     not; `TIOCGWINSZ` pixel fields are a last resort). The viewport pixel
     size follows the same rule as today (cells times cell size) so the page
     scales sensibly; note in the results what tmux actually reports.
   - Keyboard: only push Kitty keyboard flags when
     `crossterm::terminal::supports_keyboard_enhancement()` says so. Under
     tmux expect press-only events; the two-tier dispatch and bindings must
     still work without release events (they do not depend on them).
   - Mouse 1006 works through tmux; keep it.
   - Cells mode draws the page area on every submitted frame through
     ratatui's diff. Keep the 30 fps pacing and the synchronized-output
     wrapping.

3. `docs/research/step5-results.md`: results note (format below).

## Acceptance checks

1. `cargo build`, `cargo clippy`, `cargo test` clean.
2. Inside tmux (in a Ghostty window): `cargo run -- https://news.ycombinator.com`
   shows the page in octant glyphs, text is recognisable at 142 columns,
   `j`/`k`/mouse wheel scroll, links clickable with the mouse, `o` prompt
   works, `q` exits cleanly. Report CPU idle and while holding `j`, and the
   submit rate.
3. Bare Ghostty with `--graphics cells`: same page, compare readability with
   `--graphics auto` (Kitty). Take one `--screenshot` for reference and
   describe the difference in the note.
4. `--graphics cells` with `TERM=xterm-256color` in a terminal that is not
   Ghostty if you have one (foot, alacritty, xterm); otherwise simulate by
   forcing the half-block set with an env var and confirm it renders.
5. Resize inside tmux: page re-lays-out, no stale cells.
6. `--graphics auto` in bare Ghostty still uses Kitty graphics and behaves
   exactly as before (no regression to placeholders, pacing, exit cleanup).
7. Idle CPU in cells mode on a still page stays low (no redraw without a new
   frame).

## Constraints

- Do not commit. The project owner writes all commit messages.
- Do not touch `docs/research/*.md` other than your results note, or
  `docs/PLAN.md`, or `tools/kitty-probe`.
- Keep the `js_jit` Servo feature. Do not spawn sub-agents.
- Kitty renderer invariants stay as they are (`q=2`, U=1, shm ring, no
  `d=r`/`d=R`).
- No new crates unless justified in the note (unicode tables for octant
  bit patterns can be a small const table in `cells.rs`).

## Results note format

Append to `docs/research/step5-results.md`: date; what tmux 3.7 answered
for XTWINOPS 14/16/18 and DECRQM; each acceptance check with numbers (CPU,
fps); readability verdict for octants versus half-blocks; anything in the
research docs or plan that turned out wrong; open questions.

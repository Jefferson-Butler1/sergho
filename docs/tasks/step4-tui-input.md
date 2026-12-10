# Task: ratatui chrome, real keyboard and mouse into the page, URL prompt (PLAN.md milestone 1, step 6)

You are working in the `sergho` repo, a terminal web browser that embeds Servo
and renders into Ghostty with Kitty graphics. Today `src/app.rs` is a bare loop:
the page fills the screen over a hand-drawn placeholder grid, a plain status
line sits at the bottom, and only a handful of keys work. This task turns it
into a usable single-site browser: ratatui owns the screen, every key and
mouse event reaches the page with real press and release, and there is a URL
prompt. The cell-glyph fallback renderer is the task after this one, so
define the renderer trait now and leave the fallback unimplemented.

Read first, in this order:

1. `docs/PLAN.md` sections 2 (the `input` and `ui` bullets, two-tier
   keybindings), 3 (milestone 1 and its status table), 8 (tables "Input" and
   "Integration"), 9 (probe results and the loop CPU bug), 10 (open
   questions; the keybinding model is still open, see below).
2. `docs/research/ghostty-terminal.md` sections 1c (Kitty keyboard), 1d
   (mouse), 1j (refinements: alt screen before flags, mode 1016 gotchas, the
   mode 2026 one-second watchdog, OSC 22 cursor names), and table 6b.
3. `docs/research/servo-embedding.md` section 3 in full (InputEvent variants,
   `keyboard_types` Key/Code/Modifiers, building keyboard events, 3.6
   `notify_input_event_handled`, 3.7 mouse and wheel).
4. `docs/research/prior-art-and-crates.md` section 2 (ratatui 0.30 and
   crossterm 0.29 specifics: keyboard enhancement flags, key release, mouse,
   raw escapes surviving ratatui's diff, `insert_before`).
5. The current code: `src/app.rs`, `src/term/kitty.rs`, `src/term/caps.rs`,
   `src/term/mod.rs`, `src/servo_host.rs`.

## Deliverables

1. `Cargo.toml`: add `ratatui = "0.30"` (crossterm backend). Nothing else
   unless strictly needed; justify any addition in the results note.

2. Renderer trait, `src/term/render.rs`:

   ```rust
   pub trait PageRenderer {
       /// Cells the page occupies; recreate terminal-side state as needed.
       fn set_area(&mut self, area: ratatui::layout::Rect, cell_px: (u32, u32)) -> anyhow::Result<()>;
       /// Newest frame from Servo, exactly area.width*cell_w by area.height*cell_h.
       fn submit(&mut self, frame: &servo::RgbaImage) -> anyhow::Result<()>;
       /// Write this renderer's cells for `area` into the ratatui buffer.
       fn draw(&self, buf: &mut ratatui::buffer::Buffer, area: ratatui::layout::Rect);
   }
   ```

   `KittyRenderer` implements it: `draw` writes the placeholder cells
   (U+10EEEE plus row and column diacritics as one cell symbol, foreground
   `Color::Indexed(image_id)`) into the buffer instead of printing escapes
   itself; `submit` returns an error on a size mismatch instead of asserting.
   Keep every existing invariant: `q=2`, four rotating shm names, `d=I` on
   resize and drop, never `d=r`/`d=R`, never re-place with the same `p=`.
   Check that ratatui reports the placeholder symbol as width 1 and does not
   strip the combining marks; if it does, say so in the results note and
   work around it (a custom cell write is acceptable).

3. `src/ui.rs`: ratatui layout and widgets.

   - Row 1: URL bar (final URL, page title right-aligned, load status
     indicator). Rows 2 to N-1: page area, drawn by the renderer. Row N:
     status line (mode, hints, transient messages) which becomes the prompt
     line in command mode.
   - Draw only when something changed (chrome text, mode, prompt, resize);
     the page area's cells do not change between frames, and ratatui's diff
     must not touch them while the image updates underneath. Wrap each draw in
     mode 2026 (crossterm `BeginSynchronizedUpdate`/`EndSynchronizedUpdate`,
     or ratatui's own support if 0.30 has it) and never hold it across
     blocking work: Ghostty force-clears it after one second.
   - Width-aware truncation for titles and URLs (ratatui handles this).

4. Keyboard, `src/input.rs`.

   - After entering the alternate screen, push Kitty keyboard flags with all
     five crossterm enhancement flags (Ghostty needs flag 8 for release of
     Enter, Tab, Backspace and bare modifiers). Pop them on every exit path
     including the panic hook (`CSI < u`). Verify by eye after exit that the
     shell behaves normally.
   - Map crossterm key events to Servo: `KeyEventKind::Press` -> `KeyState::Down`,
     `Release` -> `Up`, `Repeat` -> `Down` with `repeat = true`. Add a
     `ServoHost::send_key_event(state, key, code, modifiers, repeat)` and keep
     `send_key` as the press-plus-release convenience. Printable characters
     use `Key::Character(text)` with the real `Code` (extend `code_for_char`
     as needed); named keys cover Backspace, Delete, Escape, Tab, Enter,
     arrows, Home, End, PageUp, PageDown, Insert, F1 to F12; modifiers map
     Shift, Control, Alt, Super. Linux GTK never sends repeat, so if the page
     needs auto-repeat, synthesize it from press-without-release after 400 ms
     at 30 per second (optional in this task; note if skipped).
   - Two-tier dispatch (the plan's default; PLAN.md section 10 question 1 is
     still open, so implement this and report how it feels): every key goes
     to the page first as a real event. `notify_input_event` returns an
     `InputEventId`; the delegate's `notify_input_event_handled` reports once
     per id. Add a delegate hook that records `(id, status)` and a
     `ServoHost::take_handled() -> Vec<(InputEventId, status)>`. When the
     status says the page consumed it or called `preventDefault`, do nothing
     more. Otherwise run our binding for that key. Verify the semantics
     first with a local test page (`file://` works in Servo) containing an
     `<input>` and a `<textarea>`: typing `j`, `k`, space and `g` into the
     input must insert text and not scroll; the same keys with focus on the
     body must scroll. Report exactly which status values Servo returned in
     each case. If Servo cannot make that distinction, fall back to explicit
     modes (`i` enters insert, Escape twice leaves it) and say so.
   - Our bindings (when the page did not consume the key): `j`/Down and
     `k`/Up scroll 3 rows, Space/PageDown and PageUp a page minus 2 rows,
     `gg` top, `G` bottom, `r` reload, `H` back, `L` forward, `o` opens the
     URL prompt empty, `O` opens it prefilled with the current URL, `+`/`-`
     zoom, `q` and Ctrl-C quit. Scrolling stays wheel-only via
     `scroll_by_px` with real cell heights.
   - URL prompt (command mode): editing with characters, Backspace, Ctrl-U,
     Left/Right/Home/End, Escape cancels, Enter loads. No scheme means
     `https://`. Keys in command mode never reach the page.
   - Focus events (crossterm `EnableFocusChange`) call `webview.focus()` and
     `webview.blur()` through the host. Bracketed paste
     (`EnableBracketedPaste`) sends the pasted text into the page as
     characters when the page has focus, or into the prompt in command mode.

5. Mouse.

   - Enable crossterm mouse capture (that gives modes 1000, 1002, 1003 and
     1006). Map cell coordinates inside the page area to the pixel centre of
     the cell, relative to the page area's top-left, and send `MouseMove`,
     `MouseButton` down and up, and wheel as `scroll_by_px`. Hover works
     through motion events, so `:hover` styles should appear.
   - Then try mode 1016 (SGR pixels) on top: enable it by hand after mouse
     capture, and see what crossterm delivers. Coordinates are 0-based, may
     be negative inside the window padding, and are not throttled. If
     crossterm passes them through usably (as large "column" numbers), use
     pixel precision and coalesce motion events; if it chokes on negatives or
     ranges, stay on 1006 and record the finding. Either way the results
     note says which mode shipped.
   - Optional but cheap: OSC 22 pointer shape. Record Servo's cursor from
     `notify_cursor_changed` in the delegate, expose it from the host, and
     write `OSC 22 ; <name> ST` when it changes. Ghostty accepts W3C CSS
     cursor names, so the mapping from Servo's `Cursor` enum is nearly
     one-to-one.

6. `src/app.rs`: rework the loop onto the above. Keep the pacing exactly as
   it is now (30 fps default, newest frame wins, 8 ms poll when nothing is
   pending; the earlier version spun at 100% CPU, do not regress this),
   the 100 ms resize debounce, the exit ordering (terminal restored before
   the host drops), and the tmux refusal (exit code 3) until the cell
   renderer exists. Add `--graphics auto|kitty` where `kitty` forces the
   Kitty path on any terminal that passed the graphics probe (kitty itself).

7. `docs/research/step4-results.md`: results note (format below).

## Acceptance checks

Run in a bare Ghostty window unless stated. Record each in the results note.

1. `cargo build` and `cargo clippy` with zero warnings.
2. `cargo run -- https://example.com`: URL bar on top, page below, status line
   at the bottom. `o`, type `news.ycombinator.com`, Enter loads it; `O` shows
   the current URL prefilled; Escape cancels. `q` exits and the shell is
   normal afterwards: typing works, mouse reporting is off, no stray images.
3. On Hacker News: click a story title, the page navigates; `H` returns;
   hovering a link shows `:hover` styling and, if OSC 22 was done, the
   pointer becomes a hand. Wheel scrolls.
4. On the local test page: click into the input and type `hello j k g` with
   spaces; the text appears and the page does not scroll. Click on the body;
   `j` scrolls. Report the handled-status values observed.
5. Key release: a local test page with JavaScript that lists `keydown` and
   `keyup` events shows both for letters, Enter, Tab, Backspace and Shift.
6. Idle CPU on a still page stays low with ratatui in the loop (report the
   number), and the page area is not redrawn by ratatui between frames
   (check with a debug counter or by observing no flicker of the image).
7. Resize still works. Under tmux, still refused with exit code 3.
   Ctrl-C mid-scroll and `SERGHO_PANIC_TEST=1` both restore the terminal
   including the keyboard flags.
8. `cargo run -- https://example.com --screenshot /tmp/e.png` still works.

## Constraints

- Do not commit. The project owner writes all commit messages.
- Do not add diesel or the cell fallback renderer; define the trait only.
- Do not touch `tools/kitty-probe`, `docs/research/*.md` (other than your
  results note), or `docs/PLAN.md`.
- Keep the `js_jit` Servo feature.
- Do not spawn sub-agents.
- Only `q=2` on Kitty graphics commands after the startup probe.
- Log to a file (`--log PATH`) never to stdout or stderr while the alternate
  screen is active.
- Prefer small modules: `ui.rs`, `input.rs`, `term/render.rs`; keep
  `servo_host.rs` changes to the new hooks (`send_key_event`,
  `take_handled`, focus/blur, cursor, forward).

## Results note format

Append to `docs/research/step4-results.md`:

- date, Ghostty version, crossterm and ratatui versions
- each acceptance check: pass or fail with numbers and error text
- handled-status semantics: the exact values Servo returned for keys typed
  into an input versus on the body, and whether two-tier dispatch shipped or
  the explicit-mode fallback
- Kitty keyboard through crossterm: did release and repeat events arrive as
  documented, any parsing surprises
- mouse: which mode shipped, what crossterm did with mode 1016
- ratatui and placeholders: width handling, whether the diff ever touched
  the page area
- anything in the research docs or PLAN.md that turned out wrong
- open questions for the cell fallback renderer task

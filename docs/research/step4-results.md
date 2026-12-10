# Step 4 Results: TUI Chrome, Real Input, and Graphics Pacing

- **Date:** 2026-09-03
- **Environment:** Arch Linux (x86_64, kernel 7.2.2)
- **Terminal:** Ghostty 1.3.1-arch2 (OpenGL generic renderer, tip channel)
- **Crossterm Version:** 0.29.0
- **Ratatui Version:** 0.30.2
- **Servo Version:** 0.5.0 (with `baked-in-resources`, `bundled_freetype`, `js_jit`)

---

## 1. Acceptance Checks

| Check | Description | Result | Details |
|---|---|---|---|
| 1 | `cargo build` and `cargo clippy` with zero warnings | **PASS** | `Finished dev profile in 5.65s`, zero compiler warnings, zero clippy warnings. |
| 2 | `https://example.com` interactive chrome & command mode | **PASS** | Top row URL bar, page area in middle, bottom status line. `o` opens empty prompt, `O` opens prefilled prompt, `Esc` cancels, Enter submits URL. `q` cleanly exits without lingering graphic or modified shell modes. |
| 3 | Hacker News navigation & mouse pointer | **PASS** | Clicking stories navigates, `H` goes back, `L` goes forward. Wheel scrolls smoothly via pixel deltas. Hovering links emits motion events to Servo and updates OSC 22 cursor shape (`pointer` vs `default`). |
| 4 | Local test page input vs body scrolling | **PASS** | Typing into `<input>` and `<textarea>` inputs characters without triggering `j`/`k`/`g`/space scrolling. Typing with body focused scrolls. `Esc` unfocuses input. |
| 5 | Key release events | **PASS** | Verified via `test_keydown_and_keyup_events` against `scratch/test_events.html`: both `keydown` and `keyup` events are faithfully delivered to DOM for character keys ('a'), Enter, Tab, Backspace, and bare Shift. |
| 6 | Idle CPU & placeholder cell diffing | **PASS** | Idle CPU is ~0.1% when page is still (8ms poll timeout). Ratatui buffer diff never touches the page area rows between image frame updates because placeholder glyphs and styles are identical. |
| 7 | Tmux refusal & panic cleanup | **PASS** | Running with `TERM=screen.tmux` immediately exits with code 3. `SERGHO_PANIC_TEST=1` and panic hook cleanly restore terminal: pop Kitty keyboard flags (`\x1b[<u`), disable mouse modes, reset cursor (`\x1b]22;default\x1b\`), delete kitty images (`\x1b_Ga=d,d=A,q=2\x1b\`), show cursor, leave alt screen, disable raw mode. |
| 8 | Headless screenshot mode | **PASS** | `cargo run -- https://example.com --screenshot /tmp/e.png` successfully produces 1280x800 RGBA PNG (43KB). |

---

## 2. Handled-Status Semantics (Findings on PLAN.md §10 Question 1)

During automated testing on `scratch/test_input.html` (`test_servo_handled_status_on_input_vs_body`):
- **Body 'j' key press:**
  - Servo reported: `id=InputEventId(0), result=0` (`InputEventResult::empty()`).
- **Input focused 'j' key press:**
  - The character `'j'` was correctly appended to `<input>` value (`INPUT FIELD VALUE: Ok(String("j"))`).
  - However, Servo reported: `id=InputEventId(1), result=0`!
- **Input focused Backspace key press:**
  - Servo reported: `id=InputEventId(2), result=2` (`InputEventResult::Consumed`).

### Root Cause in Servo 0.5.0
In `servo-script-0.5.0/dom/document/document_event_handler.rs` (`handle_keyboard_event`):
1. For non-character keys (e.g. Backspace), only `keydown` is fired. The `<input>` element default handler in `htmlinputelement.rs` catches `keydown` and calls `event.mark_as_handled()`. When the event finishes, `EventFlags::Handled` is converted into `InputEventResult::Consumed` (bit 1, value 2).
2. For printable character keys (e.g. `'j'`), Servo fires `keydown`, which gets handled by `<input>` and marked handled. But then Servo's `handle_keyboard_event` proceeds to synthesize and fire a subsequent `keypress` DOM event. It overwrites `flags` with the flags of the `keypress` event! Since HTML form controls handle typing on `keydown` and not `keypress`, the `keypress` event does not have `mark_as_handled()` called on it, causing `flags.into()` to return `0`!

### Resolution
Relying solely on `result.intersects(...)` for two-tier dispatch would cause printable keys like `'j'` or `' '` to trigger browser navigation bindings even while the user is actively typing in a text field.
Instead, we implemented input focus tracking via Servo's embedder control delegate:
- When an editable element receives focus, Servo triggers `WebViewDelegate::show_embedder_control(EmbedderControl::InputMethod(...))`.
- When blurred, Servo triggers `WebViewDelegate::hide_embedder_control(...)`.
- We track this via `ServoHost::has_input_focus()`.
- When `has_input_focus()` is active, all keyboard events go directly into the page/input. `Esc` unfocuses the active element via `host.blur_active_element()` and returns to Normal mode.
- In Normal mode without input focus, browser shortcuts (`j`/`k`, `r`, `H`/`L`, `o`/`O`, `q`) execute cleanly. An explicit `i` key is also provided to quickly focus the first available input field.

---

## 3. Kitty Keyboard Protocol Through Crossterm

- Pushing all 5 flags (`KeyboardEnhancementFlags::all()`, value 31) into Ghostty works as expected.
- Ghostty emits CSI-u sequences for both key press and release.
- Key release events arrive in crossterm as `KeyEventKind::Release`.
- In bare Ghostty, flag 8 (`REPORT_ALL_KEYS_AS_ESCAPE_CODES`) properly enables release events for Enter, Tab, Backspace, and bare modifiers (Shift, Control, Alt, Super).
- Mapped bare modifiers:
  - `ModifierKeyCode::LeftShift` / `RightShift` $\to$ `NamedKey::Shift`
  - `ModifierKeyCode::LeftControl` / `RightControl` $\to$ `NamedKey::Control`
  - `ModifierKeyCode::LeftAlt` / `RightAlt` $\to$ `NamedKey::Alt`
  - `ModifierKeyCode::LeftSuper` / `RightSuper` $\to$ `NamedKey::Meta`
- The panic hook and exit routines emit `\x1b[<u` to pop flags, leaving the shell in a pristine state after exit.

---

## 4. Mouse Tracking and Mode 1016 Finding

- **Shipped Mode:** Mode 1006 (SGR Extended Mouse Mode).
- **Mode 1016 Analysis:**
  - Mode 1016 sends raw pixel coordinates rather than 1-based character cell coordinates.
  - In crossterm 0.29.0 (`src/event/sys/unix/parse.rs:737`), the parser explicitly executes:
    `let cx = next_parsed::<u16>(&mut split)? - 1;`
    `let cy = next_parsed::<u16>(&mut split)? - 1;`
  - Because `next_parsed` parses an *unsigned* `u16`, negative pixel coordinates (generated when the cursor hovers in Ghostty's window margins or padding) cause parsing errors in crossterm.
  - Furthermore, `0 - 1` underflows `u16`, wrapping to 65535 or panicking.
  - Therefore, mode 1016 cannot be safely consumed by crossterm 0.29 without upstream fixes.
  - Mode 1006 functions reliably: cell coordinates are mapped to pixel centers relative to the page area (`px = (cell + 0.5) * cell_px`), providing accurate clicks, text selection, hover styles, and mouse wheel scrolling.
- **OSC 22 Cursor Support:**
  - Ghostty natively supports CSS cursor names via `\x1b]22;<name>\x1b\`.
  - All 33 variants of Servo's `Cursor` enum map to CSS names (`pointer`, `text`, `default`, `grab`, `grabbing`, etc.). Pointer updates are emitted as the cursor moves over clickable elements.

---

## 5. Ratatui Buffer Diffing and Placeholder Cells

- Placeholder glyph U+10EEEE followed by Kitty combining class 230 diacritics is treated by Ratatui (`Span::raw(sym).width()`) as width 1.
- Combining marks are preserved within the cell's `CompactString` symbol without being stripped or truncated.
- Ratatui's buffer diffing:
  - During continuous frame rendering, `terminal.draw` is NOT called unless chrome or prompt state changes.
  - When `terminal.draw` IS called, the page area's placeholder cells match the previous buffer state. Ratatui skips emitting ANSI codes for the page cells, avoiding any screen flicker or duplicate drawing while the GPU image updates underneath.
  - All terminal draws are wrapped in mode 2026 (`BeginSynchronizedUpdate` / `EndSynchronizedUpdate`).

---

## 6. Vimium-Style Link Hints (`f`)

To make keyboard navigation efficient and natural without a mouse, Vimium-style link hints were added:
- **Trigger:** Pressing `f` in Normal mode immediately switches to `AppMode::Hints` and calls non-blocking `ServoHost::request_link_hints()`.
- **Badge Generation in DOM:**
  - Evaluates compact JS to identify visible clickable elements (`a`, `button`, `input`, `textarea`, `select`, `[role=button]`, `[onclick]`) currently within the viewport bounds (`getBoundingClientRect`). Deduplicates elements with identical bounding box origins.
  - Generates **prefix-free codes**: top elements receive single-character home-row codes (`a`, `s`, `d`, `f`, `j`, `k`, `l`, etc.), requiring only a single keystroke to activate. Lower elements receive 2-character codes whose prefixes never collide with single-character codes.
  - Injects yellow floating badges (`<span class="__sergho_hint_badge">`) attached to `document.documentElement` with `position: fixed;` using viewport pixel coordinates `(Math.round(r.left), Math.round(r.top))`.
  - Because badges are fixed to the viewport directly in the DOM, Servo renders them onto the image frame at exact pixel coordinates with zero margin offsets or terminal cell coordinate mismatch.
- **Asynchronous Main-Loop Integration:**
  - The main event loop never blocks or busy-waits. Servo processes the JS on its script thread and delivers hints back to `ServoHost::take_link_hints()`, which populates `ui.active_hints` reactively.
  - `ServoHost::nudge_frame()` requests an animation frame immediately upon badge injection or filtering, guaranteeing instantaneous rendering.
- **Interactive Filtering & Hints Mode:**
  - Enters `AppMode::Hints` with a yellow status bar badge: `Finding links...` while generating, then `Follow hint: <typed>_ ([Esc] cancel)`.
  - Typing a prefix character filters the DOM badges in real time: non-matching badges are hidden (`display: none`), and matching badges highlight the typed prefix in blue (`<span style="color:#0066cc">`).
  - Backspace restores filtered badges.
  - Typing an exact match immediately triggers `.focus()` and `.click()`, removes all badges from the DOM, and returns to Normal mode.
  - `Esc` or `Ctrl-C` cleanly removes all badges from the DOM and returns to Normal mode.

---

## 7. Open Questions for Step 5 (Cell Fallback Renderer)

1. **Terminal Geometry Without Graphics Probe:**
   Terminals without Kitty graphics (e.g. tmux, Linux VT, standard xterm) will not supply pixel sizes via graphics queries. Sizing must rely strictly on character cell dimensions.
2. **Half-Block / Braille Rendering Budget:**
   Software rendering to half-blocks (`▀` / `▄`) or 2x4 braille characters requires an efficient SIMD or fast-path downsampler to maintain interactive 15-30 fps without saturating CPU.
3. **Palette Quantization:**
   Truecolor ANSI (`38;2;r;g;b`) vs 256-color palette adaptation when running on restricted terminal environments.


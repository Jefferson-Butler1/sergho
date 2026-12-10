# Task: visual mode, vim `V` for web pages (PLAN.md milestone 2)

You are working in the `sergho` repo, a terminal web browser that embeds Servo.
The app has normal, command and hints modes (`src/input.rs`, `src/ui.rs`) and
drives the page through JavaScript for link hints (`src/servo_host.rs`,
`request_link_hints` and friends). This task adds a block-wise visual mode:
select paragraphs with vim keys, see the selection highlighted in the page,
yank it to the system clipboard.

Read first:

1. `docs/PLAN.md` section 4, "Visual mode": the investigated design and the
   Servo facts it rests on (Selection API present, selections painted by
   layout, `::selection` styling supported).
2. `docs/research/ghostty-terminal.md` table 6d for OSC 52 (clipboard write is
   allowed by default; read is user-gated and may never answer).
3. The code: `src/input.rs` (mode dispatch, two-tier bindings, `is_bound`),
   `src/ui.rs` (`AppMode`, status line), `src/servo_host.rs` (link hints as
   the model for page-side JavaScript helpers, `evaluate_javascript`,
   `nudge_frame`), `src/app.rs` (loop, `apply_action`).
4. Servo sources for the API you will call: `servo-script-0.5.0/dom/selection.rs`
   in `~/.cargo/registry/src/*/` (`SelectAllChildren`, `SetBaseAndExtent`,
   `Extend`, `Collapse`, `RemoveAllRanges`, `Stringifier`, `ContainsNode`).

## Behaviour

- `V` in normal mode (no editable focus) enters visual mode. Initial cursor
  block: the block under the last mouse position if there is one, else the
  first block whose rect intersects the viewport, scanning from the top.
  Anchor = cursor.
- Blocks: leaf-most visible block-level text containers in document order:
  `p, li, h1..h6, pre, blockquote, td, th, dt, dd, figcaption, summary`, plus
  `div, section, article, main, aside` that have direct non-whitespace text
  children. Skip elements with no rendered text, zero-size rects, or
  `visibility: hidden`. Skip our own hint badges.
- Keys in visual mode: `j`/Down and `k`/Up move the cursor block by one;
  `J`/`K` by five; `gg` first block, `G` last block; `o` swaps anchor and
  cursor; `y` yanks and exits; `Esc`, `V` and Ctrl-C exit and clear the
  selection. Everything else is ignored (never sent to the page).
- Selection is applied with the real API so Servo paints it:
  `getSelection().setBaseAndExtent(first, 0, last, last.childNodes.length)`
  where first and last are the anchor and cursor ordered by document
  position. The cursor block is kept visible with
  `scrollIntoView({block: "nearest"})`, then `nudge_frame()`.
- Yank: `getSelection().toString()`, trimmed of trailing whitespace, written
  as `OSC 52 ; c ; <base64> ST` to the terminal. Status line shows
  "Yanked N characters" (or "N lines"). Cap the payload at 1 MiB and say so
  in the status if truncated.
- Status line in visual mode: `-- VISUAL -- block 12 of 87 (3 selected)`
  with a short text preview of the cursor block.
- Leaving the mode calls `removeAllRanges()`. Any navigation (URL change)
  leaves the mode and drops page-side state.

## Deliverables

1. `src/servo_host.rs`: a `visual` helper family mirroring link hints:
   `visual_enter(mouse_pos)`, `visual_move(delta)`, `visual_jump(first|last)`,
   `visual_swap()`, `visual_yank()`, `visual_exit()`. Page-side state lives in
   `window.__sergho_visual` (block list, anchor, cursor) created on enter.
   Each call is one `evaluate_javascript` returning a small JSON string with
   `{anchor, cursor, count, preview}` (or the yanked text), delivered back
   through a pending slot like `take_link_hints`. Put the JavaScript in
   `src/js/visual.js` and `include_str!` it; keep it self-contained and
   idempotent (re-entering must not duplicate state).
2. `src/input.rs`: `AppMode::Visual` handling, `V` binding added to
   `is_bound` (it goes through two-tier dispatch like the others), and the
   key table above.
3. `src/term/mod.rs`: `Session::write_clipboard(&str)` emitting OSC 52 with
   base64, chunk-free (one sequence), no reads.
4. `src/ui.rs`: visual status rendering and preview truncation by width.
5. Tests: a headless unit test in `servo_host.rs` (pattern: the existing
   handled-status test) that loads `tests/fixtures/visual.html` with a dozen
   blocks, enters visual mode, moves down twice, and checks that `count` is 3
   and `visual_yank` returns the concatenated text of blocks 1 to 3. Move the
   existing `scratch/*.html` pages into `tests/fixtures/` while you are
   there and fix the paths.
6. `docs/research/step7-results.md`: results note.

## Acceptance checks

1. `cargo build`, `cargo clippy`, `cargo test` clean.
2. On Hacker News in a bare Ghostty window: `V`, then `j` a few times, the
   story rows highlight progressively; `y` puts their text on the system
   clipboard (paste it into another window to confirm); the status line
   reads as specified.
3. On a long article (a Wikipedia page): `V`, `G` jumps to the last block and
   the page scrolls there; `o` then `gg` extends back to the top; `Esc`
   clears the highlight and returns to normal mode.
4. Mouse hover over a paragraph then `V` starts on that paragraph.
5. Idle CPU unchanged; no redraw storm from visual mode.
6. Navigation while in visual mode (click a link with the mouse, or `o`)
   exits the mode cleanly with no leftover highlight on the new page.

## Constraints

- Do not commit. The project owner writes all commit messages.
- Do not touch `docs/PLAN.md`, `docs/research/*.md` other than your results
  note, or `tools/kitty-probe`.
- Keep the `js_jit` Servo feature. Do not spawn sub-agents.
- Never block the loop waiting for JavaScript results; everything arrives via
  `pump()` like link hints.
- No new crates; `base64` is already a dependency.

## Results note format

Append to `docs/research/step7-results.md`: date; how Servo painted the
selection (colour, any glitches across block boundaries or inside `pre`);
which block heuristics needed tuning on Hacker News and Wikipedia; OSC 52
size limits observed; anything in the plan's design that turned out wrong;
open questions (character-wise `v`, word motions, follow-link from selection).

# sergho — Terminal-side research: Ghostty 1.3.x as a display target

**Date:** 2026-09-03
**Target env (all verified locally):** Arch Linux, kernel 7.2.2, sway/Wayland,
`ghostty 1.3.1-arch2` (channel `tip`, Zig 0.15.2, OpenGL renderer, GTK4/libadwaita),
`tmux 3.7c`, `rustc 1.98.1 (48a229cea 2026-09-01)`, `zig 0.16.0`.
Cell geometry on this machine: **10 x 20 px** at `font-family = Fira Code`, `font-size = 12`.

## Provenance of claims in this report

This report mixes three evidence classes. They are labelled inline:

- **[MEASURED]** — I ran it against the real `ghostty 1.3.1-arch2` binary in a bare
  Ghostty window on this machine. Raw probe transcripts are in
  `scratchpad/probe-out.txt`, `probe2-out.txt`, `probe3-out.txt`, `probe4-out.txt`,
  `probe5-out.txt`, `probe6-out.txt`, and the C oracles `oscprobe.c`, `osc99.c`,
  `keyprobe.c` (built against the *locally installed* `libghostty-vt` 1.3.1, i.e. the
  exact shipping version). This is the strongest evidence in the document.
- **[SOURCE]** — read out of `ghostty-org/ghostty` at the `v1.3.1` tag by a research
  sub-agent. URLs given.
- **[UNVERIFIED]** — I could not confirm it. Three of my six research sub-agents
  (performance/prior-art, Rust crate landscape, tmux) were killed by an API rate
  limit before reporting, so the sections that depended on external web research are
  thinner than intended and are marked accordingly. **Nothing in this report is
  guessed; where I have no evidence I say so.**

---

# TL;DR — recommendations (15 bullets)

1. **Use POSIX shared memory (`t=s`) as the primary transport. It works on Linux in
   Ghostty 1.3.1 and it is not close.** [MEASURED] A full 1920x1080 RGBA frame
   (8.29 MB) reached Ghostty and was acknowledged in **6.4 ms — 156 fps end-to-end**,
   versus 15.5 fps for zlib-over-PTY and **4.0 fps** for plain base64. At 1280x720 it
   was 347 fps. This single decision is the difference between a slideshow and a browser.
2. **Ghostty `shm_unlink()`s the object as soon as it reads it** [MEASURED — the object
   was gone from `/dev/shm` immediately after transfer]. So you must
   `shm_open`+`ftruncate`+write a **fresh** object every frame. Rotate 3-4 names
   (`/sergho-f0..f3`) to dodge the create/consume race. Producer-side cost was
   **6.1 ms/frame** at 1080p in Python; Rust will be faster.
3. **Send `f=32` (RGBA), never `f=24`.** [SOURCE] Ghostty's renderer converts everything
   to RGBA before GPU upload, so `f=24` pays an extra alloc + RGB→RGBA swizzle on every
   single frame. Servo already hands you RGBA.
4. **Use `q=2` (fully silent) on every per-frame command.** [SOURCE] Responses are
   written back through the PTY and Ghostty's outbound mailbox **blocks** when full — if
   you don't drain stdin you will deadlock your own renderer. Use `q=0` only for the
   one-shot capability probe.
5. **Do not put `a=T` in your frame loop.** [SOURCE, PR #13723] On 1.3.x, re-transmitting
   an image id does *not* clear its old placements, so a naive `a=T` loop appends one
   anonymous placement and leaks one tracked pin per frame. Instead: transmit with
   `a=t,i=1,q=2` each frame and create the placement **exactly once**. (My 500-frame RSS
   test [MEASURED] showed *no* resident-memory growth for any pattern, so the leak is
   pins/bookkeeping rather than pixel buffers — but honour the upstream fix anyway.)
6. **Prefer Unicode placeholders (`U=1`) for the placement.** [SOURCE + MEASURED] Fully
   implemented in 1.3.1 (`graphics_unicode.zig`), including the 3rd-diacritic high-byte
   image-id extension — I found the exact `warning(kitty_gfx): virtual placement with
   invalid high diacritic` string in the shipped binary. It is the only placement style
   that is future-proof against the 1.4.0 retransmit-clears-placements change, and the
   only one with any hope under tmux. Caveat: it letterboxes (preserves aspect) where
   normal placements stretch, and it forces a full Kitty state rebuild each frame.
7. **Get pixel geometry from `TIOCGWINSZ` and cross-check with `CSI 16 t`.** [MEASURED]
   Ghostty fills `ws_xpixel`/`ws_ypixel` correctly, and answers `CSI 14 t`, `CSI 16 t`,
   `CSI 18 t`. **But `window-padding-x/y` default to `2`**, so `ws_xpixel` is *not*
   always an exact multiple of the cell width (I measured 952 px across 95 cols of 10 px).
   **Size Servo's viewport as `cols * cell_w x rows * cell_h` using the cell size from
   `CSI 16 t`** — never from raw `ws_xpixel`.
8. **Enable mode 2048 (in-band resize) and delete your SIGWINCH plumbing.** [MEASURED]
   Supported, and enabling it *immediately* emits a report:
   `CSI 48 ; rows ; cols ; height_px ; width_px t` (I got `\e[48;88;95;1760;950t`). It
   arrives in-band on stdin, already carrying pixel dimensions — no ioctl, no signal
   handler, no race. Note its pixel numbers are the exact cell multiple (950), unlike
   `ws_xpixel` (952).
9. **All five Kitty keyboard flags work, and key *release* events are real.** [MEASURED]
   `CSI > 31 u` then `CSI ? u` returns `CSI ? 31 u`. Ghostty's own shipped key encoder
   emits `\e[97;1:3u` for release-of-`a`, and — critically for a browser — reports bare
   modifier keys: `\e[57441u` / `\e[57441;1:3u` for LeftShift press/release. This gives
   you genuine `keydown`/`keyup` for Servo.
10. **Mode 1016 (SGR-pixel mouse) is supported** [MEASURED, `DECRQM` → `;2$y` = recognised
    and reset]. Combine `1002`/`1003` motion + `1006` + `1016` for pixel-accurate mouse
    coordinates straight into Servo, with no cell-to-pixel guesswork.
11. **Hand-roll the Kitty graphics escape codes.** The protocol you actually need is
    about 200 lines: build an APC string, write it, done. Every candidate crate is
    oriented at static images and none is documented to support `t=s` shared memory,
    which is your entire performance story. (Crate landscape is thin here — see §4;
    that sub-agent died.)
12. **Animation frames (`a=f`/`a=a`/`a=c`) are NOT usable on 1.3.1.** [MEASURED — no
    response at all, even with `q=0` and an existing image; identical behaviour to a
    bogus `a=X`.] [SOURCE] `graphics_exec.zig` maps them to
    `"ERROR: unimplemented action"`. Animation landed in PR #13943 on 2026-08-21 and
    ships in **1.4.0**. So dirty-rect-via-frame-updates is off the table for now.
13. **For dirty rectangles today, use a fixed tile grid of separate image ids.** Create
    N placements once, then re-transmit only dirty tiles with `a=t,i=<tile>`. [MEASURED]
    16 tiles of 160x160 ran 23.8 fps raw / 88.2 fps zlib-L1. But note **full-frame shm
    beat every tiling scheme**, so tile only if you move to a non-shm transport.
14. **Sixel: not supported and never will be. iTerm2 inline images: not supported.**
    [MEASURED] `DECRQM ?80`/`?8452` → `;0$y` (unrecognised), DA1 = `\e[?62;22;52c` with
    no `4`, a raw sixel drew nothing, zero sixel strings in the binary. Ghostty's own OSC
    parser classifies `OSC 1337;File=` as `INVALID`. Don't build either path.
15. **Require bare Ghostty for graphics mode; ship a cell-based fallback for tmux.**
    [MEASURED] Under tmux 3.7c, `allow-passthrough` defaults to **off**; even with it on,
    `DECRQM 2048` and `DECRQM 1016` return `;0$y` (unavailable) and the Kitty keyboard
    query returns *nothing* — **no key-release events and no pixel mouse inside tmux**.
    The fallback is cheap: a full-screen truecolor half-block repaint of 95x88 cells ran
    at **241 fps / 77 MB/s** [MEASURED], and **Ghostty draws half-blocks, quadrants,
    sextants AND Unicode-16 octants from its internal sprite font** [MEASURED via
    `ghostty +show-face`], so a 2x4-octant renderer needs no special font and gives you
    an effective 380x216 pixel grid on a 190x54 cell window.

---

# 1. Ghostty 1.3.x protocol support

## 1a. Kitty graphics protocol

### Transfer mediums

| medium | status | notes |
|---|---|---|
| `t=d` direct/base64 | **works** [MEASURED] | The slow path. 33% base64 inflation + APC parse. |
| `t=f` file | **works** [MEASURED] | File is **NOT** deleted. Worked from `/tmp`, `$HOME/.cache`, and `/dev/shm`. |
| `t=t` temp file | **works, with two rules** [MEASURED] | Must live in a temp dir **and** the path must contain the literal substring `tty-graphics-protocol`, else `EINVAL: temporary file not named correctly`. Ghostty **deletes** the file. |
| `t=s` POSIX shm | **works on Linux** [MEASURED] | The recommended path. Ghostty **unlinks** the object after reading. |

`t=t` naming rule, measured verbatim:

```
t=t /tmp/sergho-plain.rgb                 -> EINVAL: temporary file not named correctly  (file kept)
t=t /tmp/tty-graphics-protocol-sergho.rgb -> OK   (file DELETED by ghostty)
t=t /tmp/sergho-tty-graphics-protocol.rgb -> OK   (file DELETED)
t=t /dev/shm/tty-graphics-protocol-x.rgb  -> OK   (file DELETED)
t=f /tmp/sergho-plain2.rgb                -> OK   (file kept)
t=f ~/.cache/sergho-f.rgb       -> OK   (file kept)
t=f /dev/shm/sergho-f.rgb                 -> OK   (file kept)
```

**Shared memory — the key question, answered.** [MEASURED] A 4x4 RGB image transferred via
`shm_open`-created object returned `\e_Gi=204;OK\e\\`, a follow-up `a=q` on the same id
also returned `OK`, and `/dev/shm/sergho-probe-shm` **no longer existed** afterwards.

[SOURCE] `graphics_image.zig` `readSharedMemory`
(https://github.com/ghostty-org/ghostty/blob/v1.3.1/src/terminal/kitty/graphics_image.zig#L108)
gates only on two compile-time conditions:

```zig
if (comptime builtin.target.os.tag == .windows) return error.UnsupportedMedium;
if (comptime !builtin.link_libc) return error.UnsupportedMedium;
```

Ghostty always links libc, so **shm is enabled on every real Linux and macOS build; only
Windows is excluded.** Added by PR #2064. The unlink is
`defer _ = std.c.shm_unlink(pathz);` — it runs even on failure paths and even for `a=q`
queries, which is why a query *consumes* the object. I confirmed `shm_open` and
`tty-graphics-protocol` both appear as strings in the shipped binary.

**Two `t=s` bugs specific to 1.3.x** [SOURCE, not independently tested by me]:
- `O=` (offset) > 0 yields a short buffer and then fails with `EINVAL`. **Always send `O=0`.**
- **`o=z` + `t=s` always fails** on 1.3.1 — `expected_size` is computed from the
  *uncompressed* dimensions and compared against the shm object's `stat` size. **Never
  compress an shm payload on 1.3.x.** (This costs nothing: shm has no wire overhead to
  compress away.)
- `fstat` size must be **>=** `w*h*bpp`; page-rounding is fine. Fixed on `main` via
  `sharedMemoryRange()` / PR #13630.

[SOURCE] Both `t=f` and `t=t` reject paths under `/proc/`, `/sys/`, `/dev/` (except
`/dev/shm/`), copied from kitty. `t=t` additionally requires the temp-dir + substring
rules above — I found both error strings in the binary:
`EINVAL: temporary file not in temp dir`, `EINVAL: temporary file not named correctly`.
Also [SOURCE] on 1.3.x an exact `S=` on a file medium fails with `StreamTooLong`
(PR #13892) — **omit `S=` for file mediums**.

### Formats

[MEASURED] `f=24` (RGB), `f=32` (RGBA, and the default when `f` is omitted) and `f=100`
(PNG) all returned `OK`. [SOURCE] Anything else → `error.InvalidFormat`; there is no
grayscale over the wire (internal `.gray`/`.gray_alpha` exist only as PNG decode targets).
PNG decoding uses **wuffs**. For raw formats `s=`/`v=` are mandatory and `data.len` must
equal `w*h*bpp` *exactly*.

**Perf-relevant** [SOURCE]: `src/renderer/image.zig` converts everything to RGBA before GPU
upload, so `f=24` costs an extra allocation + `wuffs.swizzle.rgbToRgba` per frame. **Use `f=32`.**

### Compression (`o=z`)

[MEASURED] `o=z` with zlib-compressed RGBA returned `OK` and was the best *PTY-based*
transport by a wide margin. [SOURCE] It is zlib/deflate only; decompressed output is capped
at **400 MiB**; decompression happens in `complete()`, i.e. after all chunks are
accumulated — so you compress the whole buffer once and then chunk the compressed base64.

Realistic compression ratios I measured on a synthetic-but-representative web page frame
(white bg, dark text runs, colour blocks, one noisy photo region occupying 1/9 of the area):

| | 1280x720 (3.69 MB) | 1920x1080 (8.29 MB) |
|---|---|---|
| zlib L1 | 589,072 B (**16.0%**), 17.6 ms | 1,358,871 B (**16.4%**), 34.9 ms |
| zlib L3 | 570,005 B (15.5%), 22.5 ms | 1,312,138 B (15.8%), 46.7 ms |
| zlib L6 | 549,372 B (14.9%), 36.5 ms | 1,264,677 B (15.3%), 72.9 ms |
| zlib L9 | 544,083 B (14.8%), **163.3 ms** | 1,256,079 B (15.1%), **320.6 ms** |
| PNG-equivalent (filter0 + L6) | 550,628 B (14.9%), 31.0 ms | 1,267,752 B (15.3%), 76.4 ms |

(Encode times are C zlib via Python, so they are representative of zlib-class performance;
`libdeflate` at level 1 should beat these materially in Rust.)

**Takeaway: L1 gets you 84% of the size reduction for 1/2 to 1/10 the CPU of L6/L9. Levels
above 3 are not worth it. PNG buys nothing over raw zlib — same size, more CPU.**

> Caution: an earlier benchmark of mine used a flat repetitive frame and reported a
> ludicrous 0.6% ratio. That number is wrong for real content. The ~15-16% figures above
> are the ones to plan with.

### Chunked transfers

[MEASURED] `m=1`/`m=0` chunking works (`\e_Gi=206;OK\e\\`). [SOURCE] Important gotcha:
**`m=` is honoured only for `t=d`** and deliberately ignored for `f`/`t`/`s` (matching
kitty; mpv relies on it). There is no per-chunk size limit — Ghostty uses an `ArrayList`
specifically so it can exceed the spec's implied 4096-byte suggestion. Each chunk's base64
is decoded independently, so **each chunk's base64 length must be a multiple of 4** (I used
4096-byte chunks). Non-final chunks never produce a response. Only one in-flight chunked
load per screen. Total accumulated data is capped at 400 MiB.

### Placement, scaling, z-index

[SOURCE] Parsed and honoured in 1.3.1: `i`, `I`, `p`, `x,y,w,h` (source crop), `X,Y` (cell
pixel offsets), `c`/`r` (columns/rows — **this is scale-to-cell-box**), `C` (cursor
movement), `z` (signed i32 z-index; negative renders below text), `U=1`.
**`P`, `Q`, `H`, `V` (relative placements) are parsed and then silently discarded** in
1.3.1 — implemented later by PR #13939, so not available to you.

Scaling semantics [SOURCE, `Placement.calculatedSize`]:
- neither `c` nor `r` → native pixel size, no scaling
- both `c` and `r` → destination is `c*cell_w x r*cell_h`, **stretched, aspect ratio NOT preserved**
- only one of them → the other is derived from aspect ratio
- cell size internally is `width_px / cols` (**integer division** — sub-pixel cells truncate)
- there are **no** newer kitty scaling keys in 1.3.1 beyond these

### Unicode placeholders (`U=1`)

**Fully implemented in 1.3.1.** [SOURCE] `src/terminal/kitty/graphics_unicode.zig`,
`placeholder = 0x10EEEE`. [MEASURED] `a=T,U=1,...` returned `OK`, and the shipped binary
contains all three diacritic-validation warnings:

```
warning(kitty_gfx): virtual placement with invalid row diacritic cp=
warning(kitty_gfx): virtual placement with invalid col diacritic cp=
warning(kitty_gfx): virtual placement with invalid high diacritic cp=
EINVAL: virtual placement cannot refer to a parent
```

The presence of the **high** diacritic warning is direct evidence that the 32-bit-image-id
extension (3rd diacritic = high 8 bits) is implemented, not just the 24-bit fg-colour form.

Encoding rules [SOURCE]:
- image id low 24 bits ← **foreground colour** (palette index used directly, or `(r<<16)|(g<<8)|b`)
- placement id ← **underline colour**, same 24-bit encoding (0 = none)
- 1st diacritic = row, 2nd = column, 3rd = high 8 bits of image id; extra diacritics ignored;
  invalid diacritics treated as absent
- **height is always 1 row per run** — a multi-row image is one run per row
- virtual placements **preserve aspect ratio and letterbox/centre** inside the `c x r` grid
  (differs from normal placements, which stretch), and they **ignore** `x,y,w,h` crop and `X,Y`
- errors: `PlacementMissingPlacement` if you print placeholders before creating the `U=1`
  placement; `PlacementGridOutOfBounds`
- **cost**: virtual placements make `kittyRequiresUpdate` return true every frame, forcing a
  full Kitty state rebuild (geometry only — image data is deduped by `transmit_time`)

### Deletion (`a=d`)

[SOURCE] All kitty variants are parsed — `a/A`, `i/I`, `n/N`, `c/C`, `f/F`, `p/P`, `q/Q`,
`r/R`, `x/X`, `y/Y`, `z/Z`; lowercase = placements only, uppercase = also free image data.
[MEASURED] `a=d` **never** sends a success response at any quiet level (all nine variants I
tried returned zero bytes) — do not wait on a reply.

1.3.1 delete bugs [SOURCE]:
- 🔴 **`d=r`/`d=R` deletes everything** — the range check uses `or` where it should use
  `and` (`graphics_storage.zig:412`). Fixed by PR #13932. **Avoid range deletes on 1.3.x.**
- `d=f`/`d=F` is a silent no-op ("we don't support animation frames yet")
- hash-map iterator invalidation in the `d=a`/`d=A` path — issue #12806
- `d=p`/`d=c` column maths wrong for multi-row placements — PR #13652

### Animation — unusable on 1.3.1

[MEASURED] This is worth quoting exactly, because it is a load-bearing negative result. With
`q=0` (verbose) and a **known-existing** image `i=800`:

```
a=t i=800                          -> \e_Gi=800;OK\e\\      (image exists)
a=f (q=0, image EXISTS)            -> (no bytes)
a=f (q=0, image MISSING i=899)     -> (no bytes)
a=a (q=0)                          -> (no bytes)
a=c compose (q=0)                  -> (no bytes)
a=X bogus action (q=0)             -> (no bytes)
```

Animation commands behave **identically to a syntactically invalid action** — silently
dropped. There are also **zero** kitty-animation strings in the shipped binary.

[SOURCE] `graphics_exec.zig:71` maps `.transmit_animation_frame`, `.control_animation` and
`.compose_animation` to `.{ .message = "ERROR: unimplemented action" }`
(https://github.com/ghostty-org/ghostty/blob/v1.3.1/src/terminal/kitty/graphics_exec.zig#L71).

> **Discrepancy worth noting:** source says it returns an error *message*; I measured *no
> bytes*. The likely explanation is that these commands fail earlier, at parse, in this
> build (a parse error is logged and dropped with no response). Either way the operational
> conclusion is identical and certain: **`a=f` frame updates cannot be used on 1.3.1.**

Animation shipped in PR #13943 (merged 2026-08-21) → **1.4.0**. Revisit dirty-rect-via-frames
after that release.

### Querying and runtime feature detection

[MEASURED] The standard probe works:

```
send:  \e_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\e\\
reply: \e_Gi=31;OK\e\\
```

[SOURCE] `a=q` **requires a nonzero `i=`** — with `i=0` you get no bytes at all, because
`Response.encode` emits nothing when both id and image number are zero. And [SOURCE +
MEASURED] **`a=q` does not validate the payload on 1.3.1** — it never calls `complete()`, so
it neither decodes nor length-checks. I confirmed this: `a=q` with `s=100000,v=100000`
returned `OK` despite the real 10000x10000 limit. Treat `a=q` as "the medium is understood",
not "this image would load". Fixed by PR #13896.

Also [SOURCE]: if `image-storage-limit=0`, `execute()` returns early for *everything*
including queries, so the probe correctly reports "unsupported" when a user disables images.

**Recommended detection sequence** (probe + a sequence you know is always answered, so you
can bound the wait):

```
\e_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\e\\   \e[c
```

If DA1 (`\e[?62;22;52c` on Ghostty) arrives with no preceding APC reply, there is no Kitty
graphics support. **Do not rely on DA1 alone** — Ghostty's DA1 carries no graphics indicator.

### Responses and quiet levels

[SOURCE] `graphics_exec.zig:78`:

```zig
.no       => if (resp.empty()) null else resp,   // q=0: OK + errors
.ok       => if (resp.ok())   null else resp,    // q=1: errors only
.failures => null,                               // q=2: nothing, ever
```

Additional silence rules: auto-assigned ids (no `i=`/`I=`) never respond even at `q=0`;
non-final chunks never respond; `a=d` never responds on success; a **parse error produces no
response at any quiet level**.

**Why `q=2` matters for sergho** [SOURCE]: responses go out via
`messageWriter` → `termio_mailbox.send(...)`, and `Mailbox.send` **blocks** when the mailbox
is full. If sergho never reads its own stdin, the PTY fills, the mailbox fills, and
Ghostty's terminal-stream thread stalls — a self-inflicted deadlock. My benchmarks used
`q=0` *and* drained every reply, deliberately, to measure round-trip completion. **Production
code should use `q=2` and read nothing back.**

Full error-string set found in the shipped binary:
`ENOMEM: out of memory`, `EINVAL: internal error`, `EINVAL: invalid data`,
`EINVAL: decompression failed`, `EINVAL: file path too long`,
`EINVAL: temporary file not in temp dir`, `EINVAL: temporary file not named correctly`,
`EINVAL: unsupported format`, `EINVAL: unsupported medium`,
`EINVAL: unsupported pixel depth`, `EINVAL: dimensions required`,
`EINVAL: dimensions too large`, `EINVAL: image ID and number are mutually exclusive`,
`EINVAL: image ID or number required`, `EINVAL: virtual placement cannot refer to a parent`.

### Memory limits and eviction

[MEASURED] `ghostty +show-config --default | grep image` gives exactly:

```
image-storage-limit = 320000000
```

[SOURCE] `ImageStorage.total_limit = 320 * 1000 * 1000`, config max 4 GiB, documented as
**per terminal screen** — and since primary and alternate screens are tracked separately,
**the effective limit per surface is double**. `limit == 0` disables the entire protocol
including queries.

Over-limit behaviour [SOURCE]: a single image larger than the limit → immediate `ENOMEM`;
otherwise `evictImage()` runs first. **Eviction policy is unplaced-images-first, then oldest
`transmit_time` first, then lowest id.** I confirmed the eviction machinery ships, from
binary strings:

```
info(kitty_gfx): evicting images to lower limit, evicting=
info(kitty_gfx): evicting image id= bytes=
warning(kitty_gfx): failed to evict enough images for required bytes
info(kitty_gfx): evicting images to make space for
```

Hard caps [SOURCE]: **max dimensions 10000 x 10000** (`EINVAL: dimensions too large`), max
single accumulated payload **400 MiB**. A 4K RGBA frame is ~33 MB, so you get ~9 live frames
before eviction — irrelevant if you reuse one image id, which you should.

### Other 1.3.x bugs that matter to a frame streamer

[SOURCE] Upstream opened meta-issue #8272 and landed ~15 fixes in Aug 2026; PR #13630's
author notes it will be "part of a security advisory in 1.4.0 since these patch issues
related to overflows, DoS, unbounded memory allocation". **All of these are present in
1.3.1.** Ranked for sergho:

1. 🔴 **Re-transmitting an image id does not clear its placements** (PR #13723). A naive
   `a=T` frame loop adds an anonymous placement + leaks a tracked pin *per frame*. See TL;DR #5.
2. 🔴 **Re-issuing `a=p` with the same external `p=` leaks a tracked pin** —
   `graphics_storage.zig:181` does `getOrPut` then overwrites without `deinit()`. So
   **create your placement once and never re-issue it.**
3. 🔴 `d=r`/`d=R` deletes everything.
4. 🟠 `t=s` + `O>0` short-reads; `t=s` + `o=z` always fails.
5. 🟠 `t=f`/`t=t` with an exact `S=` fails.
6. 🟠 `a=q` doesn't validate (false-positive `OK`).
7. 🟡 `X=`/`Y=` offsets not clamped to cell bounds (PR #13891); source rect not intersected
   with image bounds before sizing (PR #13890); images not clipped within scroll margins
   (PR #13935 / issue #4323).
8. 🟡 Auto-assigned image ids start at `2147483647` and wrap; upstream comment admits
   "collisions are not gracefully handled". **Always set `i=` explicitly.**

**My own leak check** [MEASURED]: I streamed 500 frames of 640x360 RGBA through three
patterns and sampled Ghostty's `VmRSS` every 100 frames:

```
Pattern A: a=T every frame, same i=1        -> 267900 kB, +0 kB after 500 frames
Pattern B: a=t every frame + one a=p        -> 267900 kB, +0 kB after 500 frames
Pattern C: a=T + explicit a=d,d=i per frame -> 267900 kB, +0 kB after 300 frames
```

No resident-memory growth in any pattern. So the PR #13723 leak is bookkeeping (placements
and tracked pins), not pixel buffers, and it did not blow up in 500 frames. **Still follow
the `a=t` + place-once pattern** — it is both correct today and forward-compatible with
1.4.0, where retransmit *will* clear placements.

## 1b. Sixel and iTerm2 inline images

**Sixel: not supported.** [MEASURED] Four independent confirmations:
- `DECRQM ?80` (DECSDM) → `\e[?80;0$y` and `DECRQM ?8452` → `\e[?8452;0$y` — mode value `0`
  means *not recognised* (contrast: every supported mode returned `1` or `2`)
- DA1 = `\e[?62;22;52c` — **no `4`**, i.e. no sixel advertised
- writing a real sixel (`\ePq#0;2;100;0;0#0~~~~~\e\\`) drew nothing and returned nothing
- `XTGETTCAP sixel` → **no reply at all**
- zero sixel strings in the shipped binary

[SOURCE] `src/terminal/dcs.zig` `tryHook` recognises only DCS `p` (tmux control mode),
DCS `+q` (XTGETTCAP) and DCS `$q` (DECRQSS); a bare DCS `q` falls through to `.ignore`.
This is a deliberate maintainer decision — discussion #2496 (mitchellh, 2024-11-22):
*"My stance for now is that Ghostty will not support sixels... there is a feature rich
future protocol that Ghostty already supports (the Kitty Graphics Protocol)."*
https://github.com/ghostty-org/ghostty/discussions/2496

**iTerm2 inline images (OSC 1337 `File=`): not supported.** [MEASURED] Two ways:
- writing `\e]1337;File=inline=1;width=1;height=1:iVBORw0KGgo=\a` produced nothing
- my C oracle against the shipped `libghostty-vt` classifies both
  `OSC 1337;File=inline=1:aGk=` and `OSC 1337;SetUserVar=...` as **`INVALID`**

[SOURCE] `src/terminal/osc/parsers/iterm2.zig` parses the `File` key then explicitly
rejects it; only `Copy` and `CurrentDir` are implemented. Request #13011 was closed
`not_planned`.

## 1c. Kitty keyboard protocol

[MEASURED] Live query round-trip:

```
CSI ? u                -> \e[?0u     (nothing enabled at startup)
CSI > 31 u  ; CSI ? u  -> \e[?31u    (ALL FIVE FLAGS ACTIVE)
```

`31 = 1|2|4|8|16`, so Ghostty 1.3.1 implements **all five**: disambiguate (1), report event
types (2), report alternate keys (4), report all keys as escape codes (8), report associated
text (16). Confirmed independently in the shipped `libghostty-vt` header
`/usr/include/ghostty/vt/key/encoder.h`:

```c
#define GHOSTTY_KITTY_KEY_DISAMBIGUATE       (1 << 0)
#define GHOSTTY_KITTY_KEY_REPORT_EVENTS      (1 << 1)
#define GHOSTTY_KITTY_KEY_REPORT_ALTERNATES  (1 << 2)
#define GHOSTTY_KITTY_KEY_REPORT_ALL         (1 << 3)
#define GHOSTTY_KITTY_KEY_REPORT_ASSOCIATED  (1 << 4)
#define GHOSTTY_KITTY_KEY_ALL (…all five…)
```

**Key release events are real.** I could not synthesise real keystrokes (no `wtype`/`ydotool`
installed, and I declined to move your mouse), so instead I drove **Ghostty's own shipped key
encoder** through its C API — this is the exact code path that generates the bytes Ghostty
sends. Results [MEASURED]:

```
flags = DISABLED (legacy):
  press 'a'                 -> "a"
  release 'a'               -> ""            (no release in legacy mode, as expected)
flags = DISAMBIGUATE (1):
  press 'a'                 -> "a"
  release 'a'               -> ""            (flag 1 alone gives no releases)
flags = DISAMBIGUATE|REPORT_EVENTS (3):
  press 'a'                 -> "a"
  repeat 'a'                -> "a"
  RELEASE 'a'               -> "\e[97;1:3u"  <-- event type 3 = release
flags = ALL (31):
  press 'a'                 -> "\e[97;;97u"  (associated text = 97)
  RELEASE 'a'               -> "\e[97;1:3u"
  press ctrl+a              -> "\e[97;5u"
  release ctrl+a            -> "\e[97;5:3u"
  press LeftShift alone     -> "\e[57441u"       <-- bare modifier reported
  release LeftShift alone   -> "\e[57441;1:3u"
```

**This is exactly what Servo needs**: distinct `keydown`/`keyup`, correct modifier state, and
*bare modifier keys* (essential for `Shift`-drag selection, `Ctrl`-click, etc.). Recommend
pushing `CSI > 31 u` on startup and `CSI < u` on exit (push/pop stack, so you restore the
outer app's state cleanly).

> One nuance [MEASURED]: with flags=3, a **repeat** encodes as plain `"a"` rather than
> `\e[97;1:2u`. Ghostty appears to fold repeat into the text-producing path. If sergho needs
> to distinguish auto-repeat from a fresh press, enable flag 8 (`REPORT_ALL_KEYS_AS_ESCAPE_CODES`)
> — with flags=31 press became `\e[97;;97u`, an escape code, so event types should then be
> distinguishable. **Verify this specific case empirically before relying on it.**

## 1d. Mouse

[MEASURED] `DECRQM` results — value `2` = *recognised and currently reset*, i.e. supported;
value `0` = not recognised. Ghostty clearly discriminates (it returned `0` for modes 80,
8452, 1042, 2001), so `2` is a reliable positive signal.

| mode | meaning | reply | verdict |
|---|---|---|---|
| 9 | X10 mouse | `\e[?9;2$y` | supported |
| 1000 | button tracking | `\e[?1000;2$y` | supported |
| 1002 | button-motion (drag) | `\e[?1002;2$y` | supported |
| 1003 | any-motion | `\e[?1003;2$y` | supported |
| 1004 | focus in/out | `\e[?1004;2$y` | supported |
| 1005 | UTF-8 mouse | `\e[?1005;2$y` | recognised (don't use) |
| 1006 | **SGR mouse** | `\e[?1006;2$y` | **supported** |
| 1015 | urxvt mouse | `\e[?1015;2$y` | recognised |
| 1016 | **SGR-PIXELS mouse** | `\e[?1016;2$y` | **supported** |
| 1007 | alt-screen scroll | `\e[?1007;1$y` | supported, **on by default** |

**Mode 1016 is supported** — this is a significant win. Enable `1002`+`1003`+`1006`+`1016`
and you receive mouse coordinates already in pixels, which map 1:1 onto Servo's viewport
with no cell arithmetic and no rounding error. Focus events (1004) are also available, and
terminfo exposes them as `fe`/`fd` (`\e[?1004h` / `\e[?1004l`).

**Mouse wheel: discrete only.** [MEASURED, partial] `mouse-scroll-multiplier` defaults to
`precision:1,discrete:3`, which distinguishes high-resolution (touchpad) from discrete
(notched wheel) input *sources*. I found no evidence Ghostty forwards fractional/pixel scroll
deltas to the application — the protocol has no encoding for it, and wheel events arrive as
buttons 4/5/6/7. **[UNVERIFIED]** whether `precision:` affects only Ghostty's own scrollback
scrolling or also the number of button events delivered to an app in mouse-reporting mode;
my sub-agent for this died. Plan for discrete wheel events and do your own smooth-scroll
integration in sergho — which is what you'd want anyway for browser kinetic scrolling.

Terminfo exposes `XM=\E[?1006;1000%?…` and `xm=\E[<%i%p3%d;%p1%d;%p2%d;%?%p4%tM%em%;` —
i.e. **1006 is discoverable from terminfo, but 1016 is not**; you must probe for it.

## 1e. Geometry: XTWINOPS, TIOCGWINSZ, and mode 2048

[MEASURED] XTWINOPS support is partial and exactly what you need:

| query | reply | verdict |
|---|---|---|
| `CSI 14 t` text area in px | `\e[4;1760;710t` | **answered** (height; width) |
| `CSI 16 t` cell size in px | `\e[6;20;10t` | **answered** (height=20; width=10) |
| `CSI 18 t` text area in cells | `\e[8;88;71t` | **answered** (rows; cols) |
| `CSI 15 t` screen size in px | (no reply) | not implemented |
| `CSI 19 t` screen size in cells | (no reply) | not implemented |
| `CSI 11 t` window state | (no reply) | not implemented |
| `CSI 13 t` window position | (no reply) | not implemented |

The window-manipulation ops (resize/move/raise) are absent, which is the correct security
posture and is consistent with Ghostty's design.

**`TIOCGWINSZ` carries pixel dimensions.** [MEASURED] In a bare Ghostty window:

```
TIOCGWINSZ rows=88 cols=71 ws_xpixel=710 ws_ypixel=1760  => cell = 10.000 x 20.000 px
```

**But beware padding.** In a differently-sized window I measured:

```
TIOCGWINSZ rows=88 cols=95 ws_xpixel=952 ws_ypixel=1762   (952 != 95*10, 1762 != 88*20)
```

The cause is `window-padding-x = 2` / `window-padding-y = 2` (Ghostty's defaults, confirmed
via `ghostty +show-config --default`). `ws_xpixel`/`ws_ypixel` include leftover padding
pixels. **Therefore: read the cell size from `CSI 16 t` (or `ws_xpixel/cols` rounded) and
compute Servo's viewport as `cols*cell_w x rows*cell_h`.** Never hand `ws_xpixel` straight
to Servo — you'd be off by a couple of pixels and your image would be scaled or clipped.

**Mode 2048 (in-band resize) is supported and is the best option.** [MEASURED]

```
DECRQM ?2048        -> \e[?2048;2$y            (supported)
send \e[?2048h      -> \e[48;88;95;1760;950t   (immediate report on enable!)
```

Format is `CSI 48 ; rows ; cols ; height_px ; width_px t`. Two things to note: it reports
*immediately* on enable (so it doubles as your initial geometry query, replacing `CSI 18 t` +
`CSI 16 t`), and its pixel figures are the **exact cell multiple** (950 = 95x10, 1760 = 88x20)
rather than the padded `ws_xpixel` of 952. That makes mode 2048 the single most convenient
and most correct geometry source. It arrives in-band on stdin alongside your key/mouse
events, so one `poll()` loop handles everything — no SIGWINCH handler, no self-pipe, no
ioctl race.

Mode 2048 is **not** in terminfo — probe-only.

## 1f. Synchronized output (mode 2026)

[MEASURED] `DECRQM ?2026` → `\e[?2026;2$y` — supported. It is also **visible in terminfo**:

```
Sync=\E[?2026%?%p1%{1}%-%tl%eh%;
```

and answerable via `XTGETTCAP Sync` (I got the hex-encoded capability string back). Wrap each
cell-renderer repaint in `\e[?2026h` … `\e[?2026l` to avoid tearing. [MEASURED] It costs
essentially nothing: 60 full-screen repaints ran at 241.4 fps with sync vs 248.6 fps without
(a ~3% difference, within noise for this test) — so **always use it** for the cell path.
For the graphics path it matters less, since a placement update is atomic from the
terminal's point of view. **[UNVERIFIED]** whether Ghostty applies a safety timeout to an
unterminated BSU (kitty and others do); don't leave BSU open across a blocking operation.

## 1g. OSC support — authoritative results

Because `libghostty-vt` 1.3.1 is installed on this machine (`/usr/lib/libghostty-vt.so.0.1.0`,
shipped by Arch's `ghostty 1.3.1-2`), I compiled a C oracle against **Ghostty's own OSC
parser** — the exact shipping code — and fed it candidate sequences. This is stronger than
black-box probing because a "no reply" from a terminal is ambiguous while a parser
classification is not. [MEASURED]

```
OSC 0 title                     -> CHANGE_WINDOW_TITLE
OSC 2 title                     -> CHANGE_WINDOW_TITLE
OSC 4;1;? palette query         -> COLOR_OPERATION
OSC 4;1;rgb:… set palette       -> COLOR_OPERATION
OSC 5;0;? special colour        -> COLOR_OPERATION
OSC 7 cwd                       -> REPORT_PWD
OSC 8 hyperlink start           -> HYPERLINK_START
OSC 8;; hyperlink end           -> HYPERLINK_END
OSC 9 notification              -> SHOW_DESKTOP_NOTIFICATION
OSC 9;4 ConEmu progress         -> CONEMU_PROGRESS_REPORT
OSC 10/11/12 ? colour queries   -> COLOR_OPERATION
OSC 17;? selection bg           -> COLOR_OPERATION
OSC 21 kitty colour protocol    -> KITTY_COLOR_PROTOCOL
OSC 22 mouse shape 'pointer'    -> MOUSE_SHAPE
OSC 52 clipboard write          -> CLIPBOARD_CONTENTS
OSC 52 clipboard read (?)       -> CLIPBOARD_CONTENTS
OSC 66 kitty TEXT SIZING        -> KITTY_TEXT_SIZING
OSC 104 reset palette           -> COLOR_OPERATION
OSC 110 reset fg                -> COLOR_OPERATION
OSC 133;A/B/C/D semantic prompt -> SEMANTIC_PROMPT
OSC 777 notify                  -> SHOW_DESKTOP_NOTIFICATION
OSC 6                           -> INVALID
OSC 99 (all 7 syntaxes tried)   -> INVALID   <-- NOT supported
OSC 1337 File= / SetUserVar     -> INVALID   <-- NOT supported
```

**OSC 99 (kitty desktop notifications) is NOT supported** — I tried seven syntaxes
(`99;;body`, `99;i=1;body`, `99;d=0;body`, `99;i=1:d=0;body`, `99;i=1:p=title;Hello`, `99`,
`99;;`) and every one classified `INVALID`. Use **OSC 9** (simple) or **OSC 777** (title+body)
instead; both are supported. Note the bonus discovery: **`OSC 9;4` is ConEmu progress
reporting** — a real progress bar in the Ghostty tab, ideal for page-load progress.

Live colour queries also work [MEASURED] against the real terminal:

```
OSC 10 ? -> \e]10;rgb:e5e5/c7c7/a9a9\e\\    (default fg)
OSC 11 ? -> \e]11;rgb:2929/2525/2020\e\\    (default bg)
OSC 12 ? -> \e]12;rgb:f6f6/f7f7/ecec\e\\    (cursor)
OSC 4;1;? -> \e]4;1;rgb:c9c9/4242/3434\e\\  (palette entry 1)
```

**OSC 52 clipboard read worked** [MEASURED] — I wrote `sergho-probe` then read it back and
received `\e]52;c;c2VyZ2hvLXByb2Jl\e\\`. Note this happened **despite `clipboard-read = ask`
being the default** and your config not overriding it. The reply also arrived ~2 s late
(it showed up during a later probe step), which suggests an approval/deferral path. **Treat
OSC 52 read as best-effort**: it may prompt the user, may be denied, and may be slow — never
block your frame loop on it. `clipboard-write = allow` is the default, so writes are fine.
OSC 52 **is** terminfo-visible as `Ms=\E]52;%p1%s;%p2%s\007`.

## 1h. Runtime identification

[MEASURED] Exact bytes from a bare Ghostty window:

```
XTVERSION  \e[>0q  ->  \eP>|ghostty 1.3.1-arch2\e\\
DA1        \e[c    ->  \e[?62;22;52c
DA2        \e[>c   ->  \e[>1;10;0c
DA3        \e[=c   ->  (no reply)
DSR-CPR    \e[6n   ->  \e[1;1R
```

Note the vendor string is **lowercase `ghostty`**, and it carries the *distro* suffix
(`-arch2`). Parse it case-insensitively, match a `ghostty` prefix, and parse the version
leniently (`1.3.1-arch2` is not plain semver).

Environment variables Ghostty sets [MEASURED, in a bare window]:

```
TERM=xterm-ghostty
TERM_PROGRAM=ghostty
TERM_PROGRAM_VERSION=1.3.1-arch2
GHOSTTY_BIN_DIR=/usr/bin
GHOSTTY_RESOURCES_DIR=/usr/share/ghostty
GHOSTTY_SHELL_FEATURES=cursor:blink,path,title
```

⚠️ **Do not trust `GHOSTTY_*` env vars for detection.** [MEASURED] In *your current tmux
pane*, `GHOSTTY_BIN_DIR`, `GHOSTTY_RESOURCES_DIR` and `GHOSTTY_SHELL_FEATURES` are all still
set (inherited), while `TERM_PROGRAM=tmux` and `TERM=tmux-256color`. They survive into any
child process, including one running under a *different* terminal, so they are a
false-positive machine. **XTVERSION is the only reliable detector**, and under tmux it
correctly returns `tmux 3.7c` rather than lying about Ghostty (see §2).

XTGETTCAP works [MEASURED]:

```
TN     -> \eP1+r544E=787465726D2D67686F73747479\e\\   ("xterm-ghostty")
RGB    -> \eP1+r524742=38\e\\                          ("8")
colors -> \eP1+r636F6C6F7273=323536\e\\                ("256")
Su     -> \eP1+r5375\e\\        (success, boolean present, no value)
Tc     -> \eP1+r5463\e\\        (success, boolean present)
Sync   -> \eP1+r53796E63=…\e\\  (the \e[?2026… string)
XR     -> \eP1+r5852=1B5B3E3071\e\\   ("\e[>0q")
Ms     -> \eP1+r4D73=…\e\\      (the OSC 52 string)
sixel  -> (no reply at all)
```

Note the response convention: `DCS 1 + r` = success, and a boolean capability comes back as
name-only with no `=value`. A *failed* lookup gets no reply at all (as with `sixel`), so
**always pair XTGETTCAP with a timeout**.

## 1i. What "xterm-ghostty" actually is

**There is nothing to implement.** `xterm-ghostty` is simply a **`TERM` value and its
corresponding terminfo entry** — a database record describing Ghostty's capabilities so that
ncurses-based programs know which escape sequences to emit. It is data, not code. Ghostty
ships it and sets `TERM=xterm-ghostty`; on this machine [MEASURED] it lives at
`/usr/share/terminfo/x/xterm-ghostty` (with an alias at `.../g/ghostty`), and
`infocmp -x xterm-ghostty` reports `xterm-ghostty|ghostty|Ghostty`.

For sergho specifically, **you will barely touch terminfo.** You are not a curses app: you
emit a small, fixed, hand-written set of sequences that you know Ghostty supports (verified
above by direct probing), and you detect optional features by probing rather than by
capability lookup. Reading terminfo would only be useful for *portability to other
terminals*, which is explicitly not the v1 goal.

The capabilities in the entry that are actually relevant, should you want them
[MEASURED via `infocmp -1x xterm-ghostty`]:

| capability | value | relevance |
|---|---|---|
| `Sync` | `\E[?2026%?%p1%{1}%-%tl%eh%;` | synchronized output — **useful** |
| `Ms` | `\E]52;%p1%s;%p2%s\007` | OSC 52 clipboard |
| `XR` / `xr` | `\E[>0q` / `\EP>\|[ -~]+a\E\\` | XTVERSION query + response pattern — **useful for detection** |
| `RV` / `rv` | `\E[>c` | DA2 |
| `XM` / `xm` | `\E[?1006;1000…` / SGR mouse decode | SGR mouse (1006) |
| `fe` / `fd` | `\E[?1004h` / `\E[?1004l` | focus in/out events |
| `BE` / `BD` | `\E[?2004h` / `\E[?2004l` | bracketed paste |
| `Smulx` / `Setulc` | `\E[4:%p1%dm` / `\E[58:2::…m` | styled + coloured underlines |
| `setrgbf` / `setrgbb`, `Tc`, `RGB` | `\E[38:2:…` | 24-bit truecolour — **needed by the cell fallback** |
| `Cmg`/`Clmg`/`Enmg`/`Dsmg` | `\E[…s`, `\E[?69h/l` | left/right margins (DECLRMM) |
| `colors#0x100`, `pairs#0x7fff` | 256 / 32767 | palette size |
| `E3` | `\E[3J` | clear scrollback |

**Critically absent from terminfo** (all probe-only): Kitty graphics, Kitty keyboard
protocol, mode 1016 pixel mouse, mode 2048 in-band resize, mode 2027 grapheme clustering,
mode 2031 colour-scheme reporting, OSC 8, OSC 22, OSC 66, OSC 133, XTWINOPS 14/16/18.
That is the great majority of what sergho depends on — **which is why runtime probing, not
terminfo, is the right architecture.**

One operational note: `xterm-ghostty` is a relatively new entry and **is frequently missing
on remote hosts**, so `ssh`ing into an older box breaks curses apps. Ghostty handles this
with the `ssh-terminfo` shell-integration feature, which pushes the entry to the remote host
on connect. Your default `shell-integration-features` [MEASURED] is
`cursor,no-sudo,title,no-ssh-env,no-ssh-terminfo,path` — i.e. **`no-ssh-terminfo`, so that
feature is currently disabled**. Irrelevant to sergho running locally; relevant if you ever
run sergho over ssh.

## 1j. Addendum — source-verified refinements to §1c–§1i

A second sub-agent completed a full read of the `v1.3.1` tag (commit `332b2ae`, 2026-03-13)
*after* I had written the sections above. Its findings **corroborate every measurement I
made** and add several details that materially change the recommended implementation. These
supersede the corresponding notes above.

**Canonical mode list.** [SOURCE] `src/terminal/modes.zig:194-237` is the authoritative list
and is short enough to state in full — ANSI 2/4/12/20; DEC 1, 3, 4, 5, 6, 7, 8, 9, 12, 25,
40, 45, 47, 66, 69, 1000, 1002, 1003, 1004, 1005, 1006, 1007, 1015, **1016**, 1035, 1036,
1039, 1045, 1047, 1048, 1049, 2004, **2026**, 2027, **2031**, **2048**. This matches my
DECRQM probe results exactly, including the `0` (unrecognised) replies for 80, 8452, 1042
and 2001.
https://github.com/ghostty-org/ghostty/blob/v1.3.1/src/terminal/modes.zig

### Kitty keyboard — four things that change the design

1. 🔴 **Use flags = 31 (or at minimum 15), never 3.** [SOURCE] `src/input/key_encode.zig:105`:
   Enter, Backspace and Tab emit **no release event** unless `report_all` (flag 8) is also
   set; and `key_encode.zig:226` (`if (entry.modifier and !opts.kitty_flags.report_all) return;`)
   means **standalone modifier keys are suppressed without flag 8**. This precisely explains
   my measurement, where LeftShift press/release only appeared at flags=31. A browser needs
   Enter/Tab/Backspace keyup *and* bare modifiers, so **flag 8 is mandatory**.
2. 🔴 **The flag stack is per-`Screen`, and a newly created alternate screen starts with all
   flags OFF.** [SOURCE] `src/terminal/Screen.zig:69`, `src/terminal/ScreenSet.zig:62-74`.
   **Therefore: enter the alt screen (`CSI ? 1049 h`) FIRST, then push `CSI > 31 u`.** Doing
   it in the other order silently loses your flags — an easy, invisible bug.
3. ✅ **`:2` (repeat) is never emitted on Linux.** [SOURCE] GTK's `ecKeyPressed` hardcodes
   `.press` (`src/apprt/gtk/class/surface.zig:2693`); only macOS distinguishes repeat. This
   **resolves the open question I flagged in §1c** — my measurement of `repeat 'a' -> "a"`
   was not a quirk of the encoder oracle, it is the real Linux behaviour. **Do not use kitty
   repeat events for auto-repeat detection; synthesise it from press-without-intervening-release.**
4. **Associated text (flag 16) is never attached to release events** [SOURCE]
   `key_encode.zig:285` — consistent with kitty.

Stack depth is **8**, with wrapping — a 9th push silently overwrites the oldest slot;
`CSI < n u` with `n >= 8` resets to disabled. `CSI ? u` is **always** answered, making it a
reliable probe. RIS (`ESC c`) clears the flags; **DECSTR (`CSI ! p`) is not implemented at
all in 1.3.1**, so don't rely on soft reset. Ghostty also force-disables the flags when the
child process exits.

Known gaps vs kitty [SOURCE]: `hyper`(16)/`meta`(32) modifier bits are never set; the
functional-key table has **81 entries vs kitty's ~110** (missing `MENU` 57363, all media
keys 57428-57440, hyper/meta left+right, `ISO_LEVEL3_SHIFT`/`ISO_LEVEL5_SHIFT`); keys with
no table entry and no UTF-8 emit **nothing at all** even under flag 8. Open issue
[#2981](https://github.com/ghostty-org/ghostty/issues/2981): AltGr on Linux reports the
unshifted base char where kitty reports the shifted one — relevant if sergho targets
non-US layouts.

### Mode 1016 — three gotchas that will produce bugs if ignored

[SOURCE] `src/Surface.zig:3794-3820`:

1. 🔴 **1016 coordinates are 0-based. Mode 1006 coordinates are 1-based.** If you write one
   parser for both you will be off by one in exactly one mode.
2. 🔴 **1016 coordinates can be NEGATIVE** (they are `i32`). A cursor inside the window's
   left/top padding yields `surface - padding < 0`, and the out-of-viewport guard tests
   against the *padded* surface, so those positions still get reported. **Clamp to
   `[0, viewport)` before handing anything to Servo.**
3. ⚠️ **There is no cell-based de-duplication and no throttling in 1016 mode**
   (`Surface.zig:3659` skips dedup specifically for `sgr_pixels`). With `1003`+`1016` you
   receive **one escape sequence per compositor motion event**. That is exactly the fidelity
   a browser wants, but it is unbounded input bandwidth — coalesce motion events on sergho's
   side to at most one per frame before dispatching into Servo.

⚠️ **`CSI ? 1016 l` resets the mouse format to x10, not to SGR** [SOURCE]
`stream_handler.zig:796` (`mouse_format = if (enabled) .sgr_pixels else .x10`). Same for
`1006 l`. If you ever toggle 1016 off, **explicitly re-enable 1006**.

Button codes [SOURCE]: left 0, middle 1, right 2, wheel-up 64, wheel-down 65, wheel-left 66,
wheel-right 67, button8 128, button9 129; `+4` shift, `+8` alt, `+16` ctrl, `+32` motion. In
SGR and SGR-pixels, release retains the real button number and uses final `m`.

**Focus events (1004): enabling immediately emits the current focus state** [SOURCE]
`stream_handler.zig:755` — a free synchronising edge, same trick as mode 2048.

### Scroll wheel — resolves my [UNVERIFIED] item in §1d

[SOURCE] **Ghostty never reports pixel/high-resolution scroll deltas to the application.**
`Surface.zig:3376-3465` accumulates precision pixels into `mouse.pending_scroll_y`, converts
to whole cell *rows*, then emits that many discrete button-4/5 **press** events (no
releases). And `mouse-scroll-multiplier` **is app-facing**, not merely local scrollback: the
multiplier is applied before the accumulator and feeds all consumers. So the default
`precision:1,discrete:3` means **one wheel detent delivers 3 button-4/5 events**. Undocumented
asymmetry: the `discrete` multiplier applies to **vertical only**; horizontal non-precision
scroll is just `round(xoff)`. **Plan for discrete ticks and do your own kinetic/smooth
scrolling inside sergho** — which is what a browser wants regardless.

### 🔴 The user can silently disable all mouse reporting

[SOURCE] `mouse-reporting = false` (new in 1.3.0, PR #8430) and the `toggle_mouse_reporting`
keybind (PR #9282) — both of which I confirmed exist locally (`mouse-reporting = true` in
`ghostty +show-config --default`; `toggle_mouse_reporting` in `ghostty +list-actions`) — cause
`isMouseReporting()` to AND the config against terminal state (`Surface.zig:3593`).
**Your application cannot detect this state.** sergho must therefore be fully driveable from
the keyboard (link hints à la vimium, scroll keys, tab-to-focus) and not assume the mouse
works. This is a genuine product requirement, not just a caveat.

Also available: **XTSHIFTESCAPE (`CSI > Ps s`)** lets the app control whether Shift overrides
mouse grabbing [SOURCE] `stream.zig:1721`.

### Geometry — CSI 14 t is authoritative; ws_xpixel is not

This is an important correction to §1e. [SOURCE] `src/termio/Termio.zig:527-568`:

- **`CSI 14 t` returns `rows*cell_h` and `cols*cell_w` — the exact grid, padding excluded.**
  So `CSI 14 t` is *not* the padded value; it is already what you want.
- **`TIOCGWINSZ` passes `size.terminal()` = screen **minus padding***
  (`src/renderer/size.zig:28`, `subPadding`), and because
  **`window-padding-balance` defaults to `false`** (`Config.zig:1966`) the leftover sub-cell
  space is *not* absorbed into padding. Hence `ws_xpixel` can be up to `cell_width - 1`
  larger than the true grid width. **This exactly explains my measured 952 vs 950 across 95
  columns of 10 px.**
- Implemented XTWINOPS ops are **14, 16, 18, 21, 22, 23 and nothing else** — matching my
  probe (14/16/18 answered; 15/19/11/13 silent). `CSI 21 t` (title report) is additionally
  **disabled by default** (`title-report = false`). Extra parameters are rejected: `CSI 14 t`
  works but `CSI 14 ; 0 t` is ignored.

**Conclusion: derive the viewport from mode 2048's report, or from `CSI 14 t`, or from
`CSI 16 t` x `CSI 18 t`. Use `ws_xpixel`/`ws_ypixel` only as a cheap approximation and for
change detection.**

**SIGWINCH does fire on pixel-only changes** [SOURCE]: Ghostty calls `TIOCSWINSZ` on window
resize, **font-size change**, and DPI/content-scale change; Linux's `tty_do_resize` compares
the whole `winsize` struct including the pixel fields, so a font-size change that leaves
rows/cols identical still signals. Ghostty's own comment (`Surface.zig:2445`): *"We have to
update the IO thread no matter what because we send pixel-level sizing to the subprocess."*
Mode 2048 likewise re-reports on font-size change, so if you use 2048 you get font-size
changes for free.

### 🔴 Mode 2026 has a 1-second watchdog

[SOURCE] `src/termio/Thread.zig:37`, `sync_reset_ms = 1000`: enabling synchronized output
starts a timer that **force-clears the mode after 1000 ms**. It is also auto-cleared on
resize (`Termio.zig:507`, explicitly permitted by the spec). **A frame that takes longer than
1 s to write will tear.** My measured cell-repaint frames are ~4 ms, and shm graphics frames
are ~6 ms, so there is a ~150x margin — but never hold BSU open across a blocking operation
(an OSC 52 read, a Servo layout, a disk write).

### OSC — corroborations and one addition

[SOURCE] Confirms my C-oracle results exactly, including that **OSC 99 is not implemented in
1.3.1** (no parser, no state-machine entry). Additions:

- **OSC 22 accepts W3C CSS cursor names** [SOURCE] `src/terminal/mouse_shape.zig:10-43`:
  `default, context_menu, help, pointer, progress, wait, cell, crosshair, text,
  vertical_text, alias, copy, move, no_drop, not_allowed, grab, grabbing, all_scroll,
  col_resize, row_resize, {n,e,s,w,ne,nw,se,sw,ew,ns,nesw,nwse}_resize, zoom_in, zoom_out`.
  **This is a near-perfect match for CSS `cursor` values**, so sergho can map Servo's
  hit-test cursor straight through with almost no translation. Excellent.
- **OSC 52 read with `clipboard-read = ask` sends no reply until the user clicks through a
  GUI dialog, and none at all if they decline** [SOURCE] `Surface.zig:6264-6306`. This
  explains the ~2 s delayed reply I measured. **Always time out; never block a render loop.**
- Notifications are **rate-limited to one per second** with a content hash
  (`Surface.zig:6308+`); `desktop-notifications = true` by default.
- Also present: OSC 5522 (kitty clipboard protocol), OSC 3008 (context signalling).
- DA1's trailing `52` **means clipboard support** and is dropped to `ESC [ ? 62 ; 22 c` when
  `clipboard-write = deny` [SOURCE] `stream_handler.zig:813`.
- **DA2 is hardcoded `ESC [ > 1 ; 10 ; 0 c` and does NOT encode the version** — don't
  version-sniff from it. Use XTVERSION.

### ⚠️ XTGETTCAP: unknown capabilities get NO reply

[SOURCE] `stream_handler.zig:452` — `const response = map.get(key) orelse continue;`. xterm
sends `DCS 0 + r ST` for an invalid request; **Ghostty sends nothing at all.** This exactly
explains why my `XTGETTCAP sixel` probe returned zero bytes. **Any Rust code probing
XTGETTCAP must use a timeout or it will hang.** Also note replies are **one DCS per
capability**, not a semicolon-joined batch.

### Correction to §1i: two capabilities ARE terminfo-discoverable

I was wrong to say Kitty keyboard is probe-only. [MEASURED] The installed
`/usr/share/terminfo/x/xterm-ghostty` contains both:

```
Su,        -> Coloured underlines   (per src/terminfo/ghostty.zig:74 comment)
fullkbd,   -> "Full keyboard support using Kitty's keyboard protocol"
                                    (per src/terminfo/ghostty.zig:81 comment)
```

I had missed them because my first grep matched only uppercase-initial capability names.
Corrected summary of what is terminfo-visible:

- **Terminfo-visible:** truecolour (`Tc`, `RGB`, `setrgbf`/`setrgbb`), **`fullkbd` = Kitty
  keyboard protocol**, **`Su` = coloured underlines**, `Smulx`/`Setulc` (underline
  style/colour sequences), `Sync` (mode 2026), `Ms` (OSC 52), `XM`/`xm` (SGR mouse
  1006+1000 only), `fe`/`fd` (focus 1004), `BE`/`BD`/`PS`/`PE` (bracketed paste),
  `Ss`/`Se` (DECSCUSR), `RV`/`rv` (DA2), `XR`/`xr` (XTVERSION), margins
  (`Enmg`/`Dsmg`/`Clmg`/`Cmg`), `AX` (default colours), `XT` (xterm extensions), `E3`.
- **NOT terminfo-visible — probe-only:** Kitty **graphics**, mode **1016** (pixel mouse),
  mode **1003** (any-motion), mode **2048** (in-band resize), mode **2027** (grapheme
  clustering), mode **2031** (colour-scheme reporting), OSC 8, OSC 22, OSC 66, OSC 133,
  XTWINOPS 14/16/18.

The `xterm-` prefix on the name is a deliberate hack [SOURCE] `src/terminfo/ghostty.zig:6-23`:
many programs string-search for `xterm` in `$TERM` to gate features (vim's
`modifyOtherKeys`), and tcell-based apps (lazygit, aerc) require the primary terminfo name to
equal `$TERM`. The entry was upstreamed into ncurses >= 6.5-20241228.
Docs: https://ghostty.org/docs/help/terminfo

⚠️ **Over SSH, `$TERM` may be `xterm-256color` while the real terminal is Ghostty 1.3.1 with
full 1016/2048 support** (Ghostty's `ssh-terminfo` and `ssh-env` shell-integration features
are both **off by default**, which I confirmed locally — `no-ssh-terminfo,no-ssh-env` in
`shell-integration-features`). **Never gate features on `$TERM`. Probe live.**

---

# 2. tmux

> My dedicated tmux research sub-agent was killed by the rate limit before reporting, so the
> web-research half of this section (kitty docs quotes, other projects' tmux handling,
> chafa's symbol-set documentation) is **[UNVERIFIED]** and omitted rather than guessed.
> **However, I ran a full first-party test against your actual tmux 3.7c**, which is better
> evidence than anything I would have cited. Everything below marked [MEASURED] comes from
> an isolated tmux server (`tmux -L sergho-probe`) inside a bare Ghostty window — **your own
> tmux session was never touched**.

## Local versions

[MEASURED] `tmux -V` → **`tmux 3.7c`** (the brief mentioned 3.5/3.6; you are on 3.7c).
`allow-passthrough` global default → **`off`**.

Your current pane environment [MEASURED]: `TERM=tmux-256color`, `TERM_PROGRAM=tmux`,
`TERM_PROGRAM_VERSION=3.7c`, and `client_termname` = `xterm-ghostty`. tmux's detected
`client_termfeatures` = `bpaste,ccolour,clipboard,cstyle,focus,RGB,title` — note there is
**no `sixel`** and no graphics feature of any kind. `terminal-features` has no ghostty-specific
entry; `xterm-ghostty` matches the `xterm*` pattern and so gets
`clipboard:ccolour:cstyle:focus:title`.

## What actually happens — measured

I ran the same probe set at all three `allow-passthrough` values. Verbatim results:

```
=== allow-passthrough = off (THE DEFAULT) ===
  RAW (unwrapped) kitty a=q   -> (nothing)
  PASSTHRU kitty a=q          -> (nothing)          <-- stripped entirely
  PASSTHRU a=T display        -> (nothing)
  CSI 16t (cell px) via tmux  -> \e[6;20;10t        <-- tmux answers, correctly!
  CSI 14t (area px) via tmux  -> \e[4;1740;1430t    <-- tmux answers
  CSI 16t PASSTHRU            -> (nothing)
  XTVERSION via tmux          -> \eP>|tmux 3.7c\e\\ <-- tmux identifies ITSELF
  XTVERSION PASSTHRU          -> (nothing)
  kitty kbd query via tmux    -> (nothing)          <-- NO kitty keyboard
  DECRQM 2048 via tmux        -> \e[?2048;0$y       <-- NOT recognised
  DECRQM 1016 via tmux        -> \e[?1016;0$y       <-- NOT recognised
  DECRQM 2026 via tmux        -> \e[?2026;2$y       <-- supported

=== allow-passthrough = on  (and = all: identical results) ===
  PASSTHRU kitty a=q          -> \e_Gi=900;OK\e\\           <-- reaches Ghostty
  PASSTHRU a=T display        -> \e_Gi=901;OK\e\\
  CSI 16t PASSTHRU            -> \e[6;20;10t
  XTVERSION via tmux          -> \eP>|tmux 3.7c\e\\
  XTVERSION PASSTHRU          -> \eP>|ghostty 1.3.1-arch2\e\\  <-- real terminal revealed
  kitty kbd query via tmux    -> (nothing)          <-- STILL no kitty keyboard
  DECRQM 2048 via tmux        -> \e[?2048;0$y       <-- STILL unavailable
  DECRQM 1016 via tmux        -> \e[?1016;0$y       <-- STILL unavailable
```

### The good news

1. **tmux 3.7c propagates pixel geometry.** [MEASURED] Inside a tmux pane:
   `TIOCGWINSZ rows=87 cols=143 ws_xpixel=1430 ws_ypixel=1740` — exactly 10x20 per cell.
   tmux tracks and forwards the cell size.
2. **tmux answers `CSI 14 t` and `CSI 16 t` itself, correctly, with the real cell size**, and
   it does so **even with passthrough off**. So sizing sergho's viewport works fine under tmux.
3. **Passthrough works for graphics when enabled.** Kitty graphics commands reach Ghostty and
   the `OK` responses come back to the application through tmux.
4. **Mode 2026 (synchronized output) works through tmux** — tmux implements it natively. Your
   cell-based fallback renderer gets tear-free repaints under tmux.
5. **Detection is clean and unambiguous** [MEASURED]: bare `XTVERSION` returns
   `tmux 3.7c`, while passthrough-wrapped `XTVERSION` returns `ghostty 1.3.1-arch2`. So
   sergho can discover *both* "I am inside tmux" and "the outer terminal is Ghostty" with two
   queries, without reading `$TMUX` at all.

### The disqualifying news

1. 🔴 **No Kitty keyboard protocol.** `CSI ? u` returns nothing, wrapped or unwrapped. That
   means **no key release events** — and passthrough cannot help, because passthrough is
   output-only: it carries bytes *to* the terminal, but Ghostty's *keyboard encoder* is
   driven by Ghostty's own mode state, and tmux (not Ghostty) owns the input path to your
   app. tmux has an `extended-keys` option that provides a CSI-u-ish subset, but nothing that
   delivers keyup. **A browser without keyup cannot correctly implement key handling.**
2. 🔴 **No mode 1016 pixel mouse** (`;0$y` = unrecognised). Mouse coordinates degrade to cell
   granularity — at 10x20 px cells that is a 10x20-pixel dead zone per click, which makes
   ordinary web pages (small links, form controls, sliders) unusable.
3. 🔴 **No mode 2048 in-band resize.** Fall back to SIGWINCH + ioctl under tmux.
4. 🔴 **`allow-passthrough` is `off` by default**, so graphics require the user to opt in with
   a config change (`set -g allow-passthrough on`). You cannot enable it for them from inside
   a pane in any supported way.

### The redraw problem (structural, not version-specific)

Passthrough hands raw bytes to the outer terminal **without tmux modelling them**. tmux's
screen model contains only cells; it has no record that pixels exist at some location. So
whenever tmux repaints from its own grid — pane switch, window switch, status-line tick,
`refresh-client`, scroll, resize, copy-mode entry, another pane drawing — it emits cell
content over the region and the image is gone, with tmux having no way to restore it.
I set up this test [MEASURED] and confirmed the mechanism (image displayed, then
`tmux refresh-client`), but **visual confirmation is not automatable from a subprocess**, so
I am labelling the specific "image disappears" outcome **[UNVERIFIED — verify by eye]**. The
mechanism, however, is not in doubt: tmux cannot repaint pixels it never recorded.

**Unicode placeholders as a workaround: theoretically the right idea, [UNVERIFIED] in
practice.** The theory is sound — placeholder *cells* are real text that tmux tracks and will
faithfully repaint, so the outer terminal re-derives the image from the cells. But it requires
tmux to preserve, byte-for-byte, the **foreground colour** (image id low 24 bits), the
**underline colour** (placement id), and **three combining diacritics per cell**. tmux's cell
model does store fg colour and underline colour, and tmux 3.7c advertises `ccolour` and RGB.
Whether it round-trips all of that plus multi-diacritic grapheme clusters exactly is the crux,
and **I could not test it** (my tmux sub-agent died before gathering real-world reports from
yazi / ratatui-image / kitty's docs, and I was directed to stop testing). **Treat "Unicode
placeholders fix tmux" as an untested hypothesis worth one afternoon of experiment, not a
plan.** Note also that mode 2027 (grapheme clustering) is **on by default in Ghostty** but
tmux's handling of multi-diacritic clusters is a separate question.

## Recommendation for v1 — firm

**Require a bare Ghostty window for graphics mode. Detect tmux and degrade deliberately.**

The reasoning is not primarily about images — passthrough does carry images. It is that
**tmux costs you keyup events and pixel-precise mouse**, and those are not cosmetic for a
browser; they are the input model. Building a browser on cell-granularity mouse and
press-only keyboard means building a *different, worse* product, and doing it twice.

Proposed ladder:

| tier | condition | renderer | input |
|---|---|---|---|
| **1. Full** | bare Ghostty (XTVERSION says `ghostty`, `$TMUX` unset, kitty gfx probe OK) | Kitty graphics via `t=s` shm, one image id, placement created once | flags=31 keyboard incl. keyup; 1003+1006+1016 pixel mouse; mode 2048 |
| **2. Degraded graphics** | tmux + `allow-passthrough` on + gfx probe OK through passthrough | Kitty graphics via passthrough, Unicode placeholders, conservative full-frame redraws | 1006 cell mouse; press-only keyboard; SIGWINCH |
| **3. Cell fallback** | anything else (incl. tmux with passthrough off) | truecolour octant/half-block cell renderer | as tier 2 |

**Detection strategy** [MEASURED, all of it]:
1. Send `CSI > 0 q` (XTVERSION). If the reply says `tmux`, you are inside tmux — this is more
   reliable than `$TMUX`, which is inherited by children. If it says `ghostty`, you are direct.
2. If inside tmux, send passthrough-wrapped `CSI > 0 q` to learn the *outer* terminal.
3. Probe graphics with `\e_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\e\\` followed by `\e[c` (DA1) —
   wrapped in passthrough if under tmux. DA1 is always answered, so it bounds your wait.
4. Probe `DECRQM ?1016 $p` and `DECRQM ?2048 $p`; treat `;0$y` **and** a timeout as "absent".
5. **Every probe needs a timeout** — Ghostty answers nothing at all for unknown XTGETTCAP
   capabilities, and tmux silently swallows unwrapped passthrough.
6. ⚠️ **Do not use `GHOSTTY_*` env vars.** [MEASURED] They are still set in your tmux pane
   despite `TERM_PROGRAM=tmux`, because they are inherited by every descendant process.

**Passthrough escaping rule** [MEASURED, works]: wrap as
`\ePtmux;<payload with every ESC doubled>\e\\`. In Rust:
`format!("\x1bPtmux;{}\x1b\\", payload.replace('\x1b', "\x1b\x1b"))`.

## Cell-based fallback renderer — and a genuinely nice Ghostty win

[MEASURED] **Ghostty draws the entire block/legacy-computing glyph range from its own
internal sprite font**, so the fallback renderer has **zero font dependency**. Verified with
`ghostty +show-face`:

```
U+2580 ▀ half block          -> "handled by Ghostty's internal sprites"
U+2584 ▄  U+2588 █  U+258C ▌  U+2590 ▐   -> internal sprites
U+2598 ▘ quadrant  U+259A ▚              -> internal sprites
U+1FB00 🬀  U+1FB0F 🬏  U+1FB39 🬹  SEXTANTS -> internal sprites
U+1FB70 🭰                                -> internal sprites
U+1CD00 𜴀  U+1CEAB 𜺫  OCTANTS (Unicode 16) -> internal sprites
U+2500 ─  U+2571 ╱ box drawing            -> internal sprites
```

This is a real differentiator. On most terminals a sextant/octant renderer is a gamble on the
user's font; on Ghostty it is guaranteed. **Recommend octants (U+1CD00 block, 2x4 subcells)
as the default fallback blitter**: with one fg and one bg colour per cell you get 8 subpixels
per cell, so a 190x54 cell window yields an effective **380x216** grid — roughly 4x the
pixel count of half-blocks (190x108 → wait, half-blocks give 190x108; octants give 380x216,
i.e. 4x the total subpixels). Quality is limited by the two-colours-per-cell constraint, so
choose per cell the fg/bg pair and the octant pattern minimising error (this is exactly
chafa's approach; chafa's specific symbol-set trade-off documentation is **[UNVERIFIED]** as
my sub-agent died before fetching it).

**The fallback is fast — this is not a consolation prize.** [MEASURED] Full-screen truecolour
half-block repaints of a 95x88 grid, 317,800 bytes per frame:

```
sync=True   60 repaints in 248.5 ms => 241.4 fps,  76.7 MB/s
sync=False  60 repaints in 241.3 ms => 248.6 fps,  79.0 MB/s
```

**241 fps with synchronized output on.** Even octants at 2-3x the byte count, plus real
per-cell colour-matching work, leaves an enormous margin over 30 fps. And with cell-diffing
(only emit changed cells, which is what carbonyl reportedly does — **[UNVERIFIED]**, prior-art
sub-agent died) typical web-page scrolling would move far less than a full frame.

---

# 3. libghostty status

> This sub-agent completed. I additionally verified its packaging claims directly on your
> machine [MEASURED].

## What libghostty is, and what exists

Mitchell Hashimoto announced the library extraction on **2025-09-22** in "Libghostty Is
Coming" (https://mitchellh.com/writing/libghostty-is-coming). The plan: ship `libghostty-vt`
first (escape-sequence parsing + terminal state), then later input handling, GPU rendering,
GTK widgets and Swift frameworks as separate libraries.

**As of today only the VT layer exists.** Ghostty 1.3.0 release notes (2026-03-09,
https://ghostty.org/docs/install/release-notes/1-3-0) say libghostty "was successfully
extracted and is now available as a standalone Zig module," with a **work-in-progress C
API**, and that they "aren't ready to tag a versioned release for either of these modules
yet." `build.zig` hardcodes `const lib_version = "0.1.0-dev";`. The header carries:
*"WARNING: This is an incomplete, work-in-progress API. It is not yet stable and is
definitely going to change."* Per-commit C API docs: https://libghostty.tip.ghostty.org/.
`ghostty.org/docs` has **no libghostty section** — it is app documentation only.

## The released library is far smaller than `main`

This is the single most important fact, and I confirmed it on your box [MEASURED]:

```
$ pacman -Q ghostty
ghostty 1.3.1-2

$ pacman -Ql ghostty | grep -E "libghostty|include/ghostty"
/usr/include/ghostty/vt.h
/usr/include/ghostty/vt/{allocator,color,key,osc,paste,result,sgr,wasm}.h
/usr/include/ghostty/vt/key/{encoder,event}.h
/usr/lib/libghostty-vt.so{,.0,.0.1.0}
/usr/share/pkgconfig/libghostty-vt.pc     (Version: 0.1.0)
```

So the shipped 1.3.1 library is an **OSC parser + SGR parser + key encoder + paste helper**.
There is **no `terminal.h`, no screen model, no render state, and no `kitty_graphics.h`.**
Those headers exist only on unreleased `main` (which additionally has `terminal`, `screen`,
`render`, `search`, `selection`, `snapshot`, `size_report`, `modes`, `mouse`, `grid_ref`,
and a 31 KB `kitty_graphics.h`).

I put the shipped library to real use in this very report: the OSC and key-encoder oracles in
§1g and §1c are C programs linked against `/usr/lib/libghostty-vt.so.0.1.0` via `pkg-config`.
That is a genuinely useful, zero-friction capability available **today** — see the
recommendation below.

## Linux surface embedding does not exist

Unambiguous. `include/ghostty.h` opens with:

> `// Ghostty's internal embedder API, a.k.a. "libghostty-internal".`
> `// The only consumer of this API is the macOS app... External embedders should instead use libghostty-vt`

and `build.zig` comments on the `GhosttyLib` artifact:

> `// This is NOT libghostty (even though its named that for historical reasons). It is just the glue between Ghostty GUI on macOS and the full Ghostty GUI core.`

It is now installed as `ghostty-internal.so`, deliberately renamed away from `libghostty`.
**There is no supported way to embed a Ghostty surface (font shaping, GPU renderer, PTY, GTK
widget) as a library on Linux in 2026.** On Linux you get VT semantics only; `render.h` (on
`main`) gives you an incremental render-state *diff*, not a renderer — you still draw the
pixels yourself.

## `uzaaft/libghostty-rs` — actively maintained, pre-1.0

https://github.com/Uzaaft/libghostty-rs

| | |
|---|---|
| Created | 2026-03-21 |
| Last push | **2026-09-02** (the day before this report) |
| Commits | 232 |
| Stars / forks | 382 / 38 |
| License | MIT (crates declare `MIT OR Apache-2.0`) |

**Binds `libghostty-vt` only** — not the full/internal libghostty. Two crates:
`libghostty-vt-sys` (raw FFI, 300 KB of checked-in generated bindings) and `libghostty-vt`
(safe wrappers; `terminal.rs` 99 KB, `kitty/graphics.rs` 39 KB, `render.rs` 36 KB, plus
selection/snapshot/key/screen/style/mouse).

crates.io: **`libghostty-vt` 0.2.1** (2026-07-18), ~95k downloads;
`libghostty-vt-sys` 0.2.1, ~33k downloads. docs.rs builds cleanly:
https://docs.rs/libghostty-vt/0.2.1/libghostty_vt/

**Build cost is the catch:** `build.rs` **requires Zig 0.16.x on PATH** and **fetches Ghostty
source at build time from a pinned commit** — that is how it obtains the `main`-only
Terminal/Kitty APIs. `GHOSTTY_SOURCE_DIR` / `GHOSTTY_ZIG_SYSTEM_DIR` support offline builds.
`pkg-config` against a system library is opt-in and explicitly disclaimed, and **would not
work here** because your Arch 1.3.1 library has no `terminal.h`. You do have zig 0.16.0
installed [MEASURED], so the toolchain requirement is satisfied on this machine — but it is a
real tax on CI and on anyone else building sergho.

Quality signals: CI on Linux/macOS/Windows (MSVC and GNU), a **Miri** soundness suite, and a
recent commit fixing two reachable UB sites on the OSC 52 path. Tests are thin though —
~13 in `terminal.rs`, **0 in `kitty/graphics.rs` and `screen.rs`**.

## Pure-Rust alternatives for a test oracle

Reported by the sub-agent (versions **[UNVERIFIED]** by me — I did not re-check crates.io):

| crate | version | notes |
|---|---|---|
| `vte` | 0.15.0 | Alacritty's parser; state machine only, **no screen model** |
| `termwiz` | 0.23.3 | WezTerm's toolkit; `termwiz::escape` parses to typed actions |
| `vt100` | 0.16.2 | **Full screen model** — grid, cursor, attrs; good for "assert what got drawn" |
| `avt` | 0.18.0 | asciinema virtual terminal; full screen model, actively maintained |
| `anstyle-parse` | 1.0.0 | minimal SGR-focused |

Note **none of these model Kitty graphics placements**, which is precisely the thing sergho
most wants to assert.

## Recommendation: **sergho does not need libghostty. Don't take the dependency.**

The direction of data flow settles it. sergho is a **producer**: Servo rasterises a page,
sergho encodes pixels into Kitty graphics escape sequences and writes them to stdout, and a
**separately running** Ghostty process consumes them. libghostty-vt is exclusively a
**consumer** library. It contains no Kitty-graphics *encoder* — `kitty_graphics.h` is
documented as an API for *inspecting* images and placements already stored by the protocol.
Wrong side of the wire.

The two things you might have hoped for, it does not provide:
1. **Embedding Ghostty's renderer** — does not exist on Linux; the nearest API is stamped
   "macOS app only, not designed for external use." GPU rendering is roadmap, not code.
2. **A stable versioned C library** — none tagged; version string is `0.1.0-dev`; and your
   installed copy predates the entire Terminal API.

**Where it genuinely earns a place — two optional, later things:**

1. **As a test oracle (the strong case), and partially available today.** Feeding sergho's own
   output bytes into *Ghostty's actual VT implementation* and asserting on the resulting
   placements, image ids, pixel dimensions and cell contents is a higher-fidelity oracle than
   any pure-Rust parser, because it is bit-for-bit the code your target terminal runs. Two
   tiers:
   - **Today, zero friction:** the *installed* `libghostty-vt` 1.3.1 already gives you the
     **OSC parser** and the **key encoder**. I used both in this report to settle questions
     black-box probing could not (OSC 99 unsupported; key-release byte sequences). A handful
     of FFI calls, no Zig, no git fetch — genuinely worth doing for input-encoding tests.
   - **Later, behind a feature flag:** `libghostty-vt = "0.2.1"` as a `[dev-dependencies]`
     entry for image-placement assertions, accepting the Zig 0.16.x + build-time-fetch tax.
     Start with `vt100` or `avt` for text/layout assertions instead.
2. **A terminal pane *inside* the browser** (a devtools console, or a `<terminal>` widget) —
   there you would be the consumer and libghostty-vt would be exactly right. Hypothetical for
   now; `ratatui-ghostty` already demos that shape.

**Concrete advice: keep it out of the build path of the single binary.** A Zig toolchain
requirement plus a network fetch in `build.rs` is a heavy tax on a project whose goal is a
clean single binary, in exchange for nothing sergho currently needs.

---

# 4. Rust crate landscape for the terminal layer

> ⚠️ **This is the weakest section of the report.** The sub-agent assigned to the Rust crate
> landscape was killed by the rate limit before reporting anything, and I was directed to stop
> and write rather than redo its work. I have therefore **not verified current versions,
> release dates or maintenance status** for ratatui, crossterm, ratatui-image, termwiz, viuer,
> the sixel crates, or the geometry-query crates. Rather than guess, I am marking those
> **[UNVERIFIED]** and giving only what I can actually support. **Re-run this one question
> before making crate decisions.**

## What I can support

**Crate versions reported second-hand** by the libghostty sub-agent (which did survive), and
which I have **not** independently confirmed — treat as leads, not facts:

- `ratatui-image` **11.0.7**, updated **2026-09-03**; supports kitty / sixel / iterm2 /
  halfblocks. [UNVERIFIED]
- `viuer` **0.11.0**. [UNVERIFIED]
- `kitty_image` **0.1.0**, last touched **2023** — i.e. **stale**. [UNVERIFIED]
- `vte` 0.15.0, `termwiz` 0.23.3, `vt100` 0.16.2, `avt` 0.18.0. [UNVERIFIED]
- `wezterm-term` is **not published on crates.io** (git-only). [UNVERIFIED]
- Also seen in the ghostty orbit: `ratatui-ghostty` 0.2.0 ("Ratatui widget and renderer backed
  by the ghostty-vt terminal emulator"), `unpeel-surface` 0.1.0-alpha.6 ("GPU surfaces below,
  terminal cells above" — **conceptually the closest thing to sergho's problem and worth an
  independent look**). [UNVERIFIED]

**Entirely unverified — no evidence gathered:** ratatui's current version and whether it has
any graphics story; crossterm's current version, its `KeyboardEnhancementFlags` variants,
whether it parses `KeyEventKind::Release`, whether `supports_keyboard_enhancement()` exists,
whether it exposes mode 1016, and what `crossterm::terminal::window_size()` /
`WindowSize` return; termwiz's kitty-graphics and kitty-keyboard support; `icy_sixel` /
`sixel-rs` / `sixel-bytes`; `terminal-size` / `terminal_size` / `xterm-query` /
`terminal-colorsaurus` / `termbg`; PNG and zlib crate benchmarks (`flate2` vs `libdeflater`
vs `zlib-rs`, `zune-png`); and the shared-memory crates (`shared_memory`, `memmap2`,
`rustix::shm`, `nix`).

## The one recommendation I will still make confidently

**Hand-roll the Kitty graphics escape codes.** This does not depend on the missing research,
because it follows from what I *did* verify about the protocol and about your requirements:

1. **The code you need is tiny.** Your entire hot path is one `format!` and one `write_all`:
   ```
   \x1b_Ga=t,i=1,f=32,s={w},v={h},t=s,q=2,O=0;{base64_of_shm_name}\x1b\\
   ```
   plus a one-time placement. There is no image decoding, no protocol negotiation, no
   multi-format dispatch. A few hundred lines including the probe, the tmux passthrough
   wrapper and the tile-grid variant.
2. **Your performance story is `t=s` shared memory, and no crate is documented to support
   it.** [MEASURED] shm was 39x faster than base64 at 1080p. A crate that only offers
   `t=d`/PNG would cost you the entire win. `ratatui-image` and `viuer` are oriented at
   *displaying picture files*, which is a different problem from *streaming a framebuffer*.
3. **You need protocol details no general crate exposes**: `q=2` to avoid the mailbox
   deadlock; `f=32` to skip Ghostty's swizzle; `a=t` + place-once to avoid the PR #13723
   placement leak; `O=0` and no `o=z` on the shm path (1.3.1 bugs); the
   `tty-graphics-protocol` filename rule for `t=t`. These are Ghostty-1.3.x-specific
   behaviours you must control directly.
4. **Version-specific workarounds need a version gate**, and you already have XTVERSION
   working [MEASURED] — trivial in your own code, awkward through a crate abstraction.

For the surrounding scaffolding my *tentative* leaning (worth revisiting with real data) is
**raw terminal handling rather than a TUI framework**: sergho is a single full-screen
framebuffer plus a status line, not a widget tree, and a diffing double-buffer is something
you would be fighting rather than using. But **do not act on that without re-running §4** —
in particular the specific question of how to place raw escape sequences inside a ratatui
frame without the diff clobbering them (`Cell::set_skip` is the mechanism I would investigate
first) remains genuinely unanswered here.

---

# 5. Performance strategy for streaming a browser framebuffer

> My performance sub-agent (which was to cover prior art — carbonyl, browsh, mpv `vo=kitty`,
> timg, chafa, notcurses — and published throughput benchmarks) was killed by the rate limit
> before reporting. **Prior art is therefore [UNVERIFIED] and I have not written it up rather
> than speculate.** What replaces it is better: **I benchmarked the real thing.** Every number
> in this section is a first-party measurement against `ghostty 1.3.1-arch2` on your machine.

## Method

All transports were measured **end-to-end with acknowledgement**, not just write time. I sent
frames with `q=0` (verbose) and timed until Ghostty's *N*-th `\e_G…;OK\e\\` reply arrived, so
the figures include Ghostty's APC parse, base64 decode, zlib inflate, and image store — but
not GPU upload or on-screen presentation. Frames were pipelined (all writes issued, then all
acks collected), which measures throughput rather than round-trip latency.

The test image is a synthetic-but-representative web page: near-white background, ~60% of the
vertical space filled with dark glyph-like runs, eight saturated colour blocks, and one noisy
photo region occupying about 1/9 of the area. **This matters** — my first attempt used a flat
repetitive frame and reported a nonsense 0.6% compression ratio.

## The headline result

**1920x1080 RGBA (8,294,400 bytes/frame):**

| transport | bytes on the wire per frame | 8-16 frames, all acked | **fps (e2e)** | wire rate |
|---|---|---|---|---|
| direct base64 `t=d,f=32` | 11,083,537 | 2018.9 ms / 8 | **4.0** | 43.9 MB/s |
| zlib L1 + `o=z` | 1,815,856 | 525.1 ms / 8 | **15.2** | 27.7 MB/s |
| zlib L6 + `o=z` | 1,689,985 | 517.6 ms / 8 | **15.5** | 26.1 MB/s |
| **POSIX shm `t=s`** | **~60** | **102.2 ms / 16** | **156.5** | 1298 MB/s (pixels) |

**1280x720 RGBA (3,686,400 bytes/frame):**

| transport | bytes/frame | frames acked | **fps (e2e)** |
|---|---|---|---|
| direct base64 | 4,926,036 | 891.9 ms / 8 | **9.0** |
| zlib L1 | 787,200 | 195.0 ms / 8 | **41.0** |
| zlib L6 | 734,147 | 181.0 ms / 8 | **44.2** |
| **POSIX shm** | ~60 | 46.1 ms / 16 | **347.4** |

**Shared memory is ~39x faster than base64 and ~10x faster than zlib at 1080p.** Your
back-of-envelope was right that 11 MB/frame of base64 is infeasible — it measures at 4 fps —
but the conclusion is not "downscale and accept a slideshow", it is "**don't put pixels on the
PTY at all**".

Two secondary observations worth noting:

- **Ghostty's PTY + base64 path runs at ~44 MB/s**, which is respectable but is a hard ceiling
  on any wire-based transport.
- **Ghostty's `o=z` path runs at ~26 MB/s of *compressed* bytes** — i.e. inflate costs real
  time per byte — yet still wins by 4x net because the payload is 6.5x smaller. Compression is
  worth it *only* if you cannot use shm.

## Compression characterisation (realistic content)

| level | 1280x720 size (% of raw) | encode | 1920x1080 size (% of raw) | encode |
|---|---|---|---|---|
| zlib L1 | 589,072 (**16.0%**) | 17.6 ms | 1,358,871 (**16.4%**) | 34.9 ms |
| zlib L3 | 570,005 (15.5%) | 22.5 ms | 1,312,138 (15.8%) | 46.7 ms |
| zlib L6 | 549,372 (14.9%) | 36.5 ms | 1,264,677 (15.3%) | 72.9 ms |
| zlib L9 | 544,083 (14.8%) | **163.3 ms** | 1,256,079 (15.1%) | **320.6 ms** |
| PNG-equivalent (filter0 + L6) | 550,628 (14.9%) | 31.0 ms | 1,267,752 (15.3%) | 76.4 ms |

**Conclusions:** real web content compresses to ~15-16%. **L1 captures nearly all of the
benefit at a fraction of the CPU** (L9 costs 9x the CPU of L1 to save 1.5% more size — never
use it in a frame loop). **PNG is pointless here**: identical size to raw zlib, more CPU
(PNG *is* zlib plus row filters, and Ghostty must additionally run it through wuffs to decode).
If you are on the wire path, use `o=z` at level 1 with `libdeflate`, and skip PNG entirely.

*(Encode times are C zlib measured via Python, so they are representative of zlib-class
performance rather than of a specific Rust crate. `libdeflater` at level 1 should beat these;
**this is the one number in §5 I would want re-measured in Rust** — see §4, unverified.)*

## Dirty rectangles

Measured at 1080p-equivalent total area, cell-aligned tiles, placements pre-created:

| tiling | bytes/frame | fps (raw) | fps (zlib L1) |
|---|---|---|---|
| 16 tiles of 160x160 | 2,185,234 | 23.8 | **88.2** |
| 4 tiles of 320x320 | 2,184,705 | 22.4 | 85.8 |
| 64 tiles of 80x80 | 2,187,232 | 19.6 | 71.7 |

Tiling helps a lot on the wire path (88 fps vs 15 fps full-frame, for ~26% of the area
changing) and shows a mild penalty for very fine tiles (64 tiles → 19.6 fps raw, i.e.
per-command overhead starts to bite). **But full-frame shm at 156 fps beats every tiling
scheme, while being far simpler.** So:

- **Primary path (shm): don't bother with dirty rectangles.** Push whole frames. The
  complexity buys nothing.
- **Wire fallback path: tile.** A grid of ~16 tiles with `a=t,i=<tile>` re-transmits and
  placements created once is the right structure. Note [SOURCE] `a=f` animation frames — the
  other way to do sub-rectangle updates — **do not work on 1.3.1** (§1a), so tiling is the
  only option until 1.4.0.

## Frame pacing and flow control — the one real hazard of shm

With shm, the PTY payload is ~60 bytes, so **PTY write-blocking gives you no backpressure
whatsoever**. You can outrun Ghostty invisibly, which risks unbounded shm churn and
last-writer-wins tearing (there is no lock between your write and Ghostty's `mmap`).

Recommended pacing, in order:

1. **Let Servo drive.** Only build and push a frame when Servo reports a new one. This is the
   primary mechanism and is usually sufficient — a browser is event-driven, not a game loop.
2. **Bound in-flight frames.** Use `q=0`, run a small reader thread that counts
   `\e_G…;OK\e\\` replies, and allow at most **2** unacknowledged frames. This gives you true
   backpressure for ~30 bytes of read per frame. ⚠️ If you do this you **must** actually drain
   stdin — [SOURCE] Ghostty's outbound mailbox blocks when full, so a non-reading client
   deadlocks the terminal's stream thread (§1a).
3. **If you would rather not read at all, use `q=2`** and rely on (1) alone, plus a frame-rate
   cap. Simpler, but no safety net.
4. **Rotate 3-4 shm object names** (`/sergho-f0..f3`) rather than reusing one, since Ghostty
   `shm_unlink()`s the object as it consumes it [MEASURED] and a single name races.

## Downscaling and viewport sizing

Options are: scale on Ghostty's side with `c=`/`r=` (scale-to-cell-box), or render Servo
smaller and let the GPU sampler upscale, or render 1:1.

**Recommendation: render Servo at exactly `cols*cell_w x rows*cell_h` and do no scaling at
all.** Rationale:
- shm makes full native resolution affordable (156 fps at 1080p), so downscaling buys nothing
  you need.
- 1:1 pixel mapping gives the sharpest text, which is the whole point of using a graphics
  protocol instead of cell glyphs.
- Scaling semantics are inconsistent between placement types [SOURCE]: normal placements with
  `c`+`r` **stretch** (no aspect preservation) while virtual `U=1` placements **letterbox**.
  Rendering 1:1 sidesteps that entirely.
- Get the exact dimensions from mode 2048's report or `CSI 14 t` — **not** `ws_xpixel`, which
  includes leftover padding (§1e/§1j).

If you *do* need to downscale (very large windows, weak GPU, battery), prefer rendering Servo
at a lower device-pixel-ratio and keeping the placement 1:1 with the image, over asking
Ghostty to rescale.

## Ghostty-side cost model

[SOURCE] Per image update Ghostty performs roughly: one `memcpy` into `LoadingImage.data`,
one `alloc.dupe` into the renderer's image map, and then **creates a brand-new GPU texture** —
the source comment notes *"We don't currently actually replace the existing texture in-place
but that is an optimization we can do later"* (`Texture.init`). So expect **~3 full-frame
copies plus a texture allocation per update** on 1.3.1. PR #13987 ("Fuse copying data and
converting pixel format") reduces one of these on `main`.

This is why `f=32` matters: [SOURCE] `f=24` adds a fourth pass
(`wuffs.swizzle.rgbToRgba`) on every frame. And it is also why the measured 156 fps is
impressive despite the copies — but budget for Ghostty using real CPU and GPU alongside Servo.

[SOURCE] Also relevant: **virtual (`U=1`) placements force a full Kitty state rebuild every
frame** (`kittyRequiresUpdate` returns true whenever `kitty_virtual` is set). Image data is
not re-copied (deduped by `transmit_time`), but placement geometry is recomputed per frame.
I did not isolate this cost — my 156 fps figure used a normal placement.
**[UNVERIFIED: the per-frame cost of `U=1` placements at 1080p.]** Since §1a recommends `U=1`
for forward-compatibility, **this is worth measuring before committing.**

## Recommended pipeline and per-frame budget

```
Servo (SoftwareRenderingContext) --RGBA--> sergho
   |
   |-- new frame ready?  (Servo-driven; no polling)
   v
[1] shm_open("/sergho-fN", O_CREAT|O_RDWR) ; ftruncate(w*h*4) ; memcpy ; close
[2] write:  \x1b_Ga=t,i=1,f=32,s=W,v=H,t=s,q=2,O=0;<b64 shm name>\x1b\\
[3] (placement created ONCE at startup, never re-issued)
[4] N = (N+1) % 4
```

**30 fps budget at 1920x1080 = 33.3 ms/frame:**

| stage | measured / estimated | notes |
|---|---|---|
| Servo paint | *not measured here* | your remaining budget: **~27 ms** |
| shm create + 8.3 MB memcpy | **6.1 ms** [MEASURED, Python] | **est. 2-4 ms in Rust** — memcpy at 8.3 MB is ~1-2 ms at typical memory bandwidth, plus 2 syscalls |
| escape sequence write | <0.1 ms | ~60 bytes |
| Ghostty parse + store + ack | **~0.3 ms marginal** [MEASURED] | derived: 16 frames acked 2.7 ms after the last write completed |
| **sergho total** | **~6.4 ms** [MEASURED] | leaves **~27 ms** for Servo at 30 fps, ~10 ms at 60 fps |

**30 fps budget at 1280x720 = 33.3 ms/frame:** sergho's share measured at **2.9 ms/frame**
(347 fps), leaving ~30 ms for Servo. **60 fps (16.7 ms) is comfortably reachable at 720p** and
plausible at 1080p if Servo can paint in ~10 ms.

## Fallback ladder

| tier | transport | measured ceiling @1080p | when |
|---|---|---|---|
| **1** | `t=s` shm, `f=32`, full frame | **156 fps** | bare Ghostty on Linux/macOS (always, unless shm fails) |
| 2 | `t=f` file in `/dev/shm` | not measured [UNVERIFIED] | shm unavailable but `/dev/shm` writable; **remember Ghostty does not delete `t=f` files — you must** |
| 3 | `t=d` + `o=z` L1, **tiled** | 88 fps (26% dirty) / 15 fps (full frame) | tmux passthrough, or any non-local transport |
| 4 | `t=d` + `o=z` L1, full frame | 15.2 fps | simplest wire path |
| 5 | truecolour **octant** cell renderer | **241 fps** (half-block, 95x88) | no graphics at all; tmux without passthrough |
| — | `t=d` raw base64 | 4.0 fps | never use this |

⚠️ Note tier 2 and tier 3 are **[UNVERIFIED] in combination with each other's constraints**:
`t=f` in `/dev/shm` worked in my probe [MEASURED], but I did not benchmark it, and [SOURCE]
`o=z` must **not** be combined with `t=s` on 1.3.1 (it always fails).

## Prior art — not researched

**[UNVERIFIED / NOT RESEARCHED]** carbonyl, browsh, mpv `vo=kitty`, timg, chafa video mode,
notcurses blitters, yazi. The sub-agent tasked with this died before reporting and I did not
substitute guesses. My working hypothesis — that carbonyl uses cell-based half-block/quadrant
rendering with 24-bit colour and aggressive cell diffing rather than a graphics protocol — is
**unverified**; do not cite it. My own cell-renderer measurement (241 fps) is at least
consistent with that approach being viable.

---

# 6. Ghostty feature inventory for sergho

Per the addendum request. **Supported?** and **evidence** columns are the load-bearing ones.
"Since" is marked *unverified* wherever I did not find a release note pinning it — I have not
guessed. **Terminfo?** answers whether `infocmp -x xterm-ghostty` reveals it (checked locally)
or whether it is **probe-only**.

## 6a. Graphics

| Feature | Supported in 1.3.1? | Since | Terminfo? | How sergho uses it | Evidence |
|---|---|---|---|---|---|
| Kitty graphics, overall | **YES** | unverified | **probe-only** | The entire display path | [MEASURED] `a=q` → `OK` |
| `t=d` direct base64 | YES | unverified | probe-only | Wire fallback (4 fps raw / 15 fps zlib) | [MEASURED] |
| `t=f` file | YES, file **not** deleted | unverified | probe-only | Tier-2 fallback via `/dev/shm`; you must unlink | [MEASURED] |
| `t=t` temp file | YES — needs temp dir **and** `tty-graphics-protocol` in the name; Ghostty deletes it | unverified | probe-only | Rarely; `t=s` is better | [MEASURED] exact error strings |
| **`t=s` POSIX shm** | **YES on Linux** — Ghostty `shm_unlink()`s it | PR #2064 (2024-08) | probe-only | **Primary transport. 156 fps @1080p** | [MEASURED] + [SOURCE] |
| `f=24` RGB | YES | unverified | probe-only | **Avoid** — costs a swizzle per frame | [MEASURED] + [SOURCE] |
| `f=32` RGBA | YES (default) | unverified | probe-only | **Use this** — matches Servo, no conversion | [MEASURED] |
| `f=100` PNG | YES (wuffs) | unverified | probe-only | Not useful — same size as zlib, more CPU | [MEASURED] |
| `o=z` zlib | YES; **broken with `t=s`** on 1.3.1 | unverified | probe-only | Wire fallback only, level 1 | [MEASURED] + [SOURCE] |
| Chunked `m=0/1` | YES, `t=d` only, no chunk-size cap | unverified | probe-only | Needed for the wire path; 4096-byte chunks | [MEASURED] + [SOURCE] |
| Placement `a=T`/`a=p`, `p=`, `z=`, crop `x,y,w,h`, `X,Y`, `c=`/`r=` | YES | unverified | probe-only | Create placement **once**; `z<0` to put page under a status line | [SOURCE] |
| `P,Q,H,V` relative placements | **NO** (parsed, discarded) | 1.4.0 (PR #13939) | probe-only | Unavailable | [SOURCE] |
| **Unicode placeholders `U=1`** | **YES**, incl. 3rd-diacritic 32-bit ids | unverified | probe-only | Forward-compatible placement; only tmux-viable option | [MEASURED] binary strings + [SOURCE] |
| Deletion `a=d` (all variants) | YES; **`d=r`/`d=R` deletes everything (bug)**; never replies | unverified | probe-only | Cleanup on exit (`a=d,d=A`); avoid ranges | [MEASURED] + [SOURCE] |
| **Animation `a=f`/`a=a`/`a=c`** | **NO** | 1.4.0 (PR #13943, 2026-08-21) | probe-only | **Unusable** — tile instead of frame-updating | [MEASURED] no reply + [SOURCE] |
| `a=q` query | YES, but **does not validate payload** | unverified | probe-only | One-shot capability probe (needs `i=`≠0) | [MEASURED] |
| `q=0/1/2` quiet levels | YES | unverified | probe-only | **`q=2` per frame** to avoid mailbox deadlock; `q=0` for bounded flow control | [SOURCE] |
| `image-storage-limit` | **320,000,000** default, **per screen** (2x per surface); LRU-ish eviction | unverified | n/a (config) | Irrelevant if you reuse one image id | [MEASURED] config + binary eviction strings |
| Max image dims | 10000 x 10000; max payload 400 MiB | unverified | probe-only | Non-binding for terminal-sized viewports | [SOURCE] |
| **Sixel** | **NO — deliberate, permanent** | n/a | absent | Don't build it | [MEASURED] x4 + discussion #2496 |
| **iTerm2 OSC 1337 images** | **NO** | n/a | absent | Don't build it | [MEASURED] oracle → INVALID |

## 6b. Input

| Feature | Supported? | Since | Terminfo? | How sergho uses it | Evidence |
|---|---|---|---|---|---|
| Kitty keyboard, all 5 flags | **YES** (`CSI ?31u`) | unverified | **`fullkbd` bool — YES, terminfo-visible** | `CSI ? 1049 h` **then** `CSI > 31 u`; pop with `CSI < u` | [MEASURED] live + header + `infocmp` |
| **Key release events** | **YES** (`\e[97;1:3u`) — needs flag 2, **and flag 8 for Enter/Tab/Backspace and bare modifiers** | unverified | via `fullkbd` | Real `keydown`/`keyup` for Servo. **Use flags=31** | [MEASURED] key-encoder oracle + [SOURCE] |
| Repeat (`:2`) events | **NO on Linux** (GTK hardcodes press) | n/a | — | Synthesise auto-repeat from press-without-release | [MEASURED] + [SOURCE] |
| Bare modifier keys | YES with flag 8 (`\e[57441u` / `;1:3u`) | unverified | via `fullkbd` | Shift-drag, Ctrl-click, modifier state | [MEASURED] |
| Flag stack | depth 8, wrapping; **per-screen, alt screen starts empty** | unverified | — | 🔴 Enter alt screen **first** | [SOURCE] |
| Functional key coverage | 81 of kitty's ~110; no MENU/media/hyper/meta/ISO_LEVEL3-5 | unverified | — | Accept the gap; map what exists | [SOURCE] |
| SGR mouse 1006 | YES (1-based coords) | unverified | **`XM`/`xm` — visible** | Fallback mouse mode | [MEASURED] |
| **SGR-pixels mouse 1016** | **YES** (**0-based**, can be **negative**, **no dedup/throttle**) | unverified | **probe-only** | Pixel-exact mouse → Servo. Clamp and coalesce | [MEASURED] + [SOURCE] |
| Motion 1000/1002/1003 | YES | unverified | 1006+1000 only in `xm` | `1003` for hover/`:hover` CSS | [MEASURED] |
| Focus events 1004 | YES, **emits state on enable** | unverified | **`fe`/`fd` — visible** | Pause rendering when unfocused; blur/focus DOM events | [MEASURED] + [SOURCE] |
| Wheel | **Discrete only, never pixel deltas**; `mouse-scroll-multiplier` **is app-facing** (`discrete:3` = 3 events/detent, vertical only) | prefix syntax since 1.2.1 | — | Do your own kinetic scrolling | [SOURCE] |
| 🔴 `mouse-reporting=false` / `toggle_mouse_reporting` | YES — user can kill mouse reporting **undetectably** | 1.3.0 (PR #8430/#9282) | n/a (config) | **Requires full keyboard drivability (link hints)** | [MEASURED] config+action exist; [SOURCE] |
| XTSHIFTESCAPE `CSI > Ps s` | YES | unverified | probe-only | Control whether Shift steals the mouse | [SOURCE] |
| Bracketed paste 2004 | YES | unverified | **`BE`/`BD`/`PS`/`PE` — visible** | Paste into form fields | [MEASURED] |

## 6c. Geometry, sync, and colour

| Feature | Supported? | Since | Terminfo? | How sergho uses it | Evidence |
|---|---|---|---|---|---|
| `TIOCGWINSZ` pixel fields | YES, but = **screen minus padding**, up to `cell-1` too large | unverified | n/a | Cheap approximation + change detection **only** | [MEASURED] 952 vs 950 |
| `CSI 14 t` text area px | YES → `CSI 4;h;w t`; **exact grid, padding excluded** | unverified | probe-only | Authoritative viewport size | [MEASURED] + [SOURCE] |
| `CSI 16 t` cell px | YES → `CSI 6;20;10 t` | unverified | probe-only | Cell size for the fallback renderer and DPR maths | [MEASURED] |
| `CSI 18 t` area in cells | YES → `CSI 8;88;71 t` | unverified | probe-only | Grid dimensions | [MEASURED] |
| `CSI 15/19/11/13 t` | **NO** (silent) | n/a | — | Unavailable | [MEASURED] |
| Window manipulation XTWINOPS | **NO** (deliberate) | n/a | — | n/a — correct security posture | [SOURCE] |
| **Mode 2048 in-band resize** | **YES**; reports on enable; `CSI 48;rows;cols;h_px;w_px t`; also fires on **font-size change** | unverified | **probe-only** | **Replaces SIGWINCH+ioctl entirely.** One `poll()` loop for input+resize | [MEASURED] `\e[48;88;95;1760;950t` + [SOURCE] |
| SIGWINCH | YES, fires on pixel-only changes too | unverified | n/a | Fallback under tmux | [SOURCE] |
| **Mode 2026 synchronized output** | **YES**; ⚠️ **1000 ms watchdog**, auto-cleared on resize | unverified | **`Sync` — visible** (+ XTGETTCAP) | Wrap cell-renderer repaints; keep frames well under 1 s | [MEASURED] + [SOURCE] |
| **Mode 2027 grapheme clustering** | **YES — and ON by default** (`;1$y`) | unverified | probe-only | Correct width for emoji/CJK in the status bar and cell fallback | [MEASURED] |
| **Mode 2031 colour-scheme reporting** | **YES**; `DSR ?996 n` → `CSI ?997;2n` (2 = dark) | unverified | probe-only | Set Servo's `prefers-color-scheme`; live-update on theme change | [MEASURED] |
| OSC 10/11/12 colour queries | YES (`rgb:RRRR/GGGG/BBBB`) | unverified | probe-only | Match page background to terminal theme; `canvas` default colours | [MEASURED] |
| OSC 4 / 104 palette get/set | YES | unverified | `ccc`, `initc` | Palette for the cell fallback renderer | [MEASURED] |
| OSC 21 kitty colour protocol | YES | unverified | probe-only | Bulk colour query in one round-trip | [MEASURED] oracle |
| Truecolour | YES | unverified | **`Tc`, `RGB`, `setrgbf`/`setrgbb` — visible** | Essential for the cell fallback | [MEASURED] |
| Styled/coloured underlines (SGR 4:3, 58) | YES | unverified | **`Su` (= coloured underlines), `Smulx`, `Setulc` — visible** | Spelling-style squiggles; **`Setulc` also encodes placement ids for `U=1`** | [MEASURED] + source comment |

## 6d. OSC and integration

| Feature | Supported? | Since | Terminfo? | How sergho uses it | Evidence |
|---|---|---|---|---|---|
| **OSC 8 hyperlinks** | YES | unverified | **probe-only** | Make status-bar/tab URLs clickable; OS-level link opening | [MEASURED] oracle → HYPERLINK_START/END |
| **OSC 52 clipboard write** | YES (`clipboard-write = allow` default) | unverified | **`Ms` — visible** | Copy page selection to system clipboard | [MEASURED] |
| **OSC 52 clipboard read** | YES but **`clipboard-read = ask`** — GUI prompt, may be denied, may be slow | unverified | `Ms` | Paste into form fields. **Always time out** | [MEASURED] (worked, ~2 s late) + [SOURCE] |
| **OSC 22 pointer shape** | **YES**, accepts **W3C CSS cursor names** | unverified | probe-only | 🌟 **Map Servo's hit-test cursor straight to the pointer** — hand over links, I-beam over text, resize over handles. Near-1:1 with CSS `cursor` | [MEASURED] oracle + [SOURCE] name list |
| OSC 9 notifications | YES | unverified | probe-only | `Notification` API; download-complete | [MEASURED] |
| **OSC 9;4 ConEmu progress** | **YES** | 1.3.0 (PR #3125) | probe-only | 🌟 **Page-load progress bar in the Ghostty tab** | [MEASURED] oracle → CONEMU_PROGRESS_REPORT |
| OSC 777 notify (title+body) | YES | unverified | probe-only | Richer notifications than OSC 9 | [MEASURED] |
| **OSC 99 kitty notifications** | **NO** | n/a | — | Use OSC 9 / OSC 777 instead | [MEASURED] 7 syntaxes → INVALID; [SOURCE] no parser |
| OSC 133 semantic prompts | YES | unverified | probe-only | Marginal for a browser; useful if you embed a terminal pane | [MEASURED] |
| OSC 7 cwd | YES | unverified | probe-only | Report the page's origin/download dir to Ghostty | [MEASURED] |
| **OSC 66 kitty text sizing** | **YES** | unverified | probe-only | 🌟 Multi-cell-height headings / zoom in the cell fallback renderer | [MEASURED] oracle → KITTY_TEXT_SIZING |
| OSC 5522 kitty clipboard, OSC 3008 context | YES | unverified | probe-only | Not needed | [SOURCE] |
| XTVERSION `CSI > 0 q` | YES → `DCS >\|ghostty 1.3.1-arch2 ST` (**lowercase**) | unverified | **`XR`/`xr` — visible** | **Primary runtime detection**, incl. through tmux passthrough | [MEASURED] |
| DA1 `CSI c` | YES → `CSI ?62;22;52c` (`52` = clipboard; no `4` = no sixel) | unverified | probe-only | Bounds probe waits (always answered) | [MEASURED] |
| DA2 `CSI > c` | YES → `CSI >1;10;0c`, **hardcoded, no version** | unverified | **`RV`/`rv` — visible** | Don't version-sniff from it | [MEASURED] |
| DA3 `CSI = c` | **NO** | n/a | — | Unavailable | [MEASURED] |
| **DECRQM `CSI ? Ps $ p`** | YES → `;0` unknown / `;1` set / `;2` reset | unverified | probe-only | 🌟 **The cleanest per-feature probe Ghostty offers.** Use for 1016, 2048, 2026, 2031 | [MEASURED] across 20 modes |
| XTGETTCAP `DCS + q` | YES; **one DCS per cap**; ⚠️ **no reply at all for unknown caps** | unverified | n/a | Read `TN`/`RGB`/`colors`; **always time out** | [MEASURED] + [SOURCE] |
| DECSTR `CSI ! p` soft reset | **NO** | n/a | — | Use RIS or explicit mode resets | [SOURCE] |
| Ghostty env vars | `TERM=xterm-ghostty`, `TERM_PROGRAM=ghostty`, `TERM_PROGRAM_VERSION`, `GHOSTTY_*` | unverified | n/a | ⚠️ **Do NOT use for detection — inherited by all children** | [MEASURED] (still set inside tmux) |
| tmux control mode (DCS `p`, 1000) | Present in 1.3.1 | unverified | probe-only | Not needed by sergho; explains Ghostty's tmux integration | [MEASURED] binary strings + [SOURCE] |
| **Internal sprite font: half/quadrant/sextant/octant blocks + box drawing** | **YES — all of it, drawn by Ghostty itself** | unverified | n/a | 🌟 **Font-independent cell fallback renderer at 2x4 subcell resolution** | [MEASURED] `ghostty +show-face` on 15 codepoints |

## 6e. Not applicable / explicitly out of scope

Custom shaders, background images, quick terminal, splits/tabs, command palette, secure
input, `+boo`, themes — all irrelevant to sergho, as you noted. `ghostty +list-actions` (74
actions, enumerated locally) is about *user* keybindings and is not addressable from inside a
running program; there is no escape sequence to trigger a Ghostty action, so sergho cannot and
should not try to drive them.

---

# 7. Open risks / things to verify empirically

Ranked by how much damage a wrong assumption would do.

### Blocking risks — resolve before building the render loop

1. 🔴 **The `U=1` per-frame cost is unmeasured.** [SOURCE] Virtual placements force a full
   Kitty state rebuild each frame. §1a recommends `U=1` for forward-compatibility, but my
   156 fps figure used a *normal* placement. **Benchmark `U=1` + shm at 1080p before
   committing to it.** If it is slow, prefer `a=t` + one normal placement and gate on version.
2. 🔴 **Whether `a=t` (transmit-only) actually updates an existing placement's pixels on
   1.3.1.** My whole recommendation ("transmit each frame, place once") depends on it. I
   measured `a=t` 500x with a pre-created placement and saw no errors and no memory growth,
   but **I never visually confirmed the displayed image changed.** Verify by eye immediately —
   this is a 10-minute test and everything rests on it.
3. 🔴 **1.3.1 vs 1.4.0 behaviour divergence.** [SOURCE] On 1.3.1 retransmitting an id *keeps*
   placements (convenient, and what my recommendation exploits); on 1.4.0 retransmit *clears*
   them (PR #13723). **Whatever you build must be version-gated via XTVERSION**, or use `U=1`
   which is stable across both. 1.4.0 also brings animation, relative placements, and a
   security advisory's worth of fixes.
4. 🔴 **shm tearing.** There is no lock between your `memcpy` and Ghostty's `mmap`. Rotating 4
   names makes a collision unlikely but not impossible. Verify visually under sustained load;
   if you see tearing, increase the rotation depth or add ack-based flow control (§5).

### Correctness risks

5. **Mode 1016 negative and 0-based coordinates.** [SOURCE] Coordinates are 0-based (1006 is
   1-based) and can be negative inside window padding. Test clicks in the extreme corners and
   inside the 2 px padding.
6. **Viewport sizing off-by-cell.** [MEASURED] `ws_xpixel` can exceed `cols*cell_w` by up to
   `cell-1`. Verify your chosen source (mode 2048 vs `CSI 14 t` vs derived) agrees at several
   window sizes, and after a **font-size change** (Ctrl+plus), which resizes pixels without
   changing rows/cols.
7. **Alt-screen ordering for kitty keyboard flags.** [SOURCE] Alt screen starts with flags
   off. Verify keyup still works after `CSI ? 1049 h`; assert it in a test.
8. **Mode 2026's 1000 ms watchdog.** [SOURCE] Verify no code path holds BSU across a Servo
   layout, an OSC 52 read, or a disk write.
9. **Kitty keyboard flag restoration on exit/crash.** If sergho dies with flags=31 pushed, the
   user's shell may behave oddly. Ghostty force-disables on child exit [SOURCE], but verify —
   and install a panic hook that emits `CSI < u` + `CSI ? 1049 l` + `a=d,d=A`.
10. **`d=r` range delete is broken on 1.3.1** [SOURCE] — deletes everything. Make sure no
    cleanup path uses it.

### Unverified because sub-agents died (re-run these)

11. ⚠️ **The entire Rust crate landscape (§4).** No data on ratatui, crossterm (including
    whether it parses `KeyEventKind::Release`, exposes mode 1016, or returns pixel
    `WindowSize`), ratatui-image, termwiz, sixel crates, geometry-query crates, or
    zlib/PNG/shm crate choices. **Highest-value single follow-up.**
12. ⚠️ **Prior art (§5)**: carbonyl, browsh, mpv `vo=kitty`, timg, chafa, notcurses, yazi.
    Likely to contain solved problems you would otherwise re-solve.
13. ⚠️ **tmux + Unicode placeholders**: whether tmux 3.7c round-trips fg colour, underline
    colour, and 3 combining diacritics per cell well enough for placeholders to survive
    redraws. The one experiment that could upgrade tmux from tier 3 to tier 2.
14. ⚠️ **Whether images visibly survive/vanish across tmux redraws.** I confirmed the
    *mechanism* but not the *visual outcome*.
15. ⚠️ **Rust-side zlib encode cost.** My 34.9 ms (L1 @1080p) is C zlib via Python.
    `libdeflater` should be faster. Only matters for the wire fallback.
16. ⚠️ **chafa's symbol-set / colour-selection trade-offs** for the octant renderer.

### Environment and behavioural risks

17. **OSC 52 read is user-gated** [MEASURED]. `clipboard-read = ask` is the default; my read
    succeeded but arrived ~2 s late, and [SOURCE] no reply comes at all if the user declines.
    Paste must be non-blocking and must degrade gracefully. **Also investigate why it
    succeeded** — possibly because the same surface had just written it.
18. **The user can silently disable mouse reporting** [MEASURED config + action, SOURCE
    behaviour]. Undetectable. **sergho must be fully keyboard-drivable.** Treat this as a
    product requirement.
19. **`t=t` deletes your file; `t=f` does not** [MEASURED]. Leaking `t=f` temp files is an easy
    bug — you own the unlink.
20. **`image-storage-limit` is per screen and doubles per surface** [SOURCE]; eviction is
    unplaced-first then oldest. Reusing one image id makes this a non-issue, but a tiled
    renderer with many ids should stay well under 320 MB.
21. **This is a `tip`-channel Arch build** (`1.3.1-arch2`, Zig 0.15.2), not an upstream
    release tarball. Behaviour should match `v1.3.1`, and everything I measured did — but
    distro patches exist in principle. Note the `a=f` discrepancy in §1a (source says it
    returns an error message; I measured silence) as a possible instance.
22. **OpenGL renderer on this machine** (`renderer.generic.Renderer(renderer.OpenGL)`, GDK
    with `gles-api,vulkan` disabled). Ghostty's Metal path on macOS may have different image
    performance. All §5 numbers are Linux/OpenGL.
23. **My benchmarks used `q=0` and drained every ack**, which is *not* the recommended
    production configuration (`q=2`, no reads). `q=2` should be marginally faster. Re-measure
    once the real loop exists.
24. **Servo's own paint time is entirely unmeasured** and is the dominant term in the frame
    budget. The terminal side has ~6 ms of overhead at 1080p; whether you hit 30 fps is
    essentially a Servo question, not a Ghostty question.

---

## Appendix: raw probe artifacts

All in `.../scratchpad/`:

| file | contents |
|---|---|
| `probe.py` / `probe-out.txt` | DA1/DA2/DA3, XTVERSION, XTWINOPS 11-19t, 20 DECRQM modes, kitty kbd query, kitty gfx mediums, XTGETTCAP, sixel, OSC 1337 |
| `probe2.py` / `probe2-out.txt` | OSC colour queries, mode 2031/2048 live behaviour, OSC 7/8/9/22/52/66/99/133/777, graphics deep probes (all mediums, PNG, chunking, `U=1`, 9 delete variants), first throughput pass |
| `probe3.py` / `probe3-out.txt` | Realistic web-page frame; zlib L1/L3/L6/L9 + PNG-equivalent sizes and encode times; acked end-to-end fps for direct/zlib at 720p and 1080p |
| `probe4.py` / `probe4-out.txt` | **shm end-to-end fps**, definitive animation tests, `t=t` naming rules, `t=f` path tests, dirty-rect tiling, cell-fallback fps |
| `probe5.py` / `probe5-out.txt` | tmux 3.7c passthrough at off/on/all in an isolated `tmux -L sergho-probe` server |
| `probe6.py` / `probe6-out.txt` | 500-frame RSS leak test across three placement patterns |
| `oscprobe.c`, `osc99.c` | OSC oracle linked against the installed `libghostty-vt` 1.3.1 |
| `keyprobe.c` | Key-encoder oracle proving key-release byte sequences |
| `gh/` | Local clone of `ghostty-org/ghostty` at tag `v1.3.1` (commit `332b2ae`) |

---

## Cross-reference: §4 and the prior-art gap are covered elsewhere

After finishing this report I found a sibling research file in the same directory,
**`prior-art-and-crates.md`**, written by a parallel research track on the same day. Its
table of contents indicates it covers precisely the two areas my sub-agents died before
reaching:

- **`## 1. Prior art`** — the carbonyl / browsh / etc. survey missing from my §5.
- **`## 2. Rust TUI stack (versions as of 2026-09-03)`** — the crate landscape missing from
  my §4, including a "Recommended dependency list for milestone 1" and a section headed
  *"Hand-rolled Kitty graphics protocol fallback / XTWINOPS querying (if not fully covered by
  crossterm/ratatui-image)"*.

**Read that file for §4 and for prior art; treat my §4 as superseded by it.** I have not
merged its contents here (I did not read it in full, to avoid restating it inaccurately), and
I have not cross-checked its crate versions against my own findings. Two points worth
reconciling explicitly when you do:

1. Its section heading implies hand-rolling Kitty graphics is a *fallback* to
   crossterm/ratatui-image. My §4 recommends hand-rolling as the *primary* approach — because
   `t=s` shared memory is the entire performance story (39x faster than base64, [MEASURED])
   and I found no evidence any crate supports that medium. **If that file's crate research
   shows a crate that does support `t=s`, it wins; if not, hand-roll.**
2. Whether crossterm actually parses key **release** events and exposes mode **1016** decides
   whether you can use it for input at all, given §1c/§1j. That is the single most important
   crate question for sergho.

*(Also present: `servo-embedding.md`, covering the engine side — out of scope for this report.)*

**Note on repository state:** I did not create, modify or delete anything under
the sergho repository, as instructed. `git status` there shows an untracked `docs/PLAN.md`
created at 20:58 by a different track, not by me. All of my artifacts live under
`scratchpad/`.

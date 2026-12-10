//! kitty-probe: the two "ten-minute checks" from docs/PLAN.md section 9, plus
//! the
//! detection ladder from section 2, run against a live terminal.
//!
//!   A. Does a transmit-only (`a=t`) retransmission of an image id visibly
//!   update a
//!      placement that was created once? The whole render loop design rests on
//!      this.
//!   B. What does a Unicode-placeholder (`U=1`) placement cost per frame
//!   compared with a
//!      normal placement, at the same image size?
//!
//! Run it from a *bare* Ghostty window, not inside tmux:
//!
//!   cargo run --release --manifest-path tools/kitty-probe/Cargo.toml
//!
//! It appends a report to docs/research/kitty-probe-results.md (or
//! ./kitty-probe-results.md
//! when run from elsewhere) and prints the same report to stdout on exit.

use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;

/// First 30 entries of kitty's rowcolumn-diacritics table (row/column encoding
/// for U=1).
const DIACRITICS: [u32; 30] = [
  0x0305, 0x030D, 0x030E, 0x0310, 0x0312, 0x033D, 0x033E, 0x033F, 0x0346,
  0x034A, 0x034B, 0x034C, 0x0350, 0x0351, 0x0352, 0x0357, 0x035B, 0x0363,
  0x0364, 0x0365, 0x0366, 0x0367, 0x0368, 0x0369, 0x036A, 0x036B, 0x036C,
  0x036D, 0x036E, 0x036F,
];
const PLACEHOLDER: char = '\u{10EEEE}';
const IMAGE_ROW: usize = 4; // terminal row (1-based) where the image is placed
const BENCH_FRAMES: usize = 90;
const MAX_IN_FLIGHT: usize = 3; // shm names rotate over 4; keep one spare
/// Pace of the visual (human-judged) passes. Slow on purpose.
const SLOW_FRAME: Duration = Duration::from_millis(500);
const SLOW_FRAMES: usize = 24;
const SLOW_FRAMES_SHORT: usize = 12;

// ---------------------------------------------------------------- terminal
// plumbing

struct RawMode {
  orig: libc::termios,
}

impl RawMode {
  fn enable() -> io::Result<Self> {
    unsafe {
      if libc::isatty(0) == 0 {
        return Err(io::Error::other("stdin is not a tty"));
      }
      let mut orig: libc::termios = std::mem::zeroed();
      if libc::tcgetattr(0, &mut orig) != 0 {
        return Err(io::Error::last_os_error());
      }
      let mut raw = orig;
      libc::cfmakeraw(&mut raw);
      if libc::tcsetattr(0, libc::TCSANOW, &raw) != 0 {
        return Err(io::Error::last_os_error());
      }
      Ok(Self { orig })
    }
  }
}

impl Drop for RawMode {
  fn drop(&mut self) {
    unsafe {
      libc::tcsetattr(0, libc::TCSANOW, &self.orig);
    }
  }
}

struct Term {
  out: io::StdoutLock<'static>,
  inbuf: Vec<u8>,
}

impl Term {
  fn new() -> Self {
    Self {
      out: io::stdout().lock(),
      inbuf: Vec::new(),
    }
  }

  fn write(&mut self, bytes: &[u8]) {
    self.out.write_all(bytes).expect("stdout write");
  }

  fn writes(&mut self, s: &str) {
    self.write(s.as_bytes());
  }

  fn flush(&mut self) {
    self.out.flush().expect("stdout flush");
  }

  /// Read stdin until `pred(buffer)` holds or `timeout` passes. Returns whether
  /// it held.
  fn read_until(
    &mut self,
    timeout: Duration,
    pred: impl Fn(&[u8]) -> bool,
  ) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
      if pred(&self.inbuf) {
        return true;
      }
      let now = Instant::now();
      if now >= deadline {
        return false;
      }
      let remaining = (deadline - now).as_millis().min(i32::MAX as u128) as i32;
      let mut pfd = libc::pollfd {
        fd: 0,
        events: libc::POLLIN,
        revents: 0,
      };
      let r = unsafe { libc::poll(&mut pfd, 1, remaining) };
      if r < 0 {
        if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
          continue;
        }
        return pred(&self.inbuf);
      }
      if r == 0 {
        return pred(&self.inbuf);
      }
      let mut tmp = [0u8; 4096];
      let n = unsafe {
        libc::read(0, tmp.as_mut_ptr() as *mut libc::c_void, tmp.len())
      };
      if n <= 0 {
        return pred(&self.inbuf);
      }
      self.inbuf.extend_from_slice(&tmp[..n as usize]);
    }
  }

  fn take(&mut self) -> Vec<u8> {
    std::mem::take(&mut self.inbuf)
  }

  /// Blocking single key. Ctrl-C and `q` abort the run.
  fn read_key(&mut self) -> io::Result<u8> {
    self.inbuf.clear();
    if !self.read_until(Duration::from_secs(600), |b| !b.is_empty()) {
      return Err(io::Error::other("no key pressed within 10 minutes"));
    }
    let b = self.take()[0];
    if b == 0x03 || b == b'q' {
      return Err(io::Error::other("aborted by user"));
    }
    Ok(b)
  }

  fn goto(&mut self, row: usize, col: usize) {
    self.writes(&format!("\x1b[{row};{col}H"));
  }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
  hay.windows(needle.len()).any(|w| w == needle)
}

/// Parse `CSI <code> ; a ; b t` out of a reply buffer.
fn parse_csi_t(buf: &[u8], code: u32) -> Option<(usize, usize)> {
  let prefix = format!("\x1b[{code};");
  let start = buf
    .windows(prefix.len())
    .position(|w| w == prefix.as_bytes())?
    + prefix.len();
  let rest = &buf[start..];
  let end = rest.iter().position(|&c| c == b't')?;
  let body = std::str::from_utf8(&rest[..end]).ok()?;
  let mut it = body.split(';');
  let a = it.next()?.parse().ok()?;
  let b = it.next()?.parse().ok()?;
  Some((a, b))
}

fn query_t(t: &mut Term, code: u32, reply_code: u32) -> Option<(usize, usize)> {
  t.take();
  t.writes(&format!("\x1b[{code}t"));
  t.flush();
  let prefix = format!("\x1b[{reply_code};");
  let ok = t.read_until(Duration::from_millis(800), |b| {
    contains(b, prefix.as_bytes()) && b.ends_with(b"t")
  });
  let buf = t.take();
  if ok {
    parse_csi_t(&buf, reply_code)
  } else {
    None
  }
}

// ---------------------------------------------------------------- frames and
// transport

struct Frame {
  w: usize,
  h: usize,
  buf: Vec<u8>,
  row: Vec<u8>,
}

impl Frame {
  fn new(w: usize, h: usize) -> Self {
    Self {
      w,
      h,
      buf: vec![0; w * h * 4],
      row: vec![0; w * 4],
    }
  }

  /// Hue-shifting background, a white vertical bar moving right, a black
  /// horizontal bar
  /// moving down. Built as one row then memcpy'd, so it stays cheap even in
  /// debug builds.
  fn render(&mut self, i: usize) {
    let (r, g, b) = hue_rgb((i * 6) as u32);
    for x in 0..self.w {
      self.row[x * 4..x * 4 + 4].copy_from_slice(&[r, g, b, 255]);
    }
    let bar_x = (i * 12) % self.w;
    let bar_end = (bar_x + 10).min(self.w);
    for x in bar_x..bar_end {
      self.row[x * 4..x * 4 + 4].copy_from_slice(&[255, 255, 255, 255]);
    }
    let stride = self.w * 4;
    for y in 0..self.h {
      self.buf[y * stride..(y + 1) * stride].copy_from_slice(&self.row);
    }
    let sy = (i * 8) % self.h;
    for y in sy..(sy + 6).min(self.h) {
      for px in self.buf[y * stride..(y + 1) * stride]
        .as_chunks_mut::<4>()
        .0
      {
        *px = [0, 0, 0, 255];
      }
    }
  }

  fn bytes(&self) -> usize {
    self.buf.len()
  }
}

fn hue_rgb(h: u32) -> (u8, u8, u8) {
  let hp = h % 360;
  let x = ((hp % 60) as f32 / 60.0 * 255.0) as u8;
  match hp / 60 {
    0 => (255, x, 0),
    1 => (255 - x, 255, 0),
    2 => (0, 255, x),
    3 => (0, 255 - x, 255),
    4 => (x, 0, 255),
    _ => (255, 0, 255 - x),
  }
}

/// Rotating POSIX shared-memory names. Ghostty `shm_unlink`s each object as it
/// reads it,
/// so every frame gets a fresh object and the names cycle to avoid clobbering
/// one that
/// has not been read yet.
struct ShmRing {
  base: String,
  n: usize,
}

impl ShmRing {
  fn new(base: &str) -> Self {
    Self {
      base: base.to_string(),
      n: 0,
    }
  }

  fn name(&self, k: usize) -> String {
    format!("/{}-{}", self.base, k % 4)
  }

  /// `a=t` transmit-only over `t=s`. Returns the time spent on our side (memcpy
  /// + escape).
  fn transmit(
    &mut self,
    t: &mut Term,
    id: u32,
    fr: &Frame,
    quiet: u8,
  ) -> io::Result<()> {
    let name = self.name(self.n);
    self.n += 1;
    let path = format!("/dev/shm{name}");
    // Our object from four frames ago, if the terminal has not unlinked it yet
    let _ = std::fs::remove_file(&path);
    std::fs::OpenOptions::new()
      .write(true)
      .create_new(true)
      .mode(0o600)
      .open(&path)?
      .write_all(&fr.buf)?;
    let b64 = B64.encode(name.as_bytes());
    t.writes(&format!(
      "\x1b_Ga=t,i={id},f=32,s={},v={},t=s,q={quiet};{b64}\x1b\\",
      fr.w, fr.h
    ));
    t.flush();
    Ok(())
  }

  fn cleanup(&self) {
    for k in 0..4 {
      let _ = std::fs::remove_file(format!("/dev/shm{}", self.name(k)));
    }
  }
}

/// `a=t` over `t=d` (direct, base64, 4096-byte chunks). Diagnostic path only.
fn transmit_direct(t: &mut Term, id: u32, fr: &Frame, quiet: u8) {
  let b64 = B64.encode(&fr.buf);
  let bytes = b64.as_bytes();
  let mut pos = 0;
  let mut first = true;
  while pos < bytes.len() {
    let end = (pos + 4096).min(bytes.len());
    let more = if end < bytes.len() { 1 } else { 0 };
    if first {
      t.writes(&format!(
        "\x1b_Ga=t,i={id},f=32,s={},v={},t=d,q={quiet},m={more};",
        fr.w, fr.h
      ));
      first = false;
    } else {
      t.writes(&format!("\x1b_Gm={more};"));
    }
    t.write(&bytes[pos..end]);
    t.write(b"\x1b\\");
    pos = end;
  }
  t.flush();
}

/// Count `OK` acknowledgements in whatever APC responses are pending; collect
/// anything else.
fn drain_acks(
  t: &mut Term,
  timeout: Duration,
  errs: &mut Vec<String>,
) -> usize {
  if !t.read_until(timeout, |b| b.ends_with(b"\x1b\\")) {
    return 0;
  }
  let buf = t.take();
  let mut count = 0;
  for seg in buf.split(|&c| c == 0x1b) {
    if let Some(body) = seg.strip_prefix(b"_G") {
      if contains(body, b";OK") {
        count += 1;
      } else if !body.is_empty() && body != b"\\" {
        errs.push(
          String::from_utf8_lossy(body)
            .trim_end_matches('\\')
            .to_string(),
        );
      }
    }
  }
  count
}

struct Bench {
  sent: usize,
  acks: usize,
  elapsed: Duration,
  our_share: Duration,
  errs: Vec<String>,
  stalled: bool,
}

impl Bench {
  fn summary(&self, label: &str, frame_bytes: usize) -> String {
    let fps = self.acks as f64 / self.elapsed.as_secs_f64().max(1e-9);
    let mbps = fps * frame_bytes as f64 / 1e6;
    let share_ms = self.our_share.as_secs_f64() * 1e3 / self.sent.max(1) as f64;
    let mut s = format!(
      "{label}: {} frames sent, {} acked in {:.2}s => {:.1} fps ({:.0} MB/s); our side {:.2} ms/frame",
      self.sent,
      self.acks,
      self.elapsed.as_secs_f64(),
      fps,
      mbps,
      share_ms
    );
    if self.stalled {
      s.push_str("; STALLED waiting for acks");
    }
    if !self.errs.is_empty() {
      let mut uniq = self.errs.clone();
      uniq.sort();
      uniq.dedup();
      s.push_str(&format!("; non-OK responses: {}", uniq.join(" | ")));
    }
    s
  }
}

/// Re-issue the placement of `id` with placement id 1 at `row`, replacing the
/// previous one.
fn place(t: &mut Term, id: u32, row: usize) {
  t.goto(row, 1);
  t.writes(&format!("\x1b_Ga=p,i={id},p=1,q=2\x1b\\"));
  t.flush();
}

/// Slow, human-paced retransmissions (`q=2`, no acks) so motion can be judged
/// by eye.
/// With `place_row`, the placement is re-issued after every transmit.
fn slow_pass(
  t: &mut Term,
  fr: &mut Frame,
  shm: &mut ShmRing,
  id: u32,
  n: usize,
  place_row: Option<usize>,
) -> io::Result<()> {
  for i in 1..=n {
    fr.render(i);
    shm.transmit(t, id, fr, 2)?;
    if let Some(row) = place_row {
      place(t, id, row);
    }
    std::thread::sleep(SLOW_FRAME);
  }
  Ok(())
}

/// Retransmit `n` frames as fast as acknowledgements allow (`q=0`, at most
/// MAX_IN_FLIGHT
/// outstanding). Measures wall time to the last ack, and our own
/// render+memcpy+write time.
fn bench(
  t: &mut Term,
  fr: &mut Frame,
  shm: &mut ShmRing,
  id: u32,
  n: usize,
  place_row: Option<usize>,
) -> io::Result<Bench> {
  t.take();
  let mut b = Bench {
    sent: 0,
    acks: 0,
    elapsed: Duration::ZERO,
    our_share: Duration::ZERO,
    errs: Vec::new(),
    stalled: false,
  };
  let mut in_flight = 0usize;
  let start = Instant::now();
  for i in 0..n {
    let s = Instant::now();
    fr.render(i + 1);
    shm.transmit(t, id, fr, 0)?;
    if let Some(row) = place_row {
      place(t, id, row);
    }
    b.our_share += s.elapsed();
    b.sent += 1;
    in_flight += 1;
    while in_flight >= MAX_IN_FLIGHT {
      let got = drain_acks(t, Duration::from_millis(1000), &mut b.errs);
      if got == 0 {
        b.stalled = true;
        break;
      }
      b.acks += got;
      in_flight = in_flight.saturating_sub(got);
    }
    if b.stalled {
      break;
    }
  }
  let deadline = Instant::now() + Duration::from_secs(3);
  while in_flight > 0 && Instant::now() < deadline {
    let got = drain_acks(t, Duration::from_millis(500), &mut b.errs);
    if got == 0 {
      break;
    }
    b.acks += got;
    in_flight = in_flight.saturating_sub(got);
  }
  b.elapsed = start.elapsed();
  Ok(b)
}

// ---------------------------------------------------------------- UI helpers

fn banner(t: &mut Term, title: &str, hint: &str) {
  t.writes("\x1b[2J\x1b[H\x1b[1m");
  t.writes(title);
  t.writes("\x1b[0m\r\n");
  t.writes(hint);
  t.writes("\r\n");
  t.flush();
}

fn ask(t: &mut Term, row: usize, question: &str) -> io::Result<bool> {
  t.goto(row, 1);
  t.writes("\x1b[2K");
  t.writes(question);
  t.writes(" [y/n, q to abort] ");
  t.flush();
  loop {
    match t.read_key()? {
      b'y' | b'Y' => return Ok(true),
      b'n' | b'N' => return Ok(false),
      _ => {}
    }
  }
}

fn yn(b: bool) -> &'static str {
  if b { "YES" } else { "NO" }
}

#[derive(Clone, Copy, PartialEq)]
enum Verdict {
  Animating,
  Frozen,
  Vanished,
  Garbled,
}

impl Verdict {
  fn name(self) -> &'static str {
    match self {
      Verdict::Animating => "ANIMATING",
      Verdict::Frozen => "FROZEN (image visible, not updating)",
      Verdict::Vanished => "VANISHED (image gone)",
      Verdict::Garbled => "GARBLED (wrong content or scrambled)",
    }
  }
}

fn ask3(t: &mut Term, row: usize, question: &str) -> io::Result<Verdict> {
  t.goto(row, 1);
  t.writes("\x1b[2K");
  t.writes(question);
  t.writes(" [a]nimating / [f]rozen / [v]anished / [g]arbled, q aborts: ");
  t.flush();
  loop {
    match t.read_key()? {
      b'a' | b'A' | b'y' | b'Y' => return Ok(Verdict::Animating),
      b'f' | b'F' | b'n' | b'N' => return Ok(Verdict::Frozen),
      b'v' | b'V' => return Ok(Verdict::Vanished),
      b'g' | b'G' => return Ok(Verdict::Garbled),
      _ => {}
    }
  }
}

fn delete_image(t: &mut Term, id: u32) {
  // Uppercase I frees the data too. Never d=r / d=R on 1.3.1 (deletes
  // everything).
  t.writes(&format!("\x1b_Ga=d,d=I,i={id},q=2\x1b\\"));
  t.flush();
}

fn print_placeholders(t: &mut Term, id: u32, cols: usize, rows: usize) {
  for (r, &row_mark) in DIACRITICS.iter().enumerate().take(rows) {
    t.goto(IMAGE_ROW + r, 1);
    t.writes(&format!("\x1b[38;5;{id}m"));
    let mut line = String::new();
    for c in 0..cols {
      line.push(PLACEHOLDER);
      line.push(char::from_u32(row_mark).unwrap());
      // Explicit column diacritic while we have table entries; beyond that the
      // terminal infers "previous column + 1" per the kitty spec.
      if let Some(&col_mark) = DIACRITICS.get(c) {
        line.push(char::from_u32(col_mark).unwrap());
      }
    }
    t.writes(&line);
    t.writes("\x1b[39m");
  }
  t.flush();
}

// ---------------------------------------------------------------- the probe

fn run(t: &mut Term, rep: &mut Vec<String>) -> io::Result<()> {
  // 1. Identify the terminal (XTVERSION). tmux answers for itself, which is the
  //    point.
  t.take();
  t.writes("\x1b[>0q");
  t.flush();
  let version =
    if t.read_until(Duration::from_millis(800), |b| b.ends_with(b"\x1b\\")) {
      let buf = t.take();
      let s = String::from_utf8_lossy(&buf);
      s.split('|')
        .nth(1)
        .map(|v| v.trim_end_matches("\x1b\\").to_string())
        .unwrap_or(s.to_string())
    } else {
      t.take();
      "(no XTVERSION reply)".to_string()
    };
  rep.push(format!("XTVERSION: {version}"));
  let lower = version.to_lowercase();
  if lower.contains("tmux") {
    rep.push(
      "Inside tmux. Graphics-tier checks need a bare Ghostty window. Aborting."
        .into(),
    );
    return Ok(());
  }
  if !lower.contains("ghostty") {
    rep.push(
      "Warning: terminal did not identify as Ghostty; continuing anyway."
        .into(),
    );
  }

  // 2. Geometry.
  let cell = query_t(t, 16, 6); // (height, width) px
  let cells = query_t(t, 18, 8); // (rows, cols)
  let area = query_t(t, 14, 4); // (height, width) px
  rep.push(format!(
    "Cell px: {:?} (h,w); cells: {:?} (rows,cols); text area px: {:?} (h,w)",
    cell, cells, area
  ));

  // 3. Kitty graphics probe, bounded by DA1 which is always answered.
  t.take();
  t.writes("\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c");
  t.flush();
  t.read_until(Duration::from_millis(1000), |b| {
    contains(b, b"\x1b[?") && b.ends_with(b"c")
  });
  let buf = t.take();
  let gfx_ok = contains(&buf, b"OK");
  let da1 = String::from_utf8_lossy(&buf).replace('\x1b', "ESC");
  rep.push(format!(
    "Kitty graphics probe: {}; raw: {da1}",
    if gfx_ok { "OK" } else { "NO REPLY" }
  ));
  if !gfx_ok {
    rep.push("No Kitty graphics. Aborting.".into());
    return Ok(());
  }

  let (ch, cw) = cell.unwrap_or((20, 10));
  let (rows, cols) = cells.unwrap_or((24, 80));
  let img_cols = cols.saturating_sub(2).clamp(10, 200);
  let img_rows = rows.saturating_sub(8).clamp(4, DIACRITICS.len());
  let (w, h) = (img_cols * cw, img_rows * ch);
  let mut fr = Frame::new(w, h);
  rep.push(format!(
        "Test image: {img_cols}x{img_rows} cells = {w}x{h} px = {:.2} MB per RGBA frame",
        fr.bytes() as f64 / 1e6
    ));
  let prompt_row = IMAGE_ROW + img_rows + 1;

  // Alt screen, cursor hidden. Kitty keyboard flags are not pushed here on
  // purpose.
  t.writes("\x1b[?1049h\x1b[?25l");
  let mut shm = ShmRing::new("sergho-probe");

  // ---- Test A1: transmit-only over shm, placement created once.
  banner(
    t,
    "Test A1: a=t retransmits over shared memory; placement created ONCE.",
    "Watch the image: a white bar should step right, a black bar step down, colour should drift. ~12 s, 2 steps per second.",
  );
  fr.render(0);
  shm.transmit(t, 1, &fr, 2)?;
  t.goto(IMAGE_ROW, 1);
  t.writes("\x1b_Ga=p,i=1,q=2\x1b\\");
  t.flush();
  let a1_start = Instant::now();
  slow_pass(t, &mut fr, &mut shm, 1, SLOW_FRAMES, None)?;
  let a1_time = a1_start.elapsed();
  let a1 = ask(
    t,
    prompt_row,
    "Did the image animate (bars stepping, colour drifting)?",
  )?;
  rep.push(format!(
        "A1  a=t over t=s updates an existing placement: {} ({SLOW_FRAMES} frames in {:.1}s)",
        yn(a1),
        a1_time.as_secs_f64()
    ));

  if !a1 {
    // ---- Test A2: same thing over direct transfer, to separate transport from
    // semantics.
    banner(
      t,
      "Test A2 (diagnostic): a=t retransmits over DIRECT base64 transfer, same placement.",
      "Slower still (about one step per second). Watch for the same motion. ~10 s.",
    );
    t.goto(IMAGE_ROW, 1);
    t.writes("\x1b_Ga=p,i=1,q=2\x1b\\");
    t.flush();
    for i in 1..=10 {
      fr.render(i * 3);
      transmit_direct(t, 1, &fr, 2);
      std::thread::sleep(Duration::from_millis(800));
    }
    let a2 = ask(t, prompt_row, "Did the image animate this time?")?;
    rep.push(format!(
      "A2  a=t over t=d updates an existing placement: {}",
      yn(a2)
    ));
  }

  // ---- Test B1: the placement from A1, NOT re-placed. Fast burst, then a slow
  // pass.
  banner(
    t,
    "Test B1: same placement as A1 (not re-placed). Fast burst of 90 retransmits, then a slow pass (~6 s).",
    "The burst will flicker. Judge the SLOW pass: animating, frozen, vanished or garbled?",
  );
  let b1 = bench(t, &mut fr, &mut shm, 1, BENCH_FRAMES, None)?;
  rep.push(b1.summary("B1  normal placement, burst", fr.bytes()));
  slow_pass(t, &mut fr, &mut shm, 1, SLOW_FRAMES_SHORT, None)?;
  let v1 = ask3(t, prompt_row, "B1 slow pass after the burst:")?;
  rep.push(format!("B1  normal placement after burst: {}", v1.name()));
  if v1 != Verdict::Animating {
    // ---- Test B1r: does re-issuing the placement recover it?
    banner(
      t,
      "Test B1r: recovery. Re-placing image 1 once (a=p), then a slow pass (~6 s).",
      "Does re-placing bring the updates back?",
    );
    place(t, 1, IMAGE_ROW);
    slow_pass(t, &mut fr, &mut shm, 1, SLOW_FRAMES_SHORT, None)?;
    let v1r = ask3(t, prompt_row, "B1r slow pass after re-placing:")?;
    rep.push(format!(
      "B1r normal placement after re-placing: {}",
      v1r.name()
    ));
  }
  delete_image(t, 1);

  // ---- Test B3: fresh image, steady moderate rate, no burst. Rate or count?
  banner(
    t,
    "Test B3: fresh image (id 3), normal placement, 120 retransmits at 10 fps (~12 s), no burst.",
    "Judge the whole pass.",
  );
  fr.render(0);
  shm.transmit(t, 3, &fr, 2)?;
  place(t, 3, IMAGE_ROW);
  let b3_start = Instant::now();
  for i in 1..=120 {
    fr.render(i);
    shm.transmit(t, 3, &fr, 2)?;
    std::thread::sleep(Duration::from_millis(100));
  }
  let v3 = ask3(t, prompt_row, "B3 steady 10 fps pass:")?;
  rep.push(format!(
    "B3  120 frames at 10 fps ({:.1}s), normal placement: {}",
    b3_start.elapsed().as_secs_f64(),
    v3.name()
  ));
  delete_image(t, 3);

  // ---- Test B4: fresh image, transmit AND re-place every frame (what Ghostty
  // 1.4 needs).
  banner(
    t,
    "Test B4: fresh image (id 4), a=t then a=p (p=1) on EVERY frame. Burst of 90, then a slow pass (~6 s).",
    "This is the pattern Ghostty 1.4 will require. Judge the slow pass.",
  );
  fr.render(0);
  shm.transmit(t, 4, &fr, 2)?;
  place(t, 4, IMAGE_ROW);
  let b4 = bench(t, &mut fr, &mut shm, 4, BENCH_FRAMES, Some(IMAGE_ROW))?;
  rep.push(b4.summary("B4  transmit+place per frame, burst", fr.bytes()));
  slow_pass(t, &mut fr, &mut shm, 4, SLOW_FRAMES_SHORT, Some(IMAGE_ROW))?;
  let v4 = ask3(t, prompt_row, "B4 slow pass after the burst:")?;
  rep.push(format!(
    "B4  transmit+place per frame after burst: {}",
    v4.name()
  ));
  delete_image(t, 4);

  // ---- Test B2: throughput with a Unicode-placeholder (U=1) placement.
  banner(
    t,
    "Test B2: throughput, Unicode placeholder placement (U=1), same image, 90 frames.",
    "Fast burst first, then a slow pass of ~12 s. Check the image fills the grid cleanly and animates.",
  );
  fr.render(0);
  shm.transmit(t, 2, &fr, 2)?;
  t.writes(&format!(
    "\x1b_Ga=p,i=2,U=1,c={img_cols},r={img_rows},q=2\x1b\\"
  ));
  print_placeholders(t, 2, img_cols, img_rows);
  std::thread::sleep(Duration::from_millis(1500));
  let b2 = bench(t, &mut fr, &mut shm, 2, BENCH_FRAMES, None)?;
  rep.push(b2.summary("B2  U=1 placement, burst", fr.bytes()));
  slow_pass(t, &mut fr, &mut shm, 2, SLOW_FRAMES_SHORT, None)?;
  let v2 = ask3(t, prompt_row, "B2 U=1 slow pass after the burst:")?;
  rep.push(format!("B2  U=1 placement after burst: {}", v2.name()));

  let ratio = if b1.acks > 0 && b2.acks > 0 {
    let f1 = b1.acks as f64 / b1.elapsed.as_secs_f64();
    let f2 = b2.acks as f64 / b2.elapsed.as_secs_f64();
    format!("{:.2}x", f2 / f1)
  } else {
    "n/a".to_string()
  };
  rep.push(format!(
    "U=1 throughput relative to normal placement: {ratio}"
  ));

  delete_image(t, 2);
  shm.cleanup();
  Ok(())
}

fn save_report(lines: &[String]) -> Option<String> {
  let dir = if Path::new("docs/research").is_dir() {
    "docs/research"
  } else {
    "."
  };
  let path = format!("{dir}/kitty-probe-results.md");
  let ts = SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map(|d| d.as_secs())
    .unwrap_or(0);
  let mut body = format!("\n## run at unix {ts}\n\n");
  for l in lines {
    body.push_str("- ");
    body.push_str(l);
    body.push('\n');
  }
  let mut f = std::fs::OpenOptions::new()
    .create(true)
    .append(true)
    .open(&path)
    .ok()?;
  f.write_all(body.as_bytes()).ok()?;
  Some(path)
}

fn main() {
  let raw = match RawMode::enable() {
    Ok(r) => r,
    Err(e) => {
      eprintln!(
        "kitty-probe: {e}. Run this from an interactive terminal, ideally a bare Ghostty window."
      );
      std::process::exit(2);
    }
  };
  std::panic::set_hook(Box::new(|info| {
    let mut out = io::stdout();
    let _ =
      out.write_all(b"\x1b_Ga=d,d=A,q=2\x1b\\\x1b[0m\x1b[?25h\x1b[?1049l");
    let _ = out.flush();
    eprintln!("\r\nkitty-probe panicked: {info}\r");
  }));

  let mut report: Vec<String> = Vec::new();
  let result = {
    let mut t = Term::new();
    let r = run(&mut t, &mut report);
    // Always: delete all images, reset attributes, show cursor, leave alt
    // screen.
    t.writes("\x1b_Ga=d,d=A,q=2\x1b\\\x1b[0m\x1b[?25h\x1b[?1049l");
    t.flush();
    r
  };
  drop(raw);
  if let Err(e) = result {
    report.push(format!("ABORTED: {e}"));
  }
  println!("\n==== kitty-probe report ====");
  for l in &report {
    println!("- {l}");
  }
  match save_report(&report) {
    Some(p) => println!("\n(saved to {p})"),
    None => println!("\n(could not save report file)"),
  }
}

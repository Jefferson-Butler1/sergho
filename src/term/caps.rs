use std::fs::File;
use std::io::{self, Write};
use std::time::{Duration, Instant};

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct Caps {
  pub terminal: String,
  pub kitty_graphics: bool,
  pub cell_px: (u32, u32),      // (width, height)
  pub text_area_px: (u32, u32), // (width, height)
  pub cells: (u16, u16),        // (cols, rows)
  pub mode_1016: bool,
  pub mode_2048: bool,
  pub mode_2026: bool,
  pub mode_2031: bool,
}

impl Caps {
  /// Probe terminal capabilities.
  ///
  /// Must be called after entering raw mode and before event loops (like
  /// crossterm)
  /// start reading stdin. Queries are written to `tty`.
  pub fn probe(tty: &File) -> io::Result<Self> {
    let mut t = ProbeTerm::new(tty);

    // 1. XTVERSION: CSI > 0 q
    t.take();
    t.write(b"\x1b[>0q");
    t.flush()?;
    let version =
      if t.read_until(Duration::from_millis(800), |b| b.ends_with(b"\x1b\\")) {
        let buf = t.take();
        let s = String::from_utf8_lossy(&buf);
        s.split('|')
          .nth(1)
          .map(|v| v.trim_end_matches("\x1b\\").to_string())
          .unwrap_or_else(|| s.to_string())
      } else {
        t.take();
        "(unknown)".to_string()
      };

    // If inside tmux, report tmux and stop further probing.
    if version.to_lowercase().contains("tmux") {
      let cells = get_winsize_cells().unwrap_or((80, 24));
      return Ok(Self {
        terminal: version,
        kitty_graphics: false,
        cell_px: (10, 20),
        text_area_px: (cells.0 as u32 * 10, cells.1 as u32 * 20),
        cells,
        mode_1016: false,
        mode_2048: false,
        mode_2026: false,
        mode_2031: false,
      });
    }

    // 2. Geometry probes (XTWINOPS)
    // CSI 16 t -> cell size: CSI 6 ; height ; width t
    let cell_hw = query_t(&mut t, 16, 6);
    // CSI 14 t -> text area px: CSI 4 ; height ; width t
    let area_hw = query_t(&mut t, 14, 4);
    // CSI 18 t -> cells: CSI 8 ; rows ; cols t
    let cells_rc = query_t(&mut t, 18, 8);

    let cell_px = match cell_hw {
      Some((h, w)) if w > 0 && h > 0 => (w as u32, h as u32),
      _ => (10, 20),
    };

    let cells = match cells_rc {
      Some((r, c)) if c > 0 && r > 0 => (c as u16, r as u16),
      _ => get_winsize_cells().unwrap_or((80, 24)),
    };

    let text_area_px = match area_hw {
      Some((h, w)) if w > 0 && h > 0 => (w as u32, h as u32),
      _ => (cells.0 as u32 * cell_px.0, cells.1 as u32 * cell_px.1),
    };

    // 3. Kitty graphics probe, bounded by DA1 (which is always answered)
    t.take();
    t.write(b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c");
    t.flush()?;
    t.read_until(Duration::from_millis(1000), |b| {
      contains(b, b"\x1b[?") && b.ends_with(b"c")
    });
    let buf = t.take();
    let kitty_graphics = contains(&buf, b"OK");

    // 4. DECRQM probes: modes 1016, 2048, 2026, 2031
    let mode_1016 = probe_decrqm(&mut t, 1016);
    let mode_2048 = probe_decrqm(&mut t, 2048);
    let mode_2026 = probe_decrqm(&mut t, 2026);
    let mode_2031 = probe_decrqm(&mut t, 2031);

    Ok(Self {
      terminal: version,
      kitty_graphics,
      cell_px,
      text_area_px,
      cells,
      mode_1016,
      mode_2048,
      mode_2026,
      mode_2031,
    })
  }
}

struct ProbeTerm<'a> {
  tty: &'a File,
  inbuf: Vec<u8>,
}

impl<'a> ProbeTerm<'a> {
  fn new(tty: &'a File) -> Self {
    Self {
      tty,
      inbuf: Vec::new(),
    }
  }

  fn write(&mut self, bytes: &[u8]) {
    let _ = self.tty.write_all(bytes);
  }

  fn flush(&mut self) -> io::Result<()> {
    self.tty.flush()
  }

  fn take(&mut self) -> Vec<u8> {
    std::mem::take(&mut self.inbuf)
  }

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
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
  haystack.windows(needle.len()).any(|w| w == needle)
}

fn query_t(
  t: &mut ProbeTerm,
  code: u32,
  reply_code: u32,
) -> Option<(usize, usize)> {
  t.take();
  let query = format!("\x1b[{code}t");
  t.write(query.as_bytes());
  let _ = t.flush();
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

fn probe_decrqm(t: &mut ProbeTerm, mode: u32) -> bool {
  t.take();
  let query = format!("\x1b[?{mode}$p");
  t.write(query.as_bytes());
  let _ = t.flush();

  let prefix = format!("\x1b[?{mode};");
  let ok = t.read_until(Duration::from_millis(400), |b| {
    contains(b, prefix.as_bytes()) && b.ends_with(b"$y")
  });
  let buf = t.take();
  if !ok {
    return false;
  }

  let start = match buf
    .windows(prefix.len())
    .position(|w| w == prefix.as_bytes())
  {
    Some(pos) => pos + prefix.len(),
    None => return false,
  };
  let rest = &buf[start..];
  let end = match rest.windows(2).position(|w| w == b"$y") {
    Some(pos) => pos,
    None => return false,
  };
  let status_str = match std::str::from_utf8(&rest[..end]) {
    Ok(s) => s,
    Err(_) => return false,
  };
  match status_str.parse::<u32>() {
    Ok(status) => status == 1 || status == 2 || status == 3 || status == 4,
    Err(_) => false,
  }
}

fn get_winsize_cells() -> Option<(u16, u16)> {
  unsafe {
    let mut ws: libc::winsize = std::mem::zeroed();
    if libc::ioctl(0, libc::TIOCGWINSZ, &mut ws) == 0
      && ws.ws_col > 0
      && ws.ws_row > 0
    {
      Some((ws.ws_col, ws.ws_row))
    } else {
      None
    }
  }
}

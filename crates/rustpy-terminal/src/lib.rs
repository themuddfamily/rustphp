//! RustPy IDE — embedded terminal: PTY-backed shell with VT100/xterm
//! emulation (roadmap §6 "Terminal").

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use parking_lot::Mutex;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize};

pub use vt100;

/// A key press translated to terminal input bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Backspace,
    Tab,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Delete,
    Insert,
    F(u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// Encodes a key press as the byte sequence an xterm would send.
pub fn key_to_bytes(key: Key, mods: Mods, app_cursor: bool) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    if mods.alt {
        out.push(0x1b);
    }
    let arrow = |letter: u8, out: &mut Vec<u8>| {
        if mods.ctrl || mods.shift || mods.alt {
            let m = 1 + (mods.shift as u8) + (mods.alt as u8) * 2 + (mods.ctrl as u8) * 4;
            out.extend_from_slice(format!("\x1b[1;{m}{}", letter as char).as_bytes());
        } else if app_cursor {
            out.extend_from_slice(&[0x1b, b'O', letter]);
        } else {
            out.extend_from_slice(&[0x1b, b'[', letter]);
        }
    };
    match key {
        Key::Char(c) => {
            if mods.ctrl {
                let lower = c.to_ascii_lowercase();
                if lower.is_ascii_lowercase() {
                    out.push(lower as u8 - b'a' + 1);
                } else {
                    match c {
                        '[' | '3' => out.push(0x1b),
                        '\\' | '4' => out.push(0x1c),
                        ']' | '5' => out.push(0x1d),
                        '^' | '6' => out.push(0x1e),
                        '_' | '7' | '/' => out.push(0x1f),
                        ' ' | '2' | '@' => out.push(0),
                        _ => return None,
                    }
                }
            } else {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
        Key::Enter => out.push(b'\r'),
        Key::Backspace => out.push(if mods.ctrl { 0x08 } else { 0x7f }),
        Key::Tab => {
            if mods.shift {
                out.extend_from_slice(b"\x1b[Z");
            } else {
                out.push(b'\t');
            }
        }
        Key::Escape => out.push(0x1b),
        Key::Up => arrow(b'A', &mut out),
        Key::Down => arrow(b'B', &mut out),
        Key::Right => arrow(b'C', &mut out),
        Key::Left => arrow(b'D', &mut out),
        Key::Home => arrow(b'H', &mut out),
        Key::End => arrow(b'F', &mut out),
        Key::PageUp => out.extend_from_slice(b"\x1b[5~"),
        Key::PageDown => out.extend_from_slice(b"\x1b[6~"),
        Key::Delete => out.extend_from_slice(b"\x1b[3~"),
        Key::Insert => out.extend_from_slice(b"\x1b[2~"),
        Key::F(n) => {
            let seq: &[u8] = match n {
                1 => b"\x1bOP",
                2 => b"\x1bOQ",
                3 => b"\x1bOR",
                4 => b"\x1bOS",
                5 => b"\x1b[15~",
                6 => b"\x1b[17~",
                7 => b"\x1b[18~",
                8 => b"\x1b[19~",
                9 => b"\x1b[20~",
                10 => b"\x1b[21~",
                11 => b"\x1b[23~",
                12 => b"\x1b[24~",
                _ => return None,
            };
            out.extend_from_slice(seq);
        }
    }
    Some(out)
}

/// Rows of scrollback kept above the live screen.
pub const SCROLLBACK_LINES: usize = 10_000;

/// A cell position in the whole terminal buffer: `line` counts rows from the
/// oldest scrollback row (0) down through the live screen, so it does not
/// change when the view is scrolled; `col` is a cell column (a caret position
/// in `0..=cols` when used as a range bound).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BufferPos {
    pub line: usize,
    pub col: u16,
}

impl BufferPos {
    pub const fn new(line: usize, col: u16) -> Self {
        Self { line, col }
    }
}

/// Number of rows currently held in the scrollback above the live screen
/// (always 0 on the alternate screen). The view's scroll offset is kept.
pub fn history_len(screen: &mut vt100::Screen) -> usize {
    let offset = screen.scrollback();
    screen.set_scrollback(usize::MAX);
    let len = screen.scrollback();
    screen.set_scrollback(offset);
    len
}

/// Plain text between two buffer positions (`end` exclusive), e.g. a mouse
/// selection that may reach into the scrollback. Rows the terminal wrapped
/// are joined without a newline; trailing blanks are dropped where a
/// selected row runs to its end. The view's scroll offset is restored.
pub fn buffer_text(screen: &mut vt100::Screen, start: BufferPos, end: BufferPos) -> String {
    let mut out = String::new();
    if end <= start {
        return out;
    }
    let saved = screen.scrollback();
    let hist = history_len(screen);
    let (rows, cols) = screen.size();
    let total = hist + usize::from(rows);
    let mut offset = saved;
    let last = end.line.min(total.saturating_sub(1));
    for line in start.line..=last {
        // Scroll just enough that `line` is on screen, then read it as a visible row.
        let top = hist - offset;
        if line < top || line >= top + usize::from(rows) {
            offset = hist.saturating_sub(line);
            screen.set_scrollback(offset);
        }
        let row = (line - (hist - offset)) as u16;
        let c0 = if line == start.line {
            start.col.min(cols)
        } else {
            0
        };
        let c1 = if line == end.line {
            end.col.min(cols)
        } else {
            cols
        };
        let wrapped = screen.row_wrapped(row);
        let text = screen.contents_between(row, c0, row, c1);
        if line == last {
            out.push_str(if c1 >= cols && !wrapped {
                text.trim_end()
            } else {
                &text
            });
        } else if wrapped {
            out.push_str(&text);
        } else {
            out.push_str(text.trim_end());
            out.push('\n');
        }
    }
    screen.set_scrollback(saved);
    out
}

/// The default interactive shell for this platform.
pub fn default_shell() -> String {
    if cfg!(windows) {
        std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into())
    } else {
        std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if Path::new("/bin/bash").exists() {
                    "/bin/bash".into()
                } else {
                    "/bin/sh".into()
                }
            })
    }
}

/// A live terminal session.
pub struct Terminal {
    parser: Arc<Mutex<vt100::Parser>>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    master: Box<dyn MasterPty + Send>,
    exited: Arc<AtomicBool>,
    pub cols: u16,
    pub rows: u16,
    pub shell: String,
    /// Incremented whenever new output arrived (for repaint scheduling).
    generation: Arc<std::sync::atomic::AtomicU64>,
}

impl Terminal {
    /// Spawns `shell` (or the default) in a new PTY.
    pub fn spawn(
        shell: Option<&str>,
        cwd: &Path,
        env: &[(String, String)],
        cols: u16,
        rows: u16,
    ) -> anyhow::Result<Terminal> {
        let shell = shell.map(str::to_owned).unwrap_or_else(default_shell);
        let args: Vec<String> = if !cfg!(windows)
            && (shell.ends_with("bash") || shell.ends_with("zsh") || shell.ends_with("fish"))
        {
            vec!["-l".into()]
        } else {
            Vec::new()
        };
        Self::spawn_command(&shell, &args, cwd, env, cols, rows)
    }

    /// Spawns an arbitrary program (e.g. `python -i`) in a new PTY.
    pub fn spawn_command(
        program: &str,
        args: &[String],
        cwd: &Path,
        env: &[(String, String)],
        cols: u16,
        rows: u16,
    ) -> anyhow::Result<Terminal> {
        let pty_system = portable_pty::native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let shell = program.to_string();
        let mut cmd = CommandBuilder::new(&shell);
        for a in args {
            cmd.arg(a);
        }
        if cwd.is_dir() {
            cmd.cwd(cwd);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "RustPy");
        for (k, v) in env {
            cmd.env(k, v);
        }
        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        drop(pair.slave);
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let parser = Arc::new(Mutex::new(vt100::Parser::new(rows, cols, SCROLLBACK_LINES)));
        let exited = Arc::new(AtomicBool::new(false));
        let generation = Arc::new(std::sync::atomic::AtomicU64::new(0));
        {
            let parser = parser.clone();
            let exited = exited.clone();
            let generation = generation.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 8192];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            parser.lock().process(&buf[..n]);
                            generation.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                exited.store(true, Ordering::Relaxed);
                generation.fetch_add(1, Ordering::Relaxed);
            });
        }
        Ok(Terminal {
            parser,
            writer,
            child,
            master: pair.master,
            exited,
            cols,
            rows,
            shell,
            generation,
        })
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    /// Sends raw bytes to the shell.
    pub fn write(&mut self, bytes: &[u8]) {
        let _ = self.writer.write_all(bytes);
        let _ = self.writer.flush();
    }

    pub fn send_key(&mut self, key: Key, mods: Mods) {
        let app_cursor = self.parser.lock().screen().application_cursor();
        if let Some(bytes) = key_to_bytes(key, mods, app_cursor) {
            self.write(&bytes);
        }
    }

    /// Whether the running application enabled bracketed paste (multi-line
    /// pastes are then not executed line by line).
    pub fn bracketed_paste_enabled(&self) -> bool {
        self.parser.lock().screen().bracketed_paste()
    }

    /// Pastes text (bracketed paste when the application asked for it).
    pub fn paste(&mut self, text: &str) {
        let bracketed = self.parser.lock().screen().bracketed_paste();
        if bracketed {
            self.write(b"\x1b[200~");
            self.write(text.as_bytes());
            self.write(b"\x1b[201~");
        } else {
            self.write(text.replace('\n', "\r").as_bytes());
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        if cols == self.cols && rows == self.rows || cols == 0 || rows == 0 {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        self.parser.lock().screen_mut().set_size(rows, cols);
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }

    /// Runs `f` with the current screen.
    pub fn with_screen<R>(&self, f: impl FnOnce(&vt100::Screen) -> R) -> R {
        let p = self.parser.lock();
        f(p.screen())
    }

    /// Runs `f` with the current screen and the number of scrollback rows
    /// above it, read consistently under one lock (see [`BufferPos`]).
    pub fn with_buffer<R>(&self, f: impl FnOnce(&vt100::Screen, usize) -> R) -> R {
        let mut p = self.parser.lock();
        let hist = history_len(p.screen_mut());
        f(p.screen(), hist)
    }

    /// Plain text between two buffer positions (see [`buffer_text`]).
    pub fn text_between(&self, start: BufferPos, end: BufferPos) -> String {
        buffer_text(self.parser.lock().screen_mut(), start, end)
    }

    /// Scrolls the viewport into the scrollback (`delta` lines, positive = older).
    pub fn scroll(&self, delta: i32) {
        let mut p = self.parser.lock();
        let cur = p.screen().scrollback() as i32;
        let next = (cur + delta).max(0) as usize;
        p.screen_mut().set_scrollback(next);
    }

    pub fn scroll_to_bottom(&self) {
        self.parser.lock().screen_mut().set_scrollback(0);
    }

    pub fn is_alive(&mut self) -> bool {
        if self.exited.load(Ordering::Relaxed) {
            return false;
        }
        match self.child.try_wait() {
            Ok(Some(_)) => false,
            Ok(None) => true,
            Err(_) => false,
        }
    }

    pub fn kill(&mut self) {
        let _ = self.child.kill();
    }

    /// Title for the tab: the shell's base name (OSC titles are not tracked by vt100).
    pub fn title(&self) -> String {
        Path::new(&self.shell)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.shell.clone())
    }

    /// Plain-text contents of the visible screen (for tests / copy).
    pub fn contents(&self) -> String {
        self.parser.lock().screen().contents()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_encoding() {
        assert_eq!(
            key_to_bytes(Key::Char('a'), Mods::default(), false),
            Some(b"a".to_vec())
        );
        assert_eq!(
            key_to_bytes(
                Key::Char('c'),
                Mods {
                    ctrl: true,
                    ..Default::default()
                },
                false
            ),
            Some(vec![3])
        );
        assert_eq!(
            key_to_bytes(Key::Up, Mods::default(), false),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            key_to_bytes(Key::Up, Mods::default(), true),
            Some(b"\x1bOA".to_vec())
        );
        assert_eq!(
            key_to_bytes(
                Key::Left,
                Mods {
                    ctrl: true,
                    ..Default::default()
                },
                false
            ),
            Some(b"\x1b[1;5D".to_vec())
        );
        assert_eq!(
            key_to_bytes(
                Key::Char('x'),
                Mods {
                    alt: true,
                    ..Default::default()
                },
                false
            ),
            Some(b"\x1bx".to_vec())
        );
        assert_eq!(
            key_to_bytes(Key::Enter, Mods::default(), false),
            Some(b"\r".to_vec())
        );
    }

    fn parser_with(rows: u16, cols: u16, bytes: &[u8]) -> vt100::Parser {
        let mut p = vt100::Parser::new(rows, cols, 100);
        p.process(bytes);
        p
    }

    #[test]
    fn buffer_text_reaches_into_scrollback() {
        let mut p = parser_with(3, 10, b"one\r\ntwo\r\nthree\r\nfour\r\nfive");
        let s = p.screen_mut();
        assert_eq!(history_len(s), 2, "`one` and `two` scrolled off");
        let all = buffer_text(s, BufferPos::new(0, 0), BufferPos::new(4, 10));
        assert_eq!(all, "one\ntwo\nthree\nfour\nfive");
        assert_eq!(
            buffer_text(s, BufferPos::new(1, 1), BufferPos::new(2, 3)),
            "wo\nthr"
        );
        assert_eq!(
            buffer_text(s, BufferPos::new(3, 1), BufferPos::new(3, 3)),
            "ou"
        );
        assert_eq!(
            buffer_text(s, BufferPos::new(3, 3), BufferPos::new(3, 1)),
            "",
            "reversed range"
        );
        assert_eq!(
            buffer_text(s, BufferPos::new(4, 0), BufferPos::new(9, 0)),
            "five",
            "clamped to the buffer"
        );
        assert_eq!(s.scrollback(), 0, "view offset restored");
        // The same positions address the same text while the view is scrolled back.
        s.set_scrollback(2);
        assert_eq!(
            buffer_text(s, BufferPos::new(1, 0), BufferPos::new(3, 4)),
            "two\nthree\nfour"
        );
        assert_eq!(s.scrollback(), 2);
        assert_eq!(history_len(s), 2);
        assert_eq!(s.scrollback(), 2);
    }

    #[test]
    fn buffer_text_joins_wrapped_rows_and_trims_line_ends() {
        let mut p = parser_with(4, 5, b"abcdefgh\r\nab   \r\ncd");
        let s = p.screen_mut();
        // "abcdefgh" wraps after 5 columns: one logical line over two rows.
        assert_eq!(
            buffer_text(s, BufferPos::new(0, 0), BufferPos::new(1, 5)),
            "abcdefgh"
        );
        assert_eq!(
            buffer_text(s, BufferPos::new(0, 2), BufferPos::new(3, 5)),
            "cdefgh\nab\ncd"
        );
        // A selection that stops inside a row keeps what it covers.
        assert_eq!(
            buffer_text(s, BufferPos::new(2, 0), BufferPos::new(2, 3)),
            "ab "
        );
    }

    #[test]
    fn runs_a_shell_command() {
        if cfg!(windows) || !Path::new("/bin/sh").exists() {
            return;
        }
        let mut t = Terminal::spawn(Some("/bin/sh"), Path::new("/"), &[], 80, 24).expect("spawn");
        t.write(b"echo RUSTPY_OK_$((1+1))\n");
        let start = std::time::Instant::now();
        while !t.contents().contains("RUSTPY_OK_2") && start.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert!(
            t.contents().contains("RUSTPY_OK_2"),
            "screen: {}",
            t.contents()
        );
        t.resize(100, 30);
        assert_eq!(t.cols, 100);
        t.write(b"exit\n");
        let start = std::time::Instant::now();
        while t.is_alive() && start.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert!(!t.is_alive());
    }
}

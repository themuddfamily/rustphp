//! Bounded incremental OSC integration; sequences may cross PTY read boundaries.
use std::{collections::BTreeMap, path::PathBuf};
#[derive(Clone, Debug, Default)]
pub struct CommandBlock {
    pub id: u64,
    pub command: String,
    pub output: String,
    pub status: Option<i32>,
}
#[derive(Clone, Debug, Default)]
pub struct Metadata {
    pub title: String,
    pub cwd: Option<PathBuf>,
    pub cursor_shape: u8,
    pub bells: u64,
    pub hyperlinks: BTreeMap<String, String>,
    pub clipboard: Option<String>,
    pub blocks: Vec<CommandBlock>,
    pub prompt: bool,
    pub command_running: bool,
}
#[derive(Default)]
pub struct Tracker {
    pub metadata: Metadata,
    state: u8,
    control: Vec<u8>,
    active_link: Option<(String, Vec<u8>)>,
    next_block: u64,
    output_pending: Vec<u8>,
}
fn percent_decode(text: &str) -> String {
    let mut bytes = Vec::new();
    let mut i = 0;
    let raw = text.as_bytes();
    while i < raw.len() {
        if raw[i] == b'%' && i + 2 < raw.len() {
            if let Some(v) = std::str::from_utf8(&raw[i + 1..i + 3])
                .ok()
                .and_then(|s| u8::from_str_radix(s, 16).ok())
            {
                bytes.push(v);
                i += 3;
                continue;
            }
        }
        bytes.push(raw[i]);
        i += 1;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
impl Tracker {
    pub fn command(&mut self, command: &str) {
        if self.metadata.command_running {
            return;
        }
        self.next_block += 1;
        self.metadata.blocks.push(CommandBlock {
            id: self.next_block,
            command: command.chars().take(8192).collect(),
            ..Default::default()
        });
        if self.metadata.blocks.len() > 200 {
            self.metadata.blocks.remove(0);
        }
        self.metadata.command_running = true;
    }
    pub fn process(&mut self, bytes: &[u8]) {
        for &b in bytes {
            match self.state {
                0 => match b {
                    0x1b => self.state = 1,
                    7 => self.metadata.bells += 1,
                    _ => {
                        if let Some((_, text)) = &mut self.active_link {
                            if text.len() < 8192 {
                                text.push(b);
                            }
                        }
                        if self.metadata.command_running
                            && (b >= 32 || b == b'\n' || b == b'\r' || b == b'\t')
                        {
                            if let Some(block) = self.metadata.blocks.last_mut() {
                                if block.output.len() < 65536 {
                                    self.output_pending.push(b);
                                    match std::str::from_utf8(&self.output_pending) {
                                        Ok(text) => {
                                            block.output.push_str(text);
                                            self.output_pending.clear();
                                        }
                                        Err(error) if error.error_len().is_some() => {
                                            block.output.push('\u{fffd}');
                                            self.output_pending.clear();
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                    }
                },
                1 => {
                    self.control.clear();
                    self.state = match b {
                        b']' => 2,
                        b'[' => 4,
                        _ => 0,
                    };
                }
                2 => {
                    if b == 7 {
                        self.osc();
                        self.state = 0;
                    } else if b == 0x1b {
                        self.state = 3;
                    } else if self.control.len() < 65536 {
                        self.control.push(b);
                    } else {
                        self.state = 0;
                    }
                }
                3 => {
                    if b == b'\\' {
                        self.osc();
                        self.state = 0;
                    } else {
                        self.state = 2;
                    }
                }
                4 => {
                    if (0x40..=0x7e).contains(&b) {
                        if b == b'q' {
                            self.metadata.cursor_shape = String::from_utf8_lossy(&self.control)
                                .trim()
                                .parse()
                                .unwrap_or(0);
                        }
                        self.state = 0;
                    } else if self.control.len() < 128 {
                        self.control.push(b);
                    } else {
                        self.state = 0;
                    }
                }
                _ => self.state = 0,
            }
        }
    }
    fn osc(&mut self) {
        let text = String::from_utf8_lossy(&self.control).into_owned();
        let Some((code, value)) = text.split_once(';') else {
            return;
        };
        match code {
            "0" | "2" => {
                self.metadata.title = value
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(160)
                    .collect()
            }
            "7" => {
                if let Some(rest) = value.strip_prefix("file://") {
                    if let Some(slash) = rest.find('/') {
                        let path = percent_decode(&rest[slash..]);
                        if !path.contains('\0') {
                            self.metadata.cwd = Some(path.into());
                        }
                    }
                }
            }
            "8" => {
                if let Some((_, url)) = value.split_once(';') {
                    if let Some((old, label)) = self.active_link.take() {
                        let label = String::from_utf8_lossy(&label).into_owned();
                        if !label.is_empty() && self.metadata.hyperlinks.len() < 1024 {
                            self.metadata.hyperlinks.insert(label, old);
                        }
                    }
                    if url.starts_with("https://")
                        || url.starts_with("http://")
                        || url.starts_with("file://")
                    {
                        self.active_link = Some((url.into(), Vec::new()));
                    }
                }
            }
            "52" => {
                if let Some((_, encoded)) = value.split_once(';') {
                    if encoded != "?" {
                        self.metadata.clipboard = decode_base64(encoded);
                    }
                }
            }
            "133" => {
                let (phase, extra) = value.split_once(';').unwrap_or((value, ""));
                match phase {
                    "A" => {
                        self.metadata.prompt = true;
                        self.metadata.command_running = false;
                    }
                    "B" => self.metadata.prompt = false,
                    "C" => {
                        self.command(&percent_decode(extra));
                    }
                    "D" => {
                        if let Some(block) = self.metadata.blocks.last_mut() {
                            block.status = extra.parse().ok();
                        }
                        self.metadata.command_running = false;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}
fn decode_base64(value: &str) -> Option<String> {
    if value.len() > 65536 {
        return None;
    }
    let mut bits = 0u32;
    let mut count = 0;
    let mut out = Vec::new();
    for b in value.bytes().take_while(|b| *b != b'=') {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(v);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    String::from_utf8(out).ok()
}
pub fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
/// Install hooks in the actual interactive shell. Existing prompt hooks are retained.
pub fn shell_setup(shell: &str, prefix: &str) -> Option<String> {
    let name = std::path::Path::new(shell)
        .file_stem()?
        .to_string_lossy()
        .to_ascii_lowercase();
    let result=match name.as_str() {
        "bash"=>format!("__rustpy_prompt() {{ local s=$?; printf '\\033]133;D;%s\\007\\033]7;file://localhost%s\\007\\033]133;A\\007' \"$s\" \"$PWD\"; }}; PROMPT_COMMAND=\"__rustpy_prompt${{PROMPT_COMMAND:+; $PROMPT_COMMAND}}\"; PS1={}\"$PS1\"; trap 'printf \"\\033]133;C;\\007\"' DEBUG",quote(prefix)),
        "zsh"=>format!("autoload -Uz add-zsh-hook; __rustpy_precmd() {{ printf '\\033]133;D;%s\\007\\033]7;file://localhost%s\\007\\033]133;A\\007' \"$?\" \"$PWD\"; }}; __rustpy_preexec() {{ printf '\\033]133;C;\\007'; }}; add-zsh-hook precmd __rustpy_precmd; add-zsh-hook preexec __rustpy_preexec; PS1={}\"$PS1\"",quote(prefix)),
        "fish"=>"function __rustpy_prompt --on-event fish_prompt; printf '\\033]133;D;%s\\007\\033]7;file://localhost%s\\007\\033]133;A\\007' $status $PWD; end; function __rustpy_preexec --on-event fish_preexec; printf '\\033]133;C;\\007'; end".into(),
        "pwsh"|"powershell"=>"$global:__rustpy_old_prompt = $function:prompt; function global:prompt { [Console]::Write(\"`e]133;D;$LASTEXITCODE`a`e]7;file://localhost$($pwd.Path.Replace('\\','/'))`a`e]133;A`a\"); & $global:__rustpy_old_prompt }".into(),
        _=>return None,
    };
    Some(format!(" {result}\r"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_osc_and_clipboard_and_links() {
        let mut t = Tracker::default();
        t.process(b"\x1b]7;file://localhost/a%20b\x1b");
        t.process(b"\\\x1b]8;;https://example.org\x07label\x1b]8;;\x07\x1b]52;c;aGVsbG8=\x07");
        assert_eq!(t.metadata.cwd, Some("/a b".into()));
        assert_eq!(t.metadata.hyperlinks["label"], "https://example.org");
        assert_eq!(t.metadata.clipboard.as_deref(), Some("hello"));
    }
    #[test]
    fn actual_command_phases_bound_output() {
        let mut t = Tracker::default();
        t.process(b"\x1b]133;C;pytest%20-q\x07output\x1b]133;D;1\x07");
        assert_eq!(t.metadata.blocks[0].command, "pytest -q");
        assert_eq!(t.metadata.blocks[0].status, Some(1));
        assert_eq!(t.metadata.blocks[0].output, "output");
    }
}
#[cfg(test)]
mod regression_fixtures {
    use super::*;
    #[test]
    fn unicode_output_and_malformed_percent_are_safe() {
        let mut tracker = Tracker::default();
        tracker.process(b"\x1b]133;C;echo\x07");
        for byte in "héλ".as_bytes() {
            tracker.process(&[*byte]);
        }
        assert_eq!(tracker.metadata.blocks[0].output, "héλ");
        assert_eq!(percent_decode("%é"), "%é");
    }
    #[test]
    fn bounded_unknown_osc_does_not_capture_forever() {
        let mut tracker = Tracker::default();
        tracker.process(b"\x1b]999;");
        tracker.process(&vec![b'x'; 70000]);
        tracker.process(b"\x1b]2;Recovered\x07\x1b[5 q");
        assert_eq!(tracker.metadata.title, "Recovered");
        assert_eq!(tracker.metadata.cursor_shape, 5);
    }
    #[test]
    fn frontend_command_and_shell_start_form_one_block() {
        let mut tracker = Tracker::default();
        tracker.command("pip install example");
        tracker.process(b"\x1b]133;C;\x07done\x1b]133;D;0\x07");
        assert_eq!(tracker.metadata.blocks.len(), 1);
        assert_eq!(tracker.metadata.blocks[0].command, "pip install example");
        assert_eq!(tracker.metadata.blocks[0].status, Some(0));
    }
}

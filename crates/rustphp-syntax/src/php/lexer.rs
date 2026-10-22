//! Lossless PHP scanner (roadmap §2.1) modelled on Zend's `zend_language_scanner`:
//! the same states (inline HTML, scripting, double quotes, backquotes,
//! heredoc/nowdoc, var offset, looking for property / varname) and the same
//! token boundaries as `token_get_all()`. Every input byte belongs to exactly
//! one non-empty token, so concatenating the token texts gives the input
//! back. Problems (unterminated strings, comments, heredocs, stray bytes) are
//! reported as diagnostics; the scanner never fails.
//!
//! [`PhpLexed::relex`] re-scans only the region around an edit: each token
//! records how far the scanner looked ahead while producing it and whether
//! scanning can be restarted at its start from a plain state, so an edit
//! restarts at the last safe token before it and stops as soon as the new
//! tokens line up with the old ones again.

use rustphp_core::{Diagnostic, Severity, TextRange, TextSize};

use super::token::{cast, keyword, PhpToken, PhpTokenKind, PhpTokenKind::*};

/// Scanner configuration.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct LexOptions {
    /// `short_open_tag` ini setting: `<?` opens PHP code.
    pub short_open_tag: bool,
}

/// Tokenizes `src` with default options (`short_open_tag` off).
pub fn tokenize(src: &str) -> (Vec<PhpToken>, Vec<Diagnostic>) {
    let lexed = lex(src, LexOptions::default());
    (lexed.tokens, lexed.errors)
}

/// Tokenizes `src`, keeping the bookkeeping needed for [`PhpLexed::relex`].
pub fn lex(src: &str, options: LexOptions) -> PhpLexed {
    let mut lx = Lexer::new(src, options, 0, Mode::Html);
    lx.run(None);
    PhpLexed {
        tokens: lx.tokens,
        meta: lx.meta,
        errors: lx.errors,
        len: src.len(),
        options,
    }
}

/// Result of [`lex`]: tokens plus per-token restart information.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhpLexed {
    tokens: Vec<PhpToken>,
    meta: Vec<Meta>,
    errors: Vec<Diagnostic>,
    len: usize,
    options: LexOptions,
}

/// Per-token bookkeeping for incremental re-lexing.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct Meta {
    /// Scanner state at the token start when it is a plain base state.
    restart: Option<Base>,
    /// One past the last byte the scanner examined while producing the token.
    horizon: usize,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Base {
    Html,
    Php,
}

impl PhpLexed {
    pub fn tokens(&self) -> &[PhpToken] {
        &self.tokens
    }

    pub fn errors(&self) -> &[Diagnostic] {
        &self.errors
    }

    pub fn options(&self) -> LexOptions {
        self.options
    }

    pub fn into_parts(self) -> (Vec<PhpToken>, Vec<Diagnostic>) {
        (self.tokens, self.errors)
    }

    /// Re-lexes after the bytes `edit` of the old text were replaced by
    /// `inserted` bytes, giving `new_src`. The result equals
    /// `lex(new_src, self.options())`; only the tokens around the edit are
    /// re-scanned. Returns the new tokens and the range of token indices in
    /// the result that were produced by re-scanning.
    pub fn relex(
        &self,
        new_src: &str,
        edit: TextRange,
        inserted: TextSize,
    ) -> (PhpLexed, std::ops::Range<usize>) {
        let edit_start = usize::from(edit.start());
        let old_end = usize::from(edit.end());
        let inserted = usize::from(inserted);
        if old_end > self.len || self.len - usize::from(edit.len()) + inserted != new_src.len() {
            // Inconsistent edit: fall back to a full scan.
            let full = lex(new_src, self.options);
            let n = full.tokens.len();
            return (full, 0..n);
        }
        let new_end = edit_start + inserted;
        // The first token whose scan depended on the edited bytes.
        let first_dirty = self
            .meta
            .iter()
            .position(|m| m.horizon > edit_start)
            .unwrap_or(self.tokens.len());
        // Restart at the closest plain-state token at or before it.
        let mut restart = first_dirty.min(self.tokens.len().saturating_sub(1));
        while restart > 0 && self.meta[restart].restart.is_none() {
            restart -= 1;
        }
        let (pos, base) = match self.tokens.get(restart) {
            Some(t) if self.meta[restart].restart.is_some() => (
                usize::from(t.range.start()),
                self.meta[restart].restart.unwrap(),
            ),
            _ => {
                restart = 0;
                (0, Base::Html)
            }
        };
        let mode = match base {
            Base::Html => Mode::Html,
            Base::Php => Mode::Php,
        };
        let delta = inserted as isize - usize::from(edit.len()) as isize;
        let old = self;
        let mut resume: Option<usize> = None;
        let mut stop = |p: usize, state: Option<Base>| -> bool {
            if p < new_end || p <= pos || state.is_none() {
                return false;
            }
            let old_p = (p as isize - delta) as usize;
            let Ok(i) = old
                .tokens
                .binary_search_by_key(&old_p, |t| usize::from(t.range.start()))
            else {
                return false;
            };
            if old.meta[i].restart == state {
                resume = Some(i);
                true
            } else {
                false
            }
        };
        let mut lx = Lexer::new(new_src, self.options, pos, mode);
        lx.run(Some(&mut stop));
        let shift = |o: TextSize| TextSize::from((u32::from(o) as isize + delta) as u32);
        let mut tokens = self.tokens[..restart].to_vec();
        let mut meta = self.meta[..restart].to_vec();
        let mut errors: Vec<Diagnostic> = self
            .errors
            .iter()
            .filter(|d| usize::from(d.range.start()) < pos)
            .cloned()
            .collect();
        let relexed = restart..restart + lx.tokens.len();
        tokens.extend_from_slice(&lx.tokens);
        meta.extend_from_slice(&lx.meta);
        errors.append(&mut lx.errors);
        if let Some(i) = resume {
            let old_p = usize::from(self.tokens[i].range.start());
            for (t, m) in self.tokens[i..].iter().zip(&self.meta[i..]) {
                tokens.push(PhpToken {
                    kind: t.kind,
                    range: TextRange::new(shift(t.range.start()), shift(t.range.end())),
                });
                meta.push(Meta {
                    restart: m.restart,
                    horizon: (m.horizon as isize + delta) as usize,
                });
            }
            errors.extend(
                self.errors
                    .iter()
                    .filter(|d| usize::from(d.range.start()) >= old_p)
                    .map(|d| {
                        let mut d = d.clone();
                        d.range = TextRange::new(shift(d.range.start()), shift(d.range.end()));
                        d
                    }),
            );
        }
        (
            PhpLexed {
                tokens,
                meta,
                errors,
                len: new_src.len(),
                options: self.options,
            },
            relexed,
        )
    }
}

/// Scanner states (Zend's `ST_*` conditions).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Mode {
    Html,
    Php,
    LookingForProperty,
    LookingForVarname,
    VarOffset,
    DoubleQuotes {
        open: usize,
    },
    Backquote {
        open: usize,
    },
    Heredoc {
        open: usize,
        label: Box<str>,
        nowdoc: bool,
    },
}

/// `__halt_compiler` handling: after the next top-level `;` or `?>` the
/// rest of the file is raw data.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Halt {
    No,
    Pending,
}

type StopFn<'s> = &'s mut dyn FnMut(usize, Option<Base>) -> bool;

struct Lexer<'a> {
    src: &'a str,
    b: &'a [u8],
    pos: usize,
    stack: Vec<Mode>,
    halt: Halt,
    options: LexOptions,
    /// One past the furthest byte examined since the current token started.
    horizon: usize,
    tokens: Vec<PhpToken>,
    meta: Vec<Meta>,
    errors: Vec<Diagnostic>,
    /// Restart state of the token being scanned.
    restart: Option<Base>,
}

fn is_label_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c >= 0x80
}

fn is_label_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80
}

fn is_ws(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r')
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str, options: LexOptions, pos: usize, mode: Mode) -> Self {
        Lexer {
            src,
            b: src.as_bytes(),
            pos,
            stack: vec![mode],
            halt: Halt::No,
            options,
            horizon: pos,
            tokens: Vec::new(),
            meta: Vec::new(),
            errors: Vec::new(),
            restart: None,
        }
    }

    /// Byte at `i` (0 past the end), recording the lookahead.
    fn at(&mut self, i: usize) -> u8 {
        if i + 1 > self.horizon {
            self.horizon = i + 1;
        }
        self.b.get(i).copied().unwrap_or(0)
    }

    fn eof(&mut self, i: usize) -> bool {
        self.at(i);
        i >= self.b.len()
    }

    /// Case-insensitive ASCII match of `word` at `i`.
    fn word_at(&mut self, i: usize, word: &str) -> bool {
        for (k, w) in word.bytes().enumerate() {
            if !self.at(i + k).eq_ignore_ascii_case(&w) {
                return false;
            }
        }
        true
    }

    fn label_end(&mut self, mut i: usize) -> usize {
        while is_label_char(self.at(i)) {
            i += 1;
        }
        i
    }

    fn mode(&self) -> &Mode {
        self.stack.last().expect("scanner stack is never empty")
    }

    fn push(&mut self, mode: Mode) {
        self.stack.push(mode);
    }

    fn pop(&mut self) {
        if self.stack.len() > 1 {
            self.stack.pop();
        } else {
            self.stack[0] = Mode::Php;
        }
    }

    fn replace(&mut self, mode: Mode) {
        *self.stack.last_mut().expect("scanner stack is never empty") = mode;
    }

    fn emit(&mut self, kind: PhpTokenKind, end: usize) {
        debug_assert!(end > self.pos && end <= self.b.len());
        let range = TextRange::new(TextSize::from(self.pos as u32), TextSize::from(end as u32));
        self.tokens.push(PhpToken { kind, range });
        self.meta.push(Meta {
            restart: self.restart,
            horizon: self.horizon.max(end),
        });
        self.pos = end;
    }

    fn error(&mut self, start: usize, end: usize, message: &str) {
        let end = end.max(start);
        self.errors.push(Diagnostic::new(
            TextRange::new(TextSize::from(start as u32), TextSize::from(end as u32)),
            Severity::Error,
            "syntax",
            message,
        ));
    }

    fn run(&mut self, mut stop: Option<StopFn<'_>>) {
        while self.pos < self.b.len() {
            self.restart = match (self.stack.as_slice(), self.halt) {
                ([Mode::Html], Halt::No) => Some(Base::Html),
                ([Mode::Php], Halt::No) => Some(Base::Php),
                _ => None,
            };
            if let Some(stop) = stop.as_mut() {
                if (stop)(self.pos, self.restart) {
                    return;
                }
            }
            self.horizon = self.pos;
            let before = (self.pos, self.stack.len());
            match self.mode().clone() {
                Mode::Html => self.html(),
                Mode::Php => self.php(),
                Mode::LookingForProperty => self.looking_for_property(),
                Mode::LookingForVarname => self.looking_for_varname(),
                Mode::VarOffset => self.var_offset(),
                Mode::DoubleQuotes { .. } => self.interpolated(b'"'),
                Mode::Backquote { .. } => self.interpolated(b'`'),
                Mode::Heredoc { label, nowdoc, .. } => self.heredoc(&label, nowdoc),
            }
            debug_assert!(
                self.pos > before.0 || self.stack.len() < before.1 || self.mode() == &Mode::Php,
                "scanner made no progress"
            );
        }
        // Strings still open at the end of the input.
        let len = self.b.len();
        for mode in std::mem::take(&mut self.stack) {
            match mode {
                Mode::DoubleQuotes { open } | Mode::Backquote { open } => {
                    self.error(open, len, "unterminated string literal")
                }
                Mode::Heredoc { open, .. } => self.error(open, len, "unterminated heredoc"),
                _ => {}
            }
        }
    }

    // ----- inline HTML ------------------------------------------------------

    /// Length of the open tag at `i`, if any.
    fn open_tag(&mut self, i: usize) -> Option<(PhpTokenKind, usize)> {
        if self.at(i) != b'<' || self.at(i + 1) != b'?' {
            return None;
        }
        if self.at(i + 2) == b'=' {
            return Some((OpenTagWithEcho, 3));
        }
        if self.word_at(i + 2, "php") {
            let c = self.at(i + 5);
            if c == b' ' || c == b'\t' || c == b'\n' {
                return Some((OpenTag, 6));
            }
            if c == b'\r' {
                let n = if self.at(i + 6) == b'\n' { 7 } else { 6 };
                return Some((OpenTag, n));
            }
            if self.eof(i + 5) {
                return Some((OpenTag, 5));
            }
        }
        self.options.short_open_tag.then_some((OpenTag, 2))
    }

    fn html(&mut self) {
        let start = self.pos;
        let mut i = start;
        loop {
            if self.eof(i) {
                break;
            }
            if self.at(i) == b'<' {
                if let Some((kind, len)) = self.open_tag(i) {
                    if i > start {
                        self.emit(InlineHtml, i);
                        return;
                    }
                    self.emit(kind, i + len);
                    self.replace(Mode::Php);
                    return;
                }
            }
            i += 1;
        }
        self.emit(InlineHtml, i);
    }

    // ----- scripting --------------------------------------------------------

    fn php(&mut self) {
        let p = self.pos;
        let c = self.at(p);
        match c {
            b' ' | b'\t' | b'\n' | b'\r' => {
                let mut i = p;
                while is_ws(self.at(i)) {
                    i += 1;
                }
                self.emit(Whitespace, i);
            }
            b'?' if self.at(p + 1) == b'>' => self.close_tag(),
            b'#' if self.at(p + 1) == b'[' => self.emit(Attribute, p + 2),
            b'#' => self.line_comment(),
            b'/' if self.at(p + 1) == b'/' => self.line_comment(),
            b'/' if self.at(p + 1) == b'*' => self.block_comment(),
            b'$' => {
                if is_label_start(self.at(p + 1)) {
                    let end = self.label_end(p + 1);
                    self.emit(Variable, end);
                } else {
                    self.emit(Dollar, p + 1);
                }
            }
            b'\'' => self.single_quoted(p, p + 1),
            b'"' => self.double_quoted(p, p + 1),
            b'`' => {
                self.emit(Backtick, p + 1);
                self.push(Mode::Backquote { open: p });
            }
            b'b' | b'B' if self.at(p + 1) == b'\'' => self.single_quoted(p, p + 2),
            b'b' | b'B' if self.at(p + 1) == b'"' => self.double_quoted(p, p + 2),
            b'b' | b'B' if self.at(p + 1) == b'<' && self.heredoc_start(p + 1) => {}
            b'<' if self.heredoc_start(p) => {}
            b'0'..=b'9' => self.number(),
            b'.' if self.at(p + 1).is_ascii_digit() => self.number(),
            b'(' if self.cast() => {}
            b'\\' => {
                if is_label_start(self.at(p + 1)) {
                    let end = self.qualified_end(p + 1);
                    self.emit(NameFullyQualified, end);
                } else {
                    self.emit(NsSeparator, p + 1);
                }
            }
            c if is_label_start(c) => self.label(),
            _ => self.operator(),
        }
        if self.halt == Halt::Pending
            && self.stack.len() == 1
            && matches!(
                self.tokens.last().map(|t| t.kind),
                Some(Semicolon | CloseTag)
            )
            && self.pos < self.b.len()
        {
            // `__halt_compiler();` — everything after it is data.
            self.halt = Halt::No;
            self.restart = None;
            self.at(self.b.len());
            self.emit(InlineHtml, self.b.len());
        }
    }

    fn close_tag(&mut self) {
        let p = self.pos;
        let mut end = p + 2;
        match self.at(end) {
            b'\n' => end += 1,
            b'\r' => {
                end += 1;
                if self.at(end) == b'\n' {
                    end += 1;
                }
            }
            _ => {}
        }
        self.emit(CloseTag, end);
        self.stack.clear();
        self.stack.push(Mode::Html);
    }

    fn line_comment(&mut self) {
        let mut i = self.pos + 1;
        loop {
            match self.at(i) {
                b'\n' | b'\r' => break,
                b'?' if self.at(i + 1) == b'>' => break,
                _ if self.eof(i) => break,
                _ => i += 1,
            }
        }
        self.emit(Comment, i);
    }

    fn block_comment(&mut self) {
        let p = self.pos;
        let doc = self.at(p + 2) == b'*' && is_ws(self.at(p + 3));
        let mut i = p + 2;
        loop {
            if self.eof(i) {
                self.error(p, i, "unterminated comment");
                break;
            }
            if self.at(i) == b'*' && self.at(i + 1) == b'/' {
                i += 2;
                break;
            }
            i += 1;
        }
        self.emit(if doc { DocComment } else { Comment }, i);
    }

    fn single_quoted(&mut self, start: usize, body: usize) {
        let mut i = body;
        loop {
            if self.eof(i) {
                let i = i.min(self.b.len());
                self.error(start, i, "unterminated string literal");
                self.emit(EncapsedAndWhitespace, i);
                return;
            }
            match self.at(i) {
                b'\\' => i += 2,
                b'\'' => break,
                _ => i += 1,
            }
        }
        self.emit(ConstantEncapsedString, (i + 1).min(self.b.len()));
    }

    fn double_quoted(&mut self, start: usize, body: usize) {
        // Without interpolation the whole literal is one token.
        let mut i = body;
        loop {
            if self.eof(i) {
                break;
            }
            match self.at(i) {
                b'\\' => i += 2,
                b'"' => {
                    self.emit(ConstantEncapsedString, i + 1);
                    return;
                }
                b'$' if is_label_start(self.at(i + 1)) || self.at(i + 1) == b'{' => break,
                b'{' if self.at(i + 1) == b'$' => break,
                _ => i += 1,
            }
        }
        self.emit(DoubleQuote, body);
        self.push(Mode::DoubleQuotes { open: start });
    }

    /// `<<<` at `i` starting a heredoc/nowdoc; emits the start token.
    fn heredoc_start(&mut self, i: usize) -> bool {
        if self.at(i) != b'<' || self.at(i + 1) != b'<' || self.at(i + 2) != b'<' {
            return false;
        }
        let mut j = i + 3;
        while matches!(self.at(j), b' ' | b'\t') {
            j += 1;
        }
        let quote = match self.at(j) {
            q @ (b'\'' | b'"') => {
                j += 1;
                Some(q)
            }
            _ => None,
        };
        if !is_label_start(self.at(j)) {
            return false;
        }
        let label_start = j;
        j = self.label_end(j);
        let label_end = j;
        if let Some(q) = quote {
            if self.at(j) != q {
                return false;
            }
            j += 1;
        }
        match self.at(j) {
            b'\n' => j += 1,
            b'\r' => {
                j += 1;
                if self.at(j) == b'\n' {
                    j += 1;
                }
            }
            _ => return false,
        }
        let label: Box<str> = self.src[label_start..label_end].into();
        let open = self.pos;
        self.emit(StartHeredoc, j);
        self.push(Mode::Heredoc {
            open,
            label,
            nowdoc: quote == Some(b'\''),
        });
        true
    }

    /// Scans a decimal/hex/octal/binary integer or a float.
    fn number(&mut self) {
        let p = self.pos;
        let c1 = self.at(p + 1).to_ascii_lowercase();
        if self.at(p) == b'0' && matches!(c1, b'x' | b'b' | b'o') {
            let radix = match c1 {
                b'x' => 16,
                b'b' => 2,
                _ => 8,
            };
            let end = self.digits(p + 2, radix);
            if end > p + 2 {
                let kind = if fits_i64(&self.src[p + 2..end], radix) {
                    LNumber
                } else {
                    DNumber
                };
                self.emit(kind, end);
                return;
            }
        }
        let int_end = self.digits(p, 10);
        let mut end = int_end;
        let mut float = false;
        if self.at(end) == b'.' {
            let frac_end = self.digits(end + 1, 10);
            if frac_end > end + 1 || int_end > p {
                float = true;
                end = frac_end;
            }
        }
        if end > p && matches!(self.at(end), b'e' | b'E') {
            let mut j = end + 1;
            if matches!(self.at(j), b'+' | b'-') {
                j += 1;
            }
            let exp_end = self.digits(j, 10);
            if exp_end > j {
                float = true;
                end = exp_end;
            }
        }
        let kind = if float {
            DNumber
        } else {
            let text = &self.src[p..end];
            let ok = if text.len() > 1 && text.starts_with('0') {
                // Legacy octal; invalid digits are a parse error in PHP but
                // still an integer token.
                !text.bytes().all(|c| matches!(c, b'0'..=b'7' | b'_')) || fits_i64(text, 8)
            } else {
                fits_i64(text, 10)
            };
            if ok {
                LNumber
            } else {
                DNumber
            }
        };
        self.emit(kind, end);
    }

    /// End of a `[digits](_[digits])*` run at `i` (`i` if none).
    fn digits(&mut self, i: usize, radix: u32) -> usize {
        let digit = |c: u8| (c as char).is_digit(radix);
        let mut j = i;
        if !digit(self.at(j)) {
            return i;
        }
        loop {
            while digit(self.at(j)) {
                j += 1;
            }
            if self.at(j) == b'_' && digit(self.at(j + 1)) {
                j += 1;
            } else {
                return j;
            }
        }
    }

    /// `( int )` style casts; emits the cast token.
    fn cast(&mut self) -> bool {
        let p = self.pos;
        let mut i = p + 1;
        while matches!(self.at(i), b' ' | b'\t') {
            i += 1;
        }
        if !self.at(i).is_ascii_alphabetic() {
            return false;
        }
        let name_start = i;
        while self.at(i).is_ascii_alphabetic() {
            i += 1;
        }
        let name = self.src[name_start..i].to_ascii_lowercase();
        while matches!(self.at(i), b' ' | b'\t') {
            i += 1;
        }
        if self.at(i) != b')' {
            return false;
        }
        match cast(&name) {
            Some(kind) => {
                self.emit(kind, i + 1);
                true
            }
            None => false,
        }
    }

    /// End of `label(\label)*` where the first label starts at `i`.
    fn qualified_end(&mut self, i: usize) -> usize {
        let mut end = self.label_end(i);
        while self.at(end) == b'\\' && is_label_start(self.at(end + 1)) {
            end = self.label_end(end + 1);
        }
        end
    }

    /// Skips whitespace and comments from `i`; returns the end.
    fn skip_ws_comments(&mut self, mut i: usize) -> usize {
        loop {
            let c = self.at(i);
            if is_ws(c) {
                i += 1;
            } else if c == b'/' && self.at(i + 1) == b'*' {
                let mut j = i + 2;
                loop {
                    if self.eof(j) {
                        return i;
                    }
                    if self.at(j) == b'*' && self.at(j + 1) == b'/' {
                        break;
                    }
                    j += 1;
                }
                i = j + 2;
            } else if (c == b'#' && self.at(i + 1) != b'[') || (c == b'/' && self.at(i + 1) == b'/')
            {
                let mut j = i + 1;
                while !matches!(self.at(j), b'\n' | b'\r') && !self.eof(j) {
                    j += 1;
                }
                i = j;
            } else {
                return i;
            }
        }
    }

    fn label(&mut self) {
        let p = self.pos;
        let end = self.label_end(p);
        let lower = self.src[p..end].to_ascii_lowercase();
        if self.at(end) == b'\\' && is_label_start(self.at(end + 1)) {
            let qend = self.qualified_end(p);
            let kind = if lower == "namespace" {
                NameRelative
            } else {
                NameQualified
            };
            self.emit(kind, qend);
            return;
        }
        let kind = match lower.as_str() {
            "enum" => {
                // `enum` followed by a name, but not `enum extends`/`implements`.
                let j = self.skip_ws_comments(end);
                let inherits = self.word_at(j, "extends") || self.word_at(j, "implements");
                if j > end && !inherits && is_label_start(self.at(j)) {
                    Enum
                } else {
                    String
                }
            }
            "yield" => {
                let j = self.skip_ws_comments(end);
                if j > end && self.word_at(j, "from") && !is_label_char(self.at(j + 4)) {
                    self.emit(YieldFrom, j + 4);
                    return;
                }
                Yield
            }
            "public" | "protected" | "private" if self.word_at(end, "(set)") => {
                let kind = match lower.as_str() {
                    "public" => PublicSet,
                    "protected" => ProtectedSet,
                    _ => PrivateSet,
                };
                self.emit(kind, end + 5);
                return;
            }
            _ => keyword(&lower).unwrap_or(String),
        };
        if kind == HaltCompiler {
            self.halt = Halt::Pending;
        }
        self.emit(kind, end);
    }

    fn operator(&mut self) {
        let p = self.pos;
        let c = self.at(p);
        let c1 = self.at(p + 1);
        let c2 = self.at(p + 2);
        let (kind, len) = match (c, c1, c2) {
            (b'=', b'=', b'=') => (IsIdentical, 3),
            (b'!', b'=', b'=') => (IsNotIdentical, 3),
            (b'<', b'=', b'>') => (Spaceship, 3),
            (b'*', b'*', b'=') => (PowEqual, 3),
            (b'.', b'.', b'.') => (Ellipsis, 3),
            (b'<', b'<', b'=') => (SlEqual, 3),
            (b'>', b'>', b'=') => (SrEqual, 3),
            (b'?', b'?', b'=') => (CoalesceEqual, 3),
            (b'?', b'-', b'>') => (NullsafeObjectOperator, 3),
            (b'+', b'=', _) => (PlusEqual, 2),
            (b'-', b'=', _) => (MinusEqual, 2),
            (b'*', b'=', _) => (MulEqual, 2),
            (b'/', b'=', _) => (DivEqual, 2),
            (b'.', b'=', _) => (ConcatEqual, 2),
            (b'%', b'=', _) => (ModEqual, 2),
            (b'&', b'=', _) => (AndEqual, 2),
            (b'|', b'=', _) => (OrEqual, 2),
            (b'^', b'=', _) => (XorEqual, 2),
            (b'|', b'|', _) => (BooleanOr, 2),
            (b'&', b'&', _) => (BooleanAnd, 2),
            (b'=', b'=', _) => (IsEqual, 2),
            (b'!', b'=', _) | (b'<', b'>', _) => (IsNotEqual, 2),
            (b'<', b'=', _) => (IsSmallerOrEqual, 2),
            (b'>', b'=', _) => (IsGreaterOrEqual, 2),
            (b'+', b'+', _) => (Inc, 2),
            (b'-', b'-', _) => (Dec, 2),
            (b'-', b'>', _) => (ObjectOperator, 2),
            (b'=', b'>', _) => (DoubleArrow, 2),
            (b':', b':', _) => (DoubleColon, 2),
            (b'?', b'?', _) => (Coalesce, 2),
            (b'*', b'*', _) => (Pow, 2),
            (b'<', b'<', _) => (Sl, 2),
            (b'>', b'>', _) => (Sr, 2),
            (b'|', b'>', _) => (Pipe, 2),
            (b'&', _, _) => {
                let j = self.skip_ws_comments(p + 1);
                let followed = self.at(j) == b'$'
                    || (self.at(j) == b'.' && self.at(j + 1) == b'.' && self.at(j + 2) == b'.');
                if followed {
                    (AmpersandFollowedByVarOrVararg, 1)
                } else {
                    (AmpersandNotFollowedByVarOrVararg, 1)
                }
            }
            (b';', _, _) => (Semicolon, 1),
            (b':', _, _) => (Colon, 1),
            (b',', _, _) => (Comma, 1),
            (b'.', _, _) => (Dot, 1),
            (b'[', _, _) => (LBracket, 1),
            (b']', _, _) => (RBracket, 1),
            (b'(', _, _) => (LParen, 1),
            (b')', _, _) => (RParen, 1),
            (b'{', _, _) => (LBrace, 1),
            (b'}', _, _) => (RBrace, 1),
            (b'|', _, _) => (Bar, 1),
            (b'^', _, _) => (Caret, 1),
            (b'+', _, _) => (Plus, 1),
            (b'-', _, _) => (Minus, 1),
            (b'/', _, _) => (Slash, 1),
            (b'*', _, _) => (Star, 1),
            (b'=', _, _) => (Eq, 1),
            (b'%', _, _) => (Percent, 1),
            (b'!', _, _) => (Bang, 1),
            (b'~', _, _) => (Tilde, 1),
            (b'<', _, _) => (Lt, 1),
            (b'>', _, _) => (Gt, 1),
            (b'?', _, _) => (Question, 1),
            (b'@', _, _) => (At, 1),
            _ => {
                // A stray ASCII byte (control character); non-ASCII is a label.
                self.error(p, p + 1, "unexpected character");
                (BadCharacter, 1)
            }
        };
        self.emit(kind, p + len);
        match kind {
            ObjectOperator | NullsafeObjectOperator => self.push(Mode::LookingForProperty),
            LBrace => self.push(Mode::Php),
            RBrace if self.stack.len() > 1 => {
                self.stack.pop();
            }
            _ => {}
        }
    }

    // ----- sub-states -------------------------------------------------------

    fn looking_for_property(&mut self) {
        let p = self.pos;
        let c = self.at(p);
        if is_ws(c) {
            let mut i = p;
            while is_ws(self.at(i)) {
                i += 1;
            }
            self.emit(Whitespace, i);
        } else if c == b'-' && self.at(p + 1) == b'>' {
            self.emit(ObjectOperator, p + 2);
        } else if c == b'?' && self.at(p + 1) == b'-' && self.at(p + 2) == b'>' {
            self.emit(NullsafeObjectOperator, p + 3);
        } else if is_label_start(c) {
            let end = self.label_end(p);
            self.emit(String, end);
            self.pop();
        } else {
            self.pop();
        }
    }

    fn looking_for_varname(&mut self) {
        let p = self.pos;
        if is_label_start(self.at(p)) {
            let end = self.label_end(p);
            if matches!(self.at(end), b'[' | b'}') {
                self.emit(StringVarname, end);
            }
        }
        self.replace(Mode::Php);
    }

    fn var_offset(&mut self) {
        let p = self.pos;
        let c = self.at(p);
        match c {
            b'[' => self.emit(LBracket, p + 1),
            b']' => {
                self.emit(RBracket, p + 1);
                self.pop();
            }
            b'-' => self.emit(Minus, p + 1),
            b'0'..=b'9' => {
                let c1 = self.at(p + 1).to_ascii_lowercase();
                let mut end = p + 1;
                if c == b'0' && matches!(c1, b'x' | b'b' | b'o') {
                    let radix = match c1 {
                        b'x' => 16,
                        b'b' => 2,
                        _ => 8,
                    };
                    let e = self.digits(p + 2, radix);
                    if e > p + 2 {
                        end = e;
                    }
                }
                if end == p + 1 {
                    while self.at(end).is_ascii_digit() {
                        end += 1;
                    }
                }
                self.emit(NumString, end);
            }
            b'$' if is_label_start(self.at(p + 1)) => {
                let end = self.label_end(p + 1);
                self.emit(Variable, end);
            }
            c if is_label_start(c) => {
                let end = self.label_end(p);
                self.emit(String, end);
            }
            _ => self.pop(),
        }
    }

    /// Interpolation shared by double quotes, backquotes and heredocs: emits
    /// one variable/`{$`/`${` token at `p`, or returns false.
    fn interpolation(&mut self) -> bool {
        let p = self.pos;
        match (self.at(p), self.at(p + 1)) {
            (b'$', c) if is_label_start(c) => {
                let end = self.label_end(p + 1);
                self.emit(Variable, end);
                let (c0, c1, c2) = (self.at(end), self.at(end + 1), self.at(end + 2));
                if c0 == b'[' {
                    self.push(Mode::VarOffset);
                } else if (c0 == b'-' && c1 == b'>' && is_label_start(c2))
                    || (c0 == b'?' && c1 == b'-' && c2 == b'>' && is_label_start(self.at(end + 3)))
                {
                    self.push(Mode::LookingForProperty);
                }
                true
            }
            (b'$', b'{') => {
                self.emit(DollarOpenCurlyBraces, p + 2);
                self.push(Mode::LookingForVarname);
                true
            }
            (b'{', b'$') => {
                self.emit(CurlyOpen, p + 1);
                self.push(Mode::Php);
                true
            }
            _ => false,
        }
    }

    /// Body of `"…"` or `` `…` `` with interpolation.
    fn interpolated(&mut self, close: u8) {
        let p = self.pos;
        if self.at(p) == close {
            self.emit(if close == b'"' { DoubleQuote } else { Backtick }, p + 1);
            self.pop();
            return;
        }
        if self.interpolation() {
            return;
        }
        let mut i = p;
        loop {
            if self.eof(i) {
                break;
            }
            let c = self.at(i);
            if c == close {
                break;
            }
            if i > p
                && ((c == b'$' && (is_label_start(self.at(i + 1)) || self.at(i + 1) == b'{'))
                    || (c == b'{' && self.at(i + 1) == b'$'))
            {
                break;
            }
            i += if c == b'\\' { 2 } else { 1 };
        }
        let i = i.min(self.b.len());
        self.emit(EncapsedAndWhitespace, i);
    }

    /// Closing heredoc marker at line start `i`: end of `[ \t]*label`.
    fn heredoc_end(&mut self, i: usize, label: &str) -> Option<usize> {
        let mut j = i;
        while matches!(self.at(j), b' ' | b'\t') {
            j += 1;
        }
        for (k, c) in label.bytes().enumerate() {
            if self.at(j + k) != c {
                return None;
            }
        }
        let end = j + label.len();
        (!is_label_char(self.at(end))).then_some(end)
    }

    fn heredoc(&mut self, label: &str, nowdoc: bool) {
        let p = self.pos;
        let line_start = p > 0 && matches!(self.b[p - 1], b'\n' | b'\r');
        if line_start {
            if let Some(end) = self.heredoc_end(p, label) {
                self.emit(EndHeredoc, end);
                self.pop();
                return;
            }
        }
        if !nowdoc && self.interpolation() {
            return;
        }
        let mut i = p;
        loop {
            if self.eof(i) {
                break;
            }
            let c = self.at(i);
            if matches!(c, b'\n' | b'\r') {
                i += 1;
                if c == b'\r' && self.at(i) == b'\n' {
                    i += 1;
                }
                if self.heredoc_end(i, label).is_some() {
                    break;
                }
                continue;
            }
            if !nowdoc {
                if i > p
                    && ((c == b'$' && (is_label_start(self.at(i + 1)) || self.at(i + 1) == b'{'))
                        || (c == b'{' && self.at(i + 1) == b'$'))
                {
                    break;
                }
                if c == b'\\' && !matches!(self.at(i + 1), b'\n' | b'\r') {
                    i += 2;
                    continue;
                }
            }
            i += 1;
        }
        let i = i.min(self.b.len());
        self.emit(EncapsedAndWhitespace, i);
    }
}

/// Whether the digits of `text` (underscores ignored) fit in an `i64`.
fn fits_i64(text: &str, radix: u32) -> bool {
    let mut value: u128 = 0;
    for c in text.chars().filter(|&c| c != '_') {
        let Some(d) = c.to_digit(radix) else {
            return true;
        };
        value = value * radix as u128 + d as u128;
        if value > i64::MAX as u128 {
            return false;
        }
    }
    true
}

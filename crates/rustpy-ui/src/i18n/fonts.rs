//! CJK fallback fonts (roadmap §8, "fallback fonts").
//!
//! The bundled fonts (egui's and rustphp Mono) have no Chinese, Japanese or Korean glyphs.
//! [`CjkFonts`], an egui plugin, appends system fonts found by `rustpy-i18n` to every font
//! family (proportional, monospace and the editor's named families) as the last fallbacks:
//!
//! * **UI language.** For a Chinese, Japanese or Korean UI the font with that language's
//!   glyph forms is read before the first frame (in the background after a switch in
//!   Settings) and becomes the first fallback.
//! * **Text that needs it.** Nothing else is loaded up front. After each frame the plugin
//!   looks at the painted text (only galleys that were not painted in the previous frame)
//!   for CJK characters no installed font has, and looks up a font for their script in the
//!   background: Hangul in a Korean font, kana in a Japanese one, Han in the variant of the
//!   UI or system language, then in the others. The same Han characters are drawn
//!   differently in Chinese, Japanese and Korean typography, and a font for one language
//!   often lacks the characters of another (Microsoft YaHei has no Hangul; Malgun Gothic and
//!   Yu Gothic lack many simplified Chinese characters), so a further font is added when
//!   painted text needs it. A face that adds none of the missing characters is not tried
//!   again, and a script with nothing left to try is no longer looked at.
//!
//! egui centers a fallback font's line box in the one of the family's first font, so a font
//! whose ascent, descent and line gap are split differently sits above or below the Latin
//! baseline (Yu Gothic's large line gap lifts it by 0.28 em). Each fallback is installed with
//! the `FontTweak::y_offset_factor` that puts its baseline on the family's.
//!
//! A font file is read when it is first needed and kept for the rest of the session (5 to
//! 20 MB; fonts are only ever added or reordered). Its bytes are static: egui copies owned
//! font data each time it rebuilds its fonts. Every font installed is logged with the time
//! its lookup took.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use crossbeam_channel::{Receiver, TryRecvError};
use egui::epaint::ClippedShape;
use egui::text::Galley;
use egui::{Context, FontData, FontDefinitions, FontTweak, FullOutput, RawInput, Shape};
use rustc_hash::FxHashMap;
use skrifa::instance::{LocationRef, Size};
use skrifa::MetadataProvider;

/// Prefix of the fallback fonts' names in egui's font definitions.
const NAME_PREFIX: &str = "rustpy-cjk:";

/// Missing characters kept per script for the next lookup.
const SAMPLE: usize = 8;

/// Writing systems with their own font needs, in the order fonts are looked up for them:
/// Korean and Japanese fonts have most Han characters too, Chinese fonts often no Hangul.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Script {
    Hangul,
    /// Hiragana and katakana.
    Kana,
    /// Han ideographs, Bopomofo, CJK punctuation, symbols and fullwidth forms.
    Han,
}

impl Script {
    const ALL: [Script; 3] = [Script::Hangul, Script::Kana, Script::Han];

    fn index(self) -> usize {
        self as usize
    }
}

/// The CJK script of `c`; `None` for every other character.
pub(crate) fn script_of(c: char) -> Option<Script> {
    match u32::from(c) {
        0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xFFA0..=0xFFDC => Some(Script::Hangul),
        0x3040..=0x30FF | 0x31F0..=0x31FF | 0x32D0..=0x32FE | 0xFF66..=0xFF9F | 0x1AFF0..=0x1B16F => Some(Script::Kana),
        0x2E80..=0x2FDF | 0x2FF0..=0x303F | 0x3100..=0x312F | 0x31A0..=0x31EF | 0x3200..=0x32CF | 0x32FF..=0x33FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF01..=0xFF65 | 0xFFE0..=0xFFEE | 0x20000..=0x323AF => Some(Script::Han),
        _ => None,
    }
}

/// Whether `text` may contain a CJK character. Every character from U+1100 on is encoded
/// with a lead byte of 0xE1 or more, so ASCII and Latin text is ruled out 32 bytes at a time.
fn may_contain_cjk(text: &str) -> bool {
    text.as_bytes().chunks(32).any(|chunk| chunk.iter().fold(0, |max, &b| max.max(b)) >= 0xE1)
}

/// A set of characters: a bitmap of the Basic Multilingual Plane, a sorted list of the rest.
#[derive(Clone, Default)]
pub(crate) struct CharSet {
    bmp: Vec<u64>,
    astral: Vec<u32>,
    len: usize,
}

impl CharSet {
    pub(crate) fn from_chars(chars: impl IntoIterator<Item = char>) -> Self {
        let mut set = CharSet { bmp: vec![0; 0x10000 / 64], astral: Vec::new(), len: 0 };
        for c in chars {
            let u = u32::from(c);
            if u < 0x10000 {
                let (word, bit) = ((u / 64) as usize, 1u64 << (u % 64));
                if set.bmp[word] & bit == 0 {
                    set.bmp[word] |= bit;
                    set.len += 1;
                }
            } else {
                set.astral.push(u);
            }
        }
        set.astral.sort_unstable();
        set.astral.dedup();
        set.len += set.astral.len();
        set
    }

    pub(crate) fn contains(&self, c: char) -> bool {
        let u = u32::from(c);
        if u < 0x10000 {
            self.bmp.get((u / 64) as usize).is_some_and(|word| word & (1u64 << (u % 64)) != 0)
        } else {
            self.astral.binary_search(&u).is_ok()
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// The middle of a font face's line box relative to its baseline, in em: `(ascent + descent -
/// line gap) / 2` with the metrics egui uses (descent is negative). egui centers a fallback
/// font's line box on the primary font's, so the difference of two faces' values is how far
/// the fallback's baseline lies below the primary's. `None` for data skrifa cannot read.
pub(crate) fn vertical_center(bytes: &[u8], index: u32) -> Option<f32> {
    let face = skrifa::FontRef::from_index(bytes, index).ok()?;
    let m = face.metrics(Size::unscaled(), LocationRef::default());
    let em = f32::from(m.units_per_em);
    (em > 0.0).then(|| (m.ascent + m.descent - m.leading) / em / 2.0)
}

/// A font face read from disk.
pub(crate) struct LoadedFont {
    path: PathBuf,
    index: u32,
    /// The locale it was looked up for, which decides its Han glyph forms.
    locale: String,
    /// The font file (static: see the module documentation).
    data: &'static [u8],
    /// [`vertical_center`] of the face.
    center: f32,
    /// Its CJK characters.
    chars: CharSet,
}

impl LoadedFont {
    /// The CJK characters and the [`vertical_center`] of face `index` of a font file. Fails for
    /// data egui cannot use: egui panics on a font its parser rejects, so the face is opened
    /// with the same parser (skrifa) first.
    pub(crate) fn inspect(bytes: &[u8], index: u32) -> Result<(CharSet, f32), String> {
        let face = skrifa::FontRef::from_index(bytes, index).map_err(|e| e.to_string())?;
        let chars = CharSet::from_chars(face.charmap().mappings().filter_map(|(u, _)| char::from_u32(u)).filter(|&c| script_of(c).is_some()));
        if chars.is_empty() {
            return Err("no Chinese, Japanese or Korean characters".into());
        }
        let center = vertical_center(bytes, index).ok_or("unreadable metrics")?;
        Ok((chars, center))
    }

    /// Keeps `bytes` (inspected with [`LoadedFont::inspect`]) for the rest of the session.
    pub(crate) fn new(path: PathBuf, index: u32, locale: &str, bytes: Vec<u8>, chars: CharSet, center: f32) -> Self {
        Self { path, index, locale: locale.to_owned(), data: Box::leak(bytes.into_boxed_slice()), center, chars }
    }

    fn key(&self) -> (PathBuf, u32) {
        (self.path.clone(), self.index)
    }
}

/// What a font is looked up for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Need {
    /// The glyph forms of the UI language (`zh-CN`, `ja` or `ko`).
    UiLanguage(String),
    /// Painted characters of a script that no installed font has.
    Script(Script),
}

impl fmt::Display for Need {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Need::UiLanguage(locale) => write!(f, "the UI language {locale}"),
            Need::Script(script) => write!(f, "{script:?} text"),
        }
    }
}

/// A font lookup, run by a [`Loader`] on a background thread (before the first frame for the
/// UI language).
#[derive(Clone, Debug)]
pub(crate) struct Request {
    pub need: Need,
    /// Locales to look fonts up for, best first.
    pub locales: Vec<String>,
    /// Installed faces (file, index).
    pub installed: Vec<(PathBuf, u32)>,
    /// Faces tried before that did not help.
    pub tried: Vec<(PathBuf, u32)>,
    /// Characters the font should have (one of them is enough); empty for the UI language.
    pub chars: Vec<char>,
}

/// What a lookup found.
pub(crate) enum Found {
    /// A face read from disk.
    New(LoadedFont),
    /// The UI language's face, which is installed already.
    Installed(PathBuf, u32),
    /// No new face that helps.
    Nothing,
    /// The system has no CJK font at all.
    NoCjkFonts,
}

/// The result of a [`Request`].
pub(crate) struct Outcome {
    pub found: Found,
    /// Faces looked at that did not help.
    pub tried: Vec<(PathBuf, u32)>,
}

/// Runs a [`Request`]: [`load_system_font`], or a stand-in in tests.
pub(crate) type Loader = Arc<dyn Fn(&Request) -> Outcome + Send + Sync>;

/// Looks up a font with `rustpy_i18n::find_fallback_font` for each locale of `request` in
/// turn and reads the first face that is neither installed nor tried before and has one of
/// the requested characters.
pub(crate) fn load_system_font(request: &Request) -> Outcome {
    let start = Instant::now();
    let mut tried = Vec::new();
    let mut found_any = false;
    for locale in &request.locales {
        let Some(key) = rustpy_i18n::find_fallback_font(locale) else { continue };
        found_any = true;
        if request.installed.contains(&key) {
            if matches!(request.need, Need::UiLanguage(_)) {
                return Outcome { found: Found::Installed(key.0, key.1), tried };
            }
            continue;
        }
        if request.tried.contains(&key) || tried.contains(&key) {
            continue;
        }
        let (path, index) = (&key.0, key.1);
        let read = std::fs::read(path).map_err(|e| e.to_string()).and_then(|bytes| LoadedFont::inspect(&bytes, index).map(|(chars, center)| (bytes, chars, center)));
        match read {
            Ok((bytes, chars, center)) if request.chars.is_empty() || request.chars.iter().any(|&c| chars.contains(c)) => {
                log::info!("CJK fallback font for {}: {} (face {index}, {} CJK characters), loaded in {:.0} ms", request.need, path.display(), chars.len(), start.elapsed().as_secs_f64() * 1000.0);
                return Outcome { found: Found::New(LoadedFont::new(path.clone(), index, locale, bytes, chars, center)), tried };
            }
            Ok(_) => log::info!("the CJK font {} (face {index}) has none of {:?}", path.display(), request.chars),
            Err(e) => log::warn!("ignoring the CJK font {} (face {index}): {e}", path.display()),
        }
        tried.push(key);
    }
    if !found_any {
        log::warn!("no Chinese, Japanese or Korean font found, such text shows as boxes: install Noto Sans CJK (e.g. the fonts-noto-cjk package)");
        return Outcome { found: Found::NoCjkFonts, tried };
    }
    log::info!("no further CJK font for {} ({:.0} ms)", request.need, start.elapsed().as_secs_f64() * 1000.0);
    Outcome { found: Found::Nothing, tried }
}

/// Locales to look fonts up for, for characters of `script`: Hangul in Korean fonts, kana in
/// Japanese ones, Han in the variant of the UI language, else of the system's message locale
/// (`ja_JP.UTF-8` gives Japanese glyph forms to Han text in an English UI; `zh_TW` gives
/// Traditional Chinese ones), else Simplified Chinese, then in the other variants.
pub(crate) fn script_locales(script: Script, ui_locale: Option<&str>, system_tag: Option<&str>) -> Vec<String> {
    match script {
        Script::Hangul => vec!["ko".to_owned()],
        Script::Kana => vec!["ja".to_owned()],
        Script::Han => {
            let first = ui_locale.or(system_tag.filter(|tag| super::is_cjk(tag))).unwrap_or("zh-CN");
            let mut locales = vec![first.to_owned()];
            for locale in ["zh-CN", "ja", "ko"] {
                if !locales.iter().any(|l| l == locale) {
                    locales.push(locale.to_owned());
                }
            }
            locales
        }
    }
}

/// Where a font draws its baseline, as a [`vertical_center`] that includes its scale and
/// vertical offset tweaks.
fn drawn_center(data: &FontData) -> Option<f32> {
    let center = vertical_center(&data.font, data.index)?;
    Some(data.tweak.scale * (center + data.tweak.y_offset_factor))
}

/// `defs` with `fonts` appended, in order, to every font family as the last fallbacks; the
/// fallbacks of an earlier call are replaced. Each fallback gets the vertical offset that
/// puts its baseline on the one of the family's first font (one font entry per face and
/// offset, sharing the static font data).
pub(crate) fn with_fallbacks(mut defs: FontDefinitions, fonts: &[Arc<LoadedFont>]) -> FontDefinitions {
    defs.font_data.retain(|name, _| !name.starts_with(NAME_PREFIX));
    for family in defs.families.values_mut() {
        family.retain(|name| !name.starts_with(NAME_PREFIX));
        let primary = family.first().and_then(|name| defs.font_data.get(name)).and_then(|data| drawn_center(data));
        for font in fonts {
            // Rounded to 1/100 em (0.13 px at 13 pt) so families with similar first fonts share an entry.
            let y_offset = primary.map_or(0.0, |center| ((center - font.center) * 100.0).round() / 100.0 + 0.0);
            let name = format!("{NAME_PREFIX}{}#{}{y_offset:+.2}", font.path.display(), font.index);
            if !defs.font_data.contains_key(&name) {
                let mut data = FontData::from_static(font.data);
                data.index = font.index;
                data.tweak = FontTweak { y_offset_factor: y_offset, ..FontTweak::default() };
                defs.font_data.insert(name.clone(), Arc::new(data));
            }
            family.push(name);
        }
    }
    defs
}

/// The egui plugin installing CJK fallback fonts (see the module documentation).
pub(crate) struct CjkFonts {
    loader: Loader,
    /// Installed fallback fonts, in fallback order.
    fonts: Vec<Arc<LoadedFont>>,
    /// The UI language when it is Chinese, Japanese or Korean: its font comes first.
    ui_locale: Option<String>,
    /// The UI language's font is still to be looked up.
    ui_font_wanted: bool,
    /// The environment's message locale (`ja_JP.UTF-8`), for the glyph forms of Han text in a
    /// UI in another language.
    system_tag: Option<String>,
    /// Painted characters no installed font has: a sample per script, for the next lookup.
    wanted: [Vec<char>; 3],
    /// Scripts no further font is looked up for.
    exhausted: [bool; 3],
    /// Faces tried that did not help.
    tried: Vec<(PathBuf, u32)>,
    /// The system has no CJK font at all.
    no_cjk_fonts: bool,
    /// The lookup running in the background.
    pending: Option<(Need, Receiver<Outcome>)>,
    /// `fonts` changed: handed to egui by the next `input_hook`.
    dirty: bool,
    /// A frame has run, so egui has fonts (`Context::fonts` panics before).
    ready: bool,
    /// Galleys painted in the previous frame, which were looked at already, by address (the
    /// `Arc`s keep the addresses from being reused).
    seen: FxHashMap<usize, Arc<Galley>>,
}

impl CjkFonts {
    /// `system_tag`: the environment's message locale (`LC_ALL` / `LC_MESSAGES` / `LANG`).
    pub(crate) fn new(loader: Loader, system_tag: Option<String>) -> Self {
        Self { loader, fonts: Vec::new(), ui_locale: None, ui_font_wanted: false, system_tag, wanted: Default::default(), exhausted: [false; 3], tried: Vec::new(), no_cjk_fonts: false, pending: None, dirty: false, ready: false, seen: FxHashMap::default() }
    }

    /// Sets the UI language: `Some` for Chinese, Japanese or Korean, whose font becomes the
    /// first fallback. An installed one moves to the front; otherwise it is looked up, right
    /// away when `blocking` (before the first frame: the UI would show boxes without it), else
    /// in the background.
    pub(crate) fn set_ui_locale(&mut self, ctx: &Context, locale: Option<&str>, blocking: bool) {
        self.ui_locale = locale.map(str::to_owned);
        self.ui_font_wanted = false;
        let Some(locale) = locale else { return };
        if let Some(i) = self.fonts.iter().position(|f| f.locale == locale) {
            if i > 0 {
                let font = self.fonts.remove(i);
                self.fonts.insert(0, font);
                self.dirty = true;
                ctx.request_repaint();
            }
            return;
        }
        if self.no_cjk_fonts {
            return;
        }
        if blocking && self.pending.is_none() {
            let request = self.ui_request(locale);
            let outcome = (self.loader)(&request);
            self.on_outcome(request.need, outcome);
        } else {
            self.ui_font_wanted = true;
            self.request_next(ctx);
        }
    }

    /// Whether the UI language is Chinese, Japanese or Korean but no CJK font is installed
    /// (nor being looked up): the UI shows boxes.
    pub(crate) fn ui_font_missing(&self) -> bool {
        self.ui_locale.is_some() && self.fonts.is_empty() && self.pending.is_none() && !self.ui_font_wanted
    }

    /// The locale whose glyph forms CJK text should have: the UI language when it is Chinese,
    /// Japanese or Korean, else the system's message locale when it is. A font looked up for
    /// it goes before the other fallbacks.
    fn preferred(&self) -> Option<&str> {
        self.ui_locale.as_deref().or(self.system_tag.as_deref().filter(|tag| super::is_cjk(tag)))
    }

    fn installed(&self) -> Vec<(PathBuf, u32)> {
        self.fonts.iter().map(|f| f.key()).collect()
    }

    fn ui_request(&self, locale: &str) -> Request {
        Request { need: Need::UiLanguage(locale.to_owned()), locales: vec![locale.to_owned()], installed: self.installed(), tried: Vec::new(), chars: Vec::new() }
    }

    /// Whether an installed fallback font has `c`.
    fn covers(&self, c: char) -> bool {
        self.fonts.iter().any(|f| f.chars.contains(c))
    }

    /// Starts the next lookup unless one is running: the UI language's font first, then a
    /// font for the first script with characters no installed font has.
    fn request_next(&mut self, ctx: &Context) {
        if self.pending.is_some() || self.no_cjk_fonts {
            return;
        }
        let request = match (&self.ui_locale, self.ui_font_wanted) {
            (Some(locale), true) => self.ui_request(locale),
            _ => {
                let Some(script) = Script::ALL.into_iter().find(|s| !self.exhausted[s.index()] && !self.wanted[s.index()].is_empty()) else { return };
                Request { need: Need::Script(script), locales: script_locales(script, self.ui_locale.as_deref(), self.system_tag.as_deref()), installed: self.installed(), tried: self.tried.clone(), chars: self.wanted[script.index()].clone() }
            }
        };
        self.ui_font_wanted = false;
        let (tx, rx) = crossbeam_channel::bounded(1);
        let loader = Arc::clone(&self.loader);
        let need = request.need.clone();
        let repaint = ctx.clone();
        let spawned = std::thread::Builder::new().name("cjk-font".into()).spawn(move || {
            let outcome = loader(&request);
            if tx.send(outcome).is_ok() {
                repaint.request_repaint();
            }
        });
        match spawned {
            Ok(_) => self.pending = Some((need, rx)),
            Err(e) => {
                log::warn!("cannot start the CJK font lookup: {e}");
                if let Need::Script(script) = need {
                    self.exhausted[script.index()] = true;
                }
            }
        }
    }

    /// Takes in the result of a lookup.
    fn on_outcome(&mut self, need: Need, outcome: Outcome) {
        self.tried.extend(outcome.tried);
        let for_ui = matches!(&need, Need::UiLanguage(locale) if self.ui_locale.as_deref() == Some(locale.as_str()));
        match outcome.found {
            Found::New(font) => {
                let font = Arc::new(font);
                if self.preferred() == Some(font.locale.as_str()) {
                    self.fonts.insert(0, font);
                } else {
                    self.fonts.push(font);
                }
                self.dirty = true;
            }
            Found::Installed(path, index) => {
                if let Some(i) = self.fonts.iter().position(|f| f.path == path && f.index == index) {
                    if for_ui && i > 0 {
                        let font = self.fonts.remove(i);
                        self.fonts.insert(0, font);
                        self.dirty = true;
                    }
                }
            }
            Found::Nothing => {
                if let Need::Script(script) = need {
                    self.exhausted[script.index()] = true;
                }
            }
            Found::NoCjkFonts => {
                self.no_cjk_fonts = true;
                self.exhausted = [true; 3];
            }
        }
        for script in Script::ALL {
            let i = script.index();
            let mut wanted = std::mem::take(&mut self.wanted[i]);
            if !self.exhausted[i] {
                wanted.retain(|&c| !self.covers(c));
            } else {
                wanted.clear();
            }
            self.wanted[i] = wanted;
        }
    }

    /// Hands the font definitions with the current fallbacks to egui; they take effect at the
    /// start of the next pass, the current frame's when called from `input_hook`.
    fn install(&mut self, ctx: &Context) {
        let base = if self.ready { ctx.fonts(|f| f.definitions().clone()) } else { crate::theme::font_definitions() };
        ctx.set_fonts(with_fallbacks(base, &self.fonts));
        self.dirty = false;
    }

    /// Notes the characters of newly painted text that no installed font has.
    fn scan(&mut self, shapes: &[ClippedShape]) {
        if self.exhausted.iter().all(|&e| e) {
            self.seen.clear();
            return;
        }
        let mut seen = FxHashMap::with_capacity_and_hasher(self.seen.len(), Default::default());
        for clipped in shapes {
            self.scan_shape(&clipped.shape, &mut seen);
        }
        self.seen = seen;
    }

    fn scan_shape(&mut self, shape: &Shape, seen: &mut FxHashMap<usize, Arc<Galley>>) {
        match shape {
            Shape::Text(text) => {
                let key = Arc::as_ptr(&text.galley) as usize;
                if seen.contains_key(&key) {
                    return;
                }
                if !self.seen.contains_key(&key) {
                    self.note_missing(text.galley.text());
                }
                seen.insert(key, Arc::clone(&text.galley));
            }
            Shape::Vec(shapes) => {
                for shape in shapes {
                    self.scan_shape(shape, seen);
                }
            }
            _ => {}
        }
    }

    /// Adds the CJK characters of `text` that no installed font has to `wanted`.
    fn note_missing(&mut self, text: &str) {
        if !may_contain_cjk(text) {
            return;
        }
        for c in text.chars() {
            let Some(script) = script_of(c) else { continue };
            let i = script.index();
            if self.exhausted[i] || self.wanted[i].len() >= SAMPLE || self.wanted[i].contains(&c) || self.covers(c) {
                continue;
            }
            self.wanted[i].push(c);
        }
    }
}

impl egui::plugin::Plugin for CjkFonts {
    fn debug_name(&self) -> &'static str {
        "rustpy-cjk-fonts"
    }

    /// Before each pass: takes in a finished lookup and installs changed fonts, which then
    /// apply to this pass already.
    fn input_hook(&mut self, ctx: &Context, _input: &mut RawInput) {
        let finished = match &self.pending {
            Some((need, rx)) => match rx.try_recv() {
                Ok(outcome) => Some((need.clone(), outcome)),
                Err(TryRecvError::Disconnected) => {
                    // The lookup panicked: counts as nothing found, so it is not run again.
                    log::warn!("the CJK font lookup for {need} failed");
                    Some((need.clone(), Outcome { found: Found::Nothing, tried: Vec::new() }))
                }
                Err(TryRecvError::Empty) => None,
            },
            None => None,
        };
        if let Some((need, outcome)) = finished {
            self.pending = None;
            self.on_outcome(need, outcome);
        }
        if !self.dirty && self.ready && !self.fonts.is_empty() {
            // Something else replaced the font definitions: add the fallbacks again.
            if !ctx.fonts(|f| f.definitions().font_data.keys().any(|name| name.starts_with(NAME_PREFIX))) {
                self.dirty = true;
            }
        }
        if self.dirty {
            self.install(ctx);
        }
        self.request_next(ctx);
    }

    /// After each pass: looks at the painted text for characters no font has.
    fn output_hook(&mut self, ctx: &Context, output: &mut FullOutput) {
        self.ready = true;
        self.scan(&output.shapes);
        self.request_next(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Duration;

    /// A font egui can parse (it has no CJK glyphs, `fake_font` claims some).
    const MONO: &[u8] = include_bytes!("../../assets/fonts/rustphpMono-Regular.ttf");

    /// [`vertical_center`] of Yu Gothic (ascent 0.88, descent -0.222, line gap 0.5 em).
    const YU_GOTHIC_CENTER: f32 = 0.079;

    /// A font egui can load (rustphp Mono's data) claiming `chars`, with Yu Gothic's metrics.
    fn fake_font(file: &str, locale: &str, chars: &str) -> LoadedFont {
        LoadedFont { path: PathBuf::from(file), index: 0, locale: locale.to_owned(), data: MONO, center: YU_GOTHIC_CENTER, chars: CharSet::from_chars(chars.chars()) }
    }

    /// The files of the fallback fonts among font names.
    fn fallback_files(names: &[String]) -> Vec<String> {
        names.iter().filter_map(|n| n.strip_prefix(NAME_PREFIX)).map(|n| n[..n.rfind('#').unwrap_or(n.len())].to_owned()).collect()
    }

    fn new_font(file: &str, locale: &str, chars: &str) -> Outcome {
        Outcome { found: Found::New(fake_font(file, locale, chars)), tried: Vec::new() }
    }

    fn nothing() -> Outcome {
        Outcome { found: Found::Nothing, tried: Vec::new() }
    }

    #[test]
    fn characters_are_sorted_into_scripts() {
        for c in ['中', '这', '說', '。', '、', '（', 'Ａ', '！', '㐀', '豈', '\u{20000}', 'ㄅ', '㈠', '㎡'] {
            assert_eq!(script_of(c), Some(Script::Han), "{c:?}");
        }
        for c in ['あ', 'ア', 'ー', 'ｱ', 'ㇰ', '\u{1B001}'] {
            assert_eq!(script_of(c), Some(Script::Kana), "{c:?}");
        }
        for c in ['한', '글', 'ㄱ', 'ᄀ', 'ﾡ'] {
            assert_eq!(script_of(c), Some(Script::Hangul), "{c:?}");
        }
        for c in ['a', 'é', 'Ж', '…', '›', '—', '⟳', '🔍', '\u{E000}', '\u{FFFD}', 'ạ'] {
            assert_eq!(script_of(c), None, "{c:?}");
        }
    }

    #[test]
    fn only_text_with_high_lead_bytes_is_scanned() {
        assert!(!may_contain_cjk(""));
        assert!(!may_contain_cjk("def main(): return 42"));
        assert!(!may_contain_cjk("Größe, naïve, Жук"));
        assert!(may_contain_cjk("中"));
        assert!(may_contain_cjk(&format!("{}한", "x".repeat(100))), "past the first chunk");
        // A conservative test: punctuation such as … passes and is then looked at per character.
        assert!(may_contain_cjk("Open…"));
    }

    #[test]
    fn char_sets() {
        let set = CharSet::from_chars("中文中\u{20000}\u{20000}あ".chars());
        assert_eq!(set.len(), 4);
        for c in ['中', '文', 'あ', '\u{20000}'] {
            assert!(set.contains(c), "{c:?}");
        }
        for c in ['国', 'a', '\u{20001}', '\u{10FFFF}'] {
            assert!(!set.contains(c), "{c:?}");
        }
        assert!(!CharSet::default().contains('中'));
        assert!(CharSet::default().is_empty() && !set.is_empty());
    }

    #[test]
    fn han_follows_the_ui_language_then_the_system() {
        assert_eq!(script_locales(Script::Han, Some("ja"), Some("zh_CN.UTF-8")), ["ja", "zh-CN", "ko"]);
        assert_eq!(script_locales(Script::Han, None, Some("ja_JP.UTF-8")), ["ja_JP.UTF-8", "zh-CN", "ja", "ko"], "Japanese glyphs in an English UI on a Japanese system");
        assert_eq!(script_locales(Script::Han, None, Some("zh_TW.UTF-8")), ["zh_TW.UTF-8", "zh-CN", "ja", "ko"], "Traditional Chinese has no catalog but a font");
        assert_eq!(script_locales(Script::Han, None, Some("de_DE.UTF-8")), ["zh-CN", "ja", "ko"]);
        assert_eq!(script_locales(Script::Han, None, None), ["zh-CN", "ja", "ko"]);
        assert_eq!(script_locales(Script::Hangul, Some("ja"), None), ["ko"]);
        assert_eq!(script_locales(Script::Kana, None, None), ["ja"]);
    }

    #[test]
    fn fallbacks_go_last_in_every_family_and_replace_earlier_ones() {
        let base = crate::theme::font_definitions();
        let (a, b) = (Arc::new(fake_font("/a.ttc", "ja", "あ")), Arc::new(fake_font("/b.ttf", "ko", "한")));
        let defs = with_fallbacks(base.clone(), &[Arc::clone(&a), Arc::clone(&b)]);
        assert!(defs.families.len() >= 4, "proportional, monospace and the editor's rustphp Mono faces");
        for (family, names) in &defs.families {
            let original = &base.families[family];
            assert_eq!(&names[..original.len()], &original[..], "{family:?}: the IDE's fonts keep their order");
            assert_eq!(fallback_files(&names[original.len()..]), ["/a.ttc", "/b.ttf"], "{family:?}");
            assert!(names.iter().all(|n| defs.font_data.contains_key(n)), "{family:?}");
        }
        // Installing again (reordered, one font fewer) replaces the earlier fallbacks.
        let again = with_fallbacks(defs, &[Arc::clone(&b)]);
        for (family, names) in &again.families {
            assert_eq!(fallback_files(names), ["/b.ttf"], "{family:?}");
        }
        assert_eq!(fallback_files(&again.font_data.keys().cloned().collect::<Vec<_>>()).iter().filter(|f| *f == "/a.ttc").count(), 0);
    }

    #[test]
    fn fallbacks_sit_on_the_baseline_of_each_familys_first_font() {
        // rustphp Mono: ascent 1.02, descent -0.3, no line gap.
        assert!((vertical_center(MONO, 0).unwrap() - 0.36).abs() < 1e-3);
        let yu = Arc::new(fake_font("/fonts/YuGothR.ttc", "ja", "あ"));
        let defs = with_fallbacks(crate::theme::font_definitions(), &[yu]);
        for (family, names) in &defs.families {
            let first = drawn_center(&defs.font_data[&names[0]]).unwrap();
            let fallback = &defs.font_data[names.last().unwrap()];
            let expected = first - YU_GOTHIC_CENTER;
            assert!((fallback.tweak.y_offset_factor - expected).abs() <= 0.005, "{family:?}: {} vs {expected}", fallback.tweak.y_offset_factor);
            assert!(fallback.tweak.y_offset_factor > 0.25, "{family:?}: Yu Gothic moves down by about 0.28 em");
            assert!(matches!(fallback.font, std::borrow::Cow::Borrowed(_)), "static data, which egui does not copy");
        }
        let entries = defs.font_data.keys().filter(|k| k.starts_with(NAME_PREFIX)).count();
        assert!(entries >= 1 && entries < defs.families.len(), "families with similar first fonts share an entry: {entries}");
    }

    #[test]
    fn fonts_are_read_with_their_cjk_characters() {
        let (chars, center) = LoadedFont::inspect(MONO, 0).unwrap();
        // rustphp Mono's only characters in the CJK blocks are two fullwidth braces.
        assert_eq!(chars.len(), 2);
        assert!(chars.contains('｛') && chars.contains('｝') && !chars.contains('中'));
        assert!((center - 0.36).abs() < 1e-3);
        assert!(LoadedFont::inspect(b"not a font", 0).is_err(), "egui would panic on it");
        assert!(LoadedFont::inspect(MONO, 3).is_err(), "no such face");
        let font = LoadedFont::new(PathBuf::from("/fonts/mono.ttf"), 0, "ja", MONO.to_vec(), chars, center);
        assert_eq!((font.key(), font.data.len()), ((PathBuf::from("/fonts/mono.ttf"), 0), MONO.len()));
    }

    /// An egui context with the plugin, whose lookups `respond` answers (and `calls` records).
    struct Harness {
        ctx: Context,
        calls: Arc<Mutex<Vec<Request>>>,
    }

    impl Harness {
        fn new(respond: impl Fn(&Request) -> Outcome + Send + Sync + 'static) -> Self {
            Self::with_system(None, respond)
        }

        /// `system_tag`: the environment's message locale.
        fn with_system(system_tag: Option<&str>, respond: impl Fn(&Request) -> Outcome + Send + Sync + 'static) -> Self {
            let calls = Arc::new(Mutex::new(Vec::new()));
            let log = Arc::clone(&calls);
            let loader: Loader = Arc::new(move |request: &Request| {
                log.lock().unwrap().push(request.clone());
                respond(request)
            });
            let ctx = Context::default();
            ctx.add_plugin(CjkFonts::new(loader, system_tag.map(str::to_owned)));
            Self { ctx, calls }
        }

        /// Runs a frame showing `text`.
        fn frame(&self, text: &str) {
            let mut out = self.ctx.run_ui(RawInput::default(), |ui| {
                ui.label(text);
            });
            out.textures_delta.clear();
        }

        /// Runs frames showing `text` until no lookup is running (at most 5 s).
        fn settle(&self, text: &str) {
            for _ in 0..500 {
                self.frame(text);
                if self.with(|p| p.pending.is_none()) {
                    self.frame(text);
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("the font lookup did not finish");
        }

        fn with<R>(&self, f: impl FnOnce(&mut CjkFonts) -> R) -> R {
            self.ctx.with_plugin::<CjkFonts, _>(f).expect("the plugin is registered")
        }

        fn calls(&self) -> Vec<Request> {
            self.calls.lock().unwrap().clone()
        }

        /// The fallbacks egui uses, by file, as every family lists them.
        fn active_fallbacks(&self) -> Vec<String> {
            self.ctx.fonts(|f| {
                let lists: Vec<Vec<String>> = f.definitions().families.values().map(|names| fallback_files(names)).collect();
                assert!(lists.windows(2).all(|w| w[0] == w[1]), "every family has the same fallbacks: {lists:?}");
                lists.into_iter().next().unwrap_or_default()
            })
        }
    }

    #[test]
    fn cjk_text_loads_a_font_for_its_script_once() {
        let h = Harness::new(|_| new_font("/fonts/kr.ttf", "ko", "한글"));
        h.frame("Open… — 42 Größe");
        h.frame("Open… — 42 Größe");
        assert!(h.calls().is_empty(), "no CJK text, no lookup");
        h.settle("한글");
        let calls = h.calls();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].need, Need::Script(Script::Hangul));
        assert_eq!(calls[0].locales, ["ko"]);
        assert_eq!(calls[0].chars, ['한', '글']);
        assert_eq!(h.active_fallbacks(), ["/fonts/kr.ttf"]);
        // The font has these characters now: nothing more to look up.
        h.frame("한글 글");
        h.frame("ok");
        assert_eq!(h.calls().len(), 1);
    }

    #[test]
    fn scripts_are_looked_up_in_order_and_fonts_that_do_not_help_are_skipped() {
        let h = Harness::new(|r| match &r.need {
            // A Japanese font with kana and some Han characters.
            Need::Script(Script::Kana) => new_font("/fonts/jp.ttc", "ja", "日本語のテキスト"),
            Need::Script(Script::Han) => Outcome { found: Found::Nothing, tried: vec![(PathBuf::from("/fonts/other.ttc"), 2)] },
            _ => nothing(),
        });
        h.settle("日本語のテキスト：这个");
        let calls = h.calls();
        assert_eq!(calls.iter().map(|c| c.need.clone()).collect::<Vec<_>>(), [Need::Script(Script::Kana), Need::Script(Script::Han)]);
        assert_eq!(calls[1].chars, ['：', '这', '个'], "only what the Japanese font lacks");
        assert_eq!(calls[1].installed, [(PathBuf::from("/fonts/jp.ttc"), 0)]);
        // Han has nothing left to try: not looked up again.
        h.frame("这个 们");
        h.frame("国");
        assert_eq!(h.calls().len(), 2);
        assert_eq!(h.with(|p| p.tried.clone()), [(PathBuf::from("/fonts/other.ttc"), 2)]);
        assert_eq!(h.active_fallbacks(), ["/fonts/jp.ttc"]);
    }

    #[test]
    fn the_ui_language_font_comes_first_and_is_reused() {
        let h = Harness::new(|r| match &r.need {
            Need::UiLanguage(locale) => new_font(&format!("/fonts/{locale}.ttc"), locale, "日本語中文"),
            Need::Script(Script::Hangul) => new_font("/fonts/kr.ttf", "ko", "한글"),
            _ => nothing(),
        });
        // Before the first frame, as at startup: looked up right away.
        let ctx = h.ctx.clone();
        h.with(|p| p.set_ui_locale(&ctx, Some("ja"), true));
        assert_eq!(h.calls().len(), 1);
        assert!(h.with(|p| p.dirty));
        h.frame("日本語");
        assert_eq!(h.active_fallbacks(), ["/fonts/ja.ttc"], "the first frame has the font");
        h.settle("한글");
        assert_eq!(h.active_fallbacks(), ["/fonts/ja.ttc", "/fonts/kr.ttf"]);
        // Korean UI: its font is installed already and moves to the front.
        h.with(|p| p.set_ui_locale(&ctx, Some("ko"), false));
        h.frame("x");
        assert_eq!(h.active_fallbacks(), ["/fonts/kr.ttf", "/fonts/ja.ttc"]);
        assert_eq!(h.calls().len(), 2);
        // Chinese UI: looked up in the background, then first.
        h.with(|p| p.set_ui_locale(&ctx, Some("zh-CN"), false));
        h.settle("x");
        assert_eq!(h.active_fallbacks(), ["/fonts/zh-CN.ttc", "/fonts/kr.ttf", "/fonts/ja.ttc"]);
        assert_eq!(h.calls().last().map(|c| c.need.clone()), Some(Need::UiLanguage("zh-CN".into())));
        // English UI: the fonts stay for CJK text in files.
        h.with(|p| p.set_ui_locale(&ctx, None, false));
        h.frame("x");
        assert_eq!(h.active_fallbacks().len(), 3);
        assert!(!h.with(|p| p.ui_font_missing()));
    }

    #[test]
    fn a_cjk_system_locale_decides_the_glyph_forms_in_an_english_ui() {
        let h = Harness::with_system(Some("zh_CN.UTF-8"), |r| match &r.need {
            Need::Script(Script::Hangul) => new_font("/fonts/kr.ttf", "ko", "한글中"),
            Need::Script(Script::Han) => new_font("/fonts/sc.ttc", &r.locales[0], "中文这"),
            _ => nothing(),
        });
        h.settle("한글 中文这");
        let calls = h.calls();
        assert_eq!(calls.iter().map(|c| c.need.clone()).collect::<Vec<_>>(), [Need::Script(Script::Hangul), Need::Script(Script::Han)]);
        assert_eq!(calls[1].locales, ["zh_CN.UTF-8", "zh-CN", "ja", "ko"]);
        assert_eq!(calls[1].chars, ['文', '这'], "中 is in the Korean font");
        // Looked up second, but the system's glyph forms come first.
        assert_eq!(h.active_fallbacks(), ["/fonts/sc.ttc", "/fonts/kr.ttf"]);
    }

    #[test]
    fn a_failed_lookup_is_not_repeated() {
        let h = Harness::new(|_| panic!("simulated font lookup failure"));
        h.settle("한글");
        h.frame("한글 글");
        h.frame("한글 글");
        assert_eq!(h.calls().len(), 1, "a lookup that panicked counts as nothing found");
        assert!(h.with(|p| p.exhausted[Script::Hangul.index()]));
    }

    #[test]
    fn without_cjk_fonts_nothing_more_is_looked_up() {
        let h = Harness::new(|_| Outcome { found: Found::NoCjkFonts, tried: Vec::new() });
        let ctx = h.ctx.clone();
        h.with(|p| p.set_ui_locale(&ctx, Some("zh-CN"), true));
        assert!(h.with(|p| p.ui_font_missing()), "the Settings page warns");
        h.frame("中文 한글 かな");
        h.frame("中文 한글 かな");
        assert_eq!(h.calls().len(), 1);
        assert!(h.active_fallbacks().is_empty());
    }

    #[test]
    fn replaced_font_definitions_get_the_fallbacks_back() {
        let h = Harness::new(|_| new_font("/fonts/sc.ttc", "zh-CN", "中文"));
        h.settle("中文");
        assert_eq!(h.active_fallbacks(), ["/fonts/sc.ttc"]);
        h.ctx.set_fonts(FontDefinitions::default());
        h.frame("中文");
        assert!(h.active_fallbacks().is_empty(), "egui applied the replacement");
        h.frame("中文");
        assert_eq!(h.active_fallbacks(), ["/fonts/sc.ttc"]);
        assert_eq!(h.calls().len(), 1, "no new lookup");
    }
}

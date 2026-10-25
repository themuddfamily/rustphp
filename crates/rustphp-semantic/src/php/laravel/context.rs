//! Which key a string literal names: the first argument of `route()`,
//! `config()`, `env()`, `view()`, `__()`, `app()` and their facade and
//! fluent spellings.

use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::PhpTokenKind as T;

use super::Toks;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KeyKind {
    Route,
    Config,
    Env,
    View,
    Translation,
    /// A container binding or alias (`app('cache')`).
    Container,
    /// An Inertia page (`Inertia::render('Users/Index')`).
    InertiaPage,
    /// A Livewire component (`@livewire('counter')`, `<livewire:counter />`).
    Livewire,
}

impl KeyKind {
    pub fn label(self) -> &'static str {
        match self {
            KeyKind::Route => "route",
            KeyKind::Config => "config key",
            KeyKind::Env => "environment variable",
            KeyKind::View => "view",
            KeyKind::Translation => "translation key",
            KeyKind::Container => "container binding",
            KeyKind::InertiaPage => "Inertia page",
            KeyKind::Livewire => "Livewire component",
        }
    }
}

/// A key string under the caret (or anywhere, for inspections).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyContext {
    pub kind: KeyKind,
    /// The string's value.
    pub value: String,
    /// The range of the value (inside the quotes).
    pub range: TextRange,
    /// The call's arguments after the key: `(start, end)` token ranges are
    /// not exposed; only how many there are (route parameters).
    pub extra_args: usize,
    /// The rest of the call: the second argument's source, if any.
    pub second_arg: Option<String>,
}

/// Functions whose first argument is a key.
fn function_kind(name: &str) -> Option<KeyKind> {
    Some(match name.to_ascii_lowercase().trim_start_matches('\\') {
        "route" | "to_route" => KeyKind::Route,
        "config" => KeyKind::Config,
        "env" => KeyKind::Env,
        "view" => KeyKind::View,
        "__" | "trans" | "trans_choice" => KeyKind::Translation,
        "app" | "resolve" => KeyKind::Container,
        "inertia" => KeyKind::InertiaPage,
        "livewire" => KeyKind::Livewire,
        _ => return None,
    })
}

/// `Facade::method(` whose first argument is a key.
fn static_kind(class: &str, method: &str) -> Option<KeyKind> {
    let class = class
        .rsplit('\\')
        .next()
        .unwrap_or(class)
        .to_ascii_lowercase();
    let method = method.to_ascii_lowercase();
    Some(match (class.as_str(), method.as_str()) {
        ("url", "route") | ("redirect", "route") | ("route", "has") => KeyKind::Route,
        ("config", "get" | "has" | "string" | "integer" | "boolean" | "array" | "float") => {
            KeyKind::Config
        }
        ("env", "get") => KeyKind::Env,
        ("view", "make" | "exists" | "first") => KeyKind::View,
        ("lang", "get" | "has" | "choice") => KeyKind::Translation,
        ("app", "make" | "bound" | "has" | "get") => KeyKind::Container,
        ("inertia", "render") | ("route", "inertia") => KeyKind::InertiaPage,
        ("livewire", "mount" | "test") => KeyKind::Livewire,
        _ => return None,
    })
}

/// `->method(` whose first argument is a key (fluent helpers:
/// `redirect()->route()`, `config()->get()`, `app()->make()`).
fn method_kind(receiver: &str, method: &str) -> Option<KeyKind> {
    let receiver = receiver.to_ascii_lowercase();
    Some(
        match (receiver.as_str(), method.to_ascii_lowercase().as_str()) {
            (_, "route") => KeyKind::Route,
            ("config", "get" | "has" | "string" | "integer" | "boolean" | "array") => {
                KeyKind::Config
            }
            ("view", "make" | "exists" | "first") => KeyKind::View,
            (_, "view") => KeyKind::View,
            ("$this->app" | "app", "make" | "bound" | "has") => KeyKind::Container,
            _ => return None,
        },
    )
}

/// The kind of call whose `(` is at token `open`.
fn call_kind(t: &Toks, open: usize) -> Option<KeyKind> {
    if open == 0 {
        return None;
    }
    let name = open - 1;
    if !t.kind(name).is_some_and(|k| k.is_name()) {
        return None;
    }
    let method = t.text(name);
    if name >= 2 && t.is(name - 1, T::DoubleColon) {
        return static_kind(t.text(name - 2), method);
    }
    if name >= 1
        && matches!(
            t.kind(name - 1),
            Some(T::ObjectOperator | T::NullsafeObjectOperator)
        )
    {
        // The receiver: `helper()` → `helper`, `$this->app` → `$this->app`.
        let before = name - 2;
        let receiver = if t.is(before, T::RParen) {
            let mut depth = 0;
            let mut j = before;
            loop {
                match t.kind(j) {
                    Some(T::RParen) => depth += 1,
                    Some(T::LParen) => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    None => break,
                    _ => {}
                }
                if j == 0 {
                    break;
                }
                j -= 1;
            }
            if j >= 1 {
                t.text(j - 1).to_string()
            } else {
                String::new()
            }
        } else if before >= 2 && t.is(before - 1, T::ObjectOperator) {
            format!("{}->{}", t.text(before - 2), t.text(before))
        } else {
            t.text(before).to_string()
        };
        return method_kind(&receiver, method);
    }
    // A function call, not a method declaration or `new X(`.
    if name >= 1 && matches!(t.kind(name - 1), Some(T::Function | T::New)) {
        return None;
    }
    function_kind(method)
}

/// The key string containing `offset` (an inclusive boundary, so the caret
/// right after the closing quote is not inside; right before it is).
pub fn key_context(src: &str, offset: usize) -> Option<KeyContext> {
    let t = Toks::new(src);
    let i = (0..t.len()).find(|&i| {
        let r = t.range(i);
        let Some((_, inner)) = t.string(i) else {
            return false;
        };
        let closed = super::is_closed_string(&src[r]);
        usize::from(inner.start()) <= offset
            && (offset < usize::from(r.end()).min(usize::from(inner.end()) + 1)
                || (!closed && offset == usize::from(inner.end())))
    })?;
    context_of(&t, i)
}

fn context_of(t: &Toks, i: usize) -> Option<KeyContext> {
    let (value, range) = t.string(i)?;
    // The first argument: `( 'key'`.
    if i == 0 || !t.is(i - 1, T::LParen) {
        return None;
    }
    let open = i - 1;
    let kind = call_kind(t, open)?;
    let mut args = t.args(open);
    if t.close_of(open).is_none() {
        // A call being typed: only the key is there.
        args = vec![(i, i + 1)];
    }
    // The key must be the whole first argument (not `'a' . $b`).
    if args
        .first()
        .is_none_or(|&(start, end)| start != i || end != i + 1)
    {
        return None;
    }
    let second_arg = args
        .get(1)
        .map(|&(start, end)| super::arrays::source_text(t, start, end));
    Some(KeyContext {
        kind,
        value,
        range,
        extra_args: args.len().saturating_sub(1),
        second_arg,
    })
}

/// Every key string of a PHP source (for inspections).
pub fn key_strings(src: &str) -> Vec<KeyContext> {
    let t = Toks::new(src);
    (0..t.len())
        .filter(|&i| t.is(i, T::ConstantEncapsedString))
        .filter_map(|i| context_of(&t, i))
        .collect()
}

/// PHP fragments of a Blade template (`{{ }}`, `{!! !!}`, directive
/// arguments, `@php` blocks) as `(code, offset in the template)`, so the
/// PHP key functions work in templates; `@lang('key')` becomes `__('key')`.
pub fn blade_php_fragments(src: &str) -> Vec<(String, usize)> {
    use rustphp_syntax::blade::{self, BladeKind};
    let tokens = blade::tokenize(src);
    let mut out = Vec::new();
    for (n, tok) in tokens.iter().enumerate() {
        let text = &src[tok.range.clone()];
        match tok.kind {
            BladeKind::Php => {
                if let Some(code) = text.strip_prefix("<?php") {
                    out.push((code.to_string(), tok.range.start + 5));
                } else {
                    out.push((text.to_string(), tok.range.start));
                }
            }
            BladeKind::DirectiveArgs => {
                let directive = n
                    .checked_sub(1)
                    .and_then(|p| tokens.get(p))
                    .filter(|p| p.kind == BladeKind::Directive)
                    .map(|p| &src[p.range.clone()])
                    .unwrap_or("");
                // `@lang(…)` / `@choice(…)` are `__(…)` / `trans_choice(…)`;
                // other directives' arguments are plain PHP expressions
                // (wrapped in a call so the key position matches).
                let call = match directive {
                    "@lang" => "__",
                    "@choice" => "trans_choice",
                    "@livewire" => "livewire",
                    _ => "_",
                };
                // `(args)` → `__(args)`: the text keeps its offsets after
                // the inserted name.
                out.push((format!("{call}{text}"), tok.range.start - call.len()));
            }
            _ => {}
        }
    }
    out
}

/// [`key_context`] in a Blade template.
pub fn blade_key_context(src: &str, offset: usize) -> Option<KeyContext> {
    livewire_tag_at(src, offset).or_else(|| blade_fragment_key(src, offset))
}

/// `<livewire:users.show-user />` tags of a Blade template.
pub fn livewire_tags(src: &str) -> Vec<KeyContext> {
    src.match_indices("<livewire:")
        .filter_map(|(at, tag)| {
            let start = at + tag.len();
            let len = src[start..]
                .find(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '.' | '_' | ':')))
                .unwrap_or(src.len() - start);
            (len > 0).then(|| KeyContext {
                kind: KeyKind::Livewire,
                value: src[start..start + len].to_string(),
                range: TextRange::new(
                    TextSize::new(start as u32),
                    TextSize::new((start + len) as u32),
                ),
                extra_args: 0,
                second_arg: None,
            })
        })
        .collect()
}

fn livewire_tag_at(src: &str, offset: usize) -> Option<KeyContext> {
    livewire_tags(src)
        .into_iter()
        .find(|c| usize::from(c.range.start()) <= offset && offset <= usize::from(c.range.end()))
}

fn blade_fragment_key(src: &str, offset: usize) -> Option<KeyContext> {
    blade_php_fragments(src).into_iter().find_map(|(code, at)| {
        let code_offset = offset.checked_sub(at)?;
        if code_offset > code.len() {
            return None;
        }
        let wrapped = format!("<?php {code}");
        let mut ctx = key_context(&wrapped, code_offset + 6)?;
        ctx.range = shift(ctx.range, at, 6);
        Some(ctx)
    })
}

/// [`key_strings`] in a Blade template.
pub fn blade_key_strings(src: &str) -> Vec<KeyContext> {
    let mut out = livewire_tags(src);
    out.extend(blade_fragment_keys(src));
    out
}

fn blade_fragment_keys(src: &str) -> Vec<KeyContext> {
    blade_php_fragments(src)
        .into_iter()
        .flat_map(|(code, at)| {
            key_strings(&format!("<?php {code}"))
                .into_iter()
                .map(move |mut ctx| {
                    ctx.range = shift(ctx.range, at, 6);
                    ctx
                })
        })
        .collect()
}

fn shift(range: TextRange, at: usize, prefix: usize) -> TextRange {
    let map = |o: TextSize| TextSize::new((usize::from(o) - prefix + at) as u32);
    TextRange::new(map(range.start()), map(range.end()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind_at(src: &str, marker: &str) -> Option<(KeyKind, String)> {
        let at = src.find(marker).unwrap() + 1;
        key_context(src, at).map(|c| (c.kind, c.value))
    }

    #[test]
    fn finds_the_key_kind_of_helper_and_facade_calls() {
        let src = "<?php\n$a = route('home', ['id' => 1]);\nreturn redirect()->route('users.show');\n$c = config('app.name');\n$d = Config::get('app.locale');\n$e = env('APP_KEY');\nreturn view('users.index');\n$f = __('messages.welcome');\n$g = app('cache');\n$h = $this->app->make('router');\n$i = to_route('login');\nRoute::view('/about', 'pages.about');\n$j = foo('x');\n$k = route('a' . $b);\n";
        assert_eq!(
            kind_at(src, "'home'"),
            Some((KeyKind::Route, "home".into()))
        );
        assert_eq!(
            kind_at(src, "'users.show'"),
            Some((KeyKind::Route, "users.show".into()))
        );
        assert_eq!(kind_at(src, "'app.name'").unwrap().0, KeyKind::Config);
        assert_eq!(kind_at(src, "'app.locale'").unwrap().0, KeyKind::Config);
        assert_eq!(kind_at(src, "'APP_KEY'").unwrap().0, KeyKind::Env);
        assert_eq!(kind_at(src, "'users.index'").unwrap().0, KeyKind::View);
        assert_eq!(kind_at(src, "'messages").unwrap().0, KeyKind::Translation);
        assert_eq!(kind_at(src, "'cache'").unwrap().0, KeyKind::Container);
        assert_eq!(kind_at(src, "'router'").unwrap().0, KeyKind::Container);
        assert_eq!(kind_at(src, "'login'").unwrap().0, KeyKind::Route);
        assert_eq!(kind_at(src, "'x'"), None);
        assert_eq!(kind_at(src, "'a'"), None);
        // The URI of Route::view is not a view; its second argument is, but
        // only first arguments are keys here.
        assert_eq!(kind_at(src, "'/about'"), None);
        let home = key_context(src, src.find("'home'").unwrap() + 2).unwrap();
        assert_eq!(&src[home.range], "home");
        assert_eq!(home.extra_args, 1);
        assert_eq!(home.second_arg.as_deref(), Some("['id' => 1]"));
        assert_eq!(key_strings(src).len(), 10);
    }

    #[test]
    fn completes_inside_a_string_being_typed() {
        let src = "<?php\nreturn config('app.";
        let ctx = key_context(src, src.len()).unwrap();
        assert_eq!(ctx.kind, KeyKind::Config);
        assert_eq!(ctx.value, "app.");
        assert_eq!(&src[ctx.range], "app.");
    }

    #[test]
    fn finds_inertia_pages_and_livewire_components() {
        let src = "<?php\nreturn Inertia::render('Users/Index');\nreturn inertia('Dashboard');\n";
        assert_eq!(kind_at(src, "'Users").unwrap().0, KeyKind::InertiaPage);
        assert_eq!(kind_at(src, "'Dash").unwrap().0, KeyKind::InertiaPage);
        let blade = "@livewire('counter')\n<livewire:users.show-user :user=\"$u\" />\n";
        let ctx = blade_key_context(blade, 12).unwrap();
        assert_eq!(
            (ctx.kind, ctx.value.as_str()),
            (KeyKind::Livewire, "counter")
        );
        let at = blade.find("users.show").unwrap() + 3;
        let ctx = blade_key_context(blade, at).unwrap();
        assert_eq!(ctx.value, "users.show-user");
        assert_eq!(blade_key_strings(blade).len(), 2);
    }

    #[test]
    fn finds_keys_in_blade_templates() {
        let src = "<a href=\"{{ route('home') }}\">@lang('messages.welcome')</a>\n@php $x = config('app.name'); @endphp\n@include('partials.nav')\n";
        let at = src.find("home").unwrap();
        let ctx = blade_key_context(src, at + 1).unwrap();
        assert_eq!(ctx.kind, KeyKind::Route);
        assert_eq!(&src[ctx.range], "home");
        let lang = blade_key_context(src, src.find("messages").unwrap()).unwrap();
        assert_eq!(lang.kind, KeyKind::Translation);
        assert_eq!(&src[lang.range], "messages.welcome");
        let keys: Vec<_> = blade_key_strings(src)
            .into_iter()
            .map(|c| (c.kind, src[c.range].to_string()))
            .collect();
        assert_eq!(
            keys,
            [
                (KeyKind::Route, "home".to_string()),
                (KeyKind::Translation, "messages.welcome".to_string()),
                (KeyKind::Config, "app.name".to_string()),
            ]
        );
    }
}

//! Static subset of Symfony PHP loader expressions, using the native PHP lexer.
//! No user PHP callbacks/functions are invoked. Unknown branches are not traversed.
use super::*;
use rustphp_syntax::php::{self, PhpTokenKind};
#[derive(Clone, Debug)]
struct Token {
    text: String,
    at: usize,
}
#[derive(Clone, Debug)]
pub(in crate::php::symfony) struct Expr {
    pub(in crate::php::symfony) kind: E,
    pub(in crate::php::symfony) at: usize,
}
#[derive(Clone, Debug)]
pub(in crate::php::symfony) enum E {
    Literal(Value),
    Var(String),
    Name(String),
    Array(Vec<(Option<Expr>, Expr)>),
    New(String, Vec<(Option<String>, Expr)>),
    Member(Box<Expr>, String, Vec<(Option<String>, Expr)>),
    Call(Box<Expr>, Vec<(Option<String>, Expr)>),
    Static(String, String, Vec<(Option<String>, Expr)>),
    Concat(Box<Expr>, Box<Expr>),
    Equal(Box<Expr>, Box<Expr>, bool),
    Closure(Vec<(String, String)>, Vec<Stmt>),
    Unknown,
}
#[derive(Clone, Debug)]
pub(in crate::php::symfony) enum Stmt {
    Assign(String, Expr),
    Expr(Expr),
    Return(Expr),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    Unknown,
}
struct Parser {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
}
impl Parser {
    fn token(&self) -> &str {
        self.tokens
            .get(self.at)
            .map(|t| t.text.as_str())
            .unwrap_or("")
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.token() == s {
            self.at += 1;
            true
        } else {
            false
        }
    }
    fn take(&mut self) -> Token {
        let t = self.tokens.get(self.at).cloned().unwrap_or(Token {
            text: String::new(),
            at: 0,
        });
        self.at += 1;
        t
    }
    fn args(&mut self, end: &str) -> Vec<(Option<String>, Expr)> {
        let mut out = Vec::new();
        while !self.token().is_empty() && self.token() != end {
            let key = if self.tokens.get(self.at + 1).is_some_and(|t| t.text == ":") {
                let name = self.take().text;
                self.at += 1;
                Some(name)
            } else {
                None
            };
            let at = self.at;
            let expr = self.expr();
            out.push((key, expr));
            if !self.eat(",") {
                break;
            }
            if self.at == at {
                break;
            }
        }
        self.eat(end);
        out
    }
    fn expr(&mut self) -> Expr {
        if self.depth > 64 {
            return Expr {
                kind: E::Unknown,
                at: 0,
            };
        }
        self.depth += 1;
        let token = self.take();
        let at = token.at;
        let text = token.text;
        let mut kind = if text.starts_with(['\'', '"']) {
            E::Literal(string(&text).map(Value::String).unwrap_or(Value::Unknown))
        } else if text.starts_with('$') {
            E::Var(text)
        } else {
            match text.as_str() {
                "[" | "array" => {
                    let end = if text == "array" {
                        self.eat("(");
                        ")"
                    } else {
                        "]"
                    };
                    let mut pairs = Vec::new();
                    while !self.token().is_empty() && self.token() != end {
                        let first = self.expr();
                        let pair = if self.eat("=>") {
                            (Some(first), self.expr())
                        } else {
                            (None, first)
                        };
                        pairs.push(pair);
                        if !self.eat(",") {
                            break;
                        }
                    }
                    self.eat(end);
                    E::Array(pairs)
                }
                "new" => {
                    let name = self.take().text;
                    let args = if self.eat("(") {
                        self.args(")")
                    } else {
                        Vec::new()
                    };
                    E::New(name, args)
                }
                "function" | "fn" | "static" => {
                    if text == "static" {
                        self.eat("function");
                        self.eat("fn");
                    }
                    let mut params = Vec::new();
                    if self.eat("(") {
                        let mut nesting = 1;
                        while nesting > 0 && !self.token().is_empty() {
                            let token = self.take().text;
                            if token == "(" {
                                nesting += 1;
                            }
                            if token == ")" {
                                nesting -= 1;
                            }
                            if token.starts_with('$') {
                                let ty = self
                                    .tokens
                                    .get(self.at.saturating_sub(2))
                                    .map(|token| token.text.clone())
                                    .unwrap_or_default();
                                params.push((token, ty));
                            }
                        }
                    }
                    if self.eat("use") {
                        if self.eat("(") {
                            self.args(")");
                        }
                    }
                    while !self.token().is_empty() && self.token() != "{" && self.token() != "=>" {
                        self.at += 1;
                    }
                    let body = if self.eat("{") {
                        self.statements(true)
                    } else if self.eat("=>") {
                        vec![Stmt::Return(self.expr())]
                    } else {
                        vec![Stmt::Unknown]
                    };
                    E::Closure(params, body)
                }
                "(" => {
                    let inner = self.expr();
                    self.eat(")");
                    inner.kind
                }
                "true" => E::Literal(Value::Bool(true)),
                "false" => E::Literal(Value::Bool(false)),
                _ => E::Name(text),
            }
        };
        let mut chain = 0;
        loop {
            chain += 1;
            if chain > 64 {
                kind = E::Unknown;
                break;
            }
            if self.eat("(") {
                let args = self.args(")");
                kind = E::Call(Box::new(Expr { kind, at }), args);
            } else if self.eat("->") || self.eat("?->") {
                let method = self.take().text;
                if !self.eat("(") {
                    kind = E::Unknown;
                    break;
                }
                let args = self.args(")");
                kind = E::Member(Box::new(Expr { kind, at }), method, args);
            } else if self.eat("::") {
                let member = self.take().text;
                let args = if self.eat("(") {
                    self.args(")")
                } else {
                    Vec::new()
                };
                kind = if let E::Name(name) = kind {
                    E::Static(name, member, args)
                } else {
                    E::Unknown
                };
            } else if self.eat(".") {
                let right = self.expr();
                kind = E::Concat(Box::new(Expr { kind, at }), Box::new(right));
            } else if matches!(self.token(), "===" | "==" | "!==" | "!=") {
                let equal = matches!(self.take().text.as_str(), "===" | "==");
                let right = self.expr();
                kind = E::Equal(Box::new(Expr { kind, at }), Box::new(right), equal);
            } else {
                break;
            }
        }
        self.depth -= 1;
        Expr { kind, at }
    }
    fn block(&mut self) -> Vec<Stmt> {
        if self.eat("{") {
            self.statements(true)
        } else {
            let expr = self.expr();
            self.eat(";");
            vec![Stmt::Expr(expr)]
        }
    }
    fn conditional(&mut self) -> Stmt {
        self.eat("(");
        let expr = self.expr();
        self.eat(")");
        let yes = self.block();
        let no = if self.eat("elseif") {
            vec![self.conditional()]
        } else if self.eat("else") {
            if self.eat("if") {
                vec![self.conditional()]
            } else {
                self.block()
            }
        } else {
            Vec::new()
        };
        Stmt::If(expr, yes, no)
    }
    fn statements(&mut self, closing: bool) -> Vec<Stmt> {
        let mut out = Vec::new();
        while !self.token().is_empty() {
            if closing && self.eat("}") {
                break;
            }
            let start = self.at;
            if matches!(self.token(), "namespace" | "use" | "declare") {
                while !self.token().is_empty() && !self.eat(";") {
                    self.at += 1;
                }
                continue;
            }
            if self.eat("return") {
                out.push(Stmt::Return(self.expr()));
                self.eat(";");
            } else if self.eat("if") {
                out.push(self.conditional());
            } else if matches!(self.token(), "foreach" | "for" | "while" | "switch" | "try") {
                out.push(Stmt::Unknown);
                self.at += 1;
                let mut depth = 0;
                while !self.token().is_empty() {
                    let token = self.take().text;
                    if token == "{" {
                        depth += 1;
                    }
                    if token == "}" {
                        if depth == 1 {
                            break;
                        }
                        depth -= 1;
                    }
                }
            } else if self.token().starts_with('$')
                && self.tokens.get(self.at + 1).is_some_and(|t| t.text == "=")
            {
                let var = self.take().text;
                self.at += 1;
                out.push(Stmt::Assign(var, self.expr()));
                self.eat(";");
            } else if self.eat(";") {
            } else {
                out.push(Stmt::Expr(self.expr()));
                self.eat(";");
            }
            if self.at == start {
                self.at += 1;
            }
        }
        out
    }
}
fn string(raw: &str) -> Option<String> {
    let quote = raw.chars().next()?;
    if raw.len() < 2 || !raw.ends_with(quote) {
        return None;
    }
    let mut out = String::new();
    let mut chars = raw[1..raw.len() - 1].chars();
    while let Some(c) = chars.next() {
        if c == '$' && quote == '"' {
            return None;
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        let c = chars.next()?;
        match c {
            '\\' => out.push('\\'),
            '\'' if quote == '\'' => out.push('\''),
            '"' | '$' if quote == '"' => out.push(c),
            _ => {
                out.push('\\');
                out.push(c);
            }
        }
    }
    Some(out)
}
#[derive(Clone, Debug)]
enum Runtime {
    Data(Value),
    Object(usize),
    Closure(Vec<(String, String)>, Vec<Stmt>),
    Unknown,
}
impl Runtime {
    fn value(&self) -> Value {
        match self {
            Self::Data(v) => v.clone(),
            _ => Value::Unknown,
        }
    }
    fn string(&self) -> Option<String> {
        self.value().string()
    }
}
#[derive(Clone)]
enum Object {
    Group {
        items: Vec<usize>,
        modifier: Modifier,
    },
    Routes {
        routes: Vec<Route>,
        parent: usize,
    },
    Import(Import),
    Raw(Route),
}
struct Eval<'a> {
    path: &'a Path,
    text: &'a str,
    env: &'a str,
    vars: BTreeMap<String, Runtime>,
    aliases: BTreeMap<String, String>,
    namespace: String,
    objects: Vec<Object>,
    builders: BTreeSet<usize>,
    collections: BTreeSet<usize>,
    applied: BTreeSet<usize>,
    inventory: &'a mut Inventory,
    steps: usize,
}
impl Eval<'_> {
    fn unknown(&mut self) -> Runtime {
        self.inventory.incomplete = true;
        Runtime::Unknown
    }
    fn push(&mut self, object: Object) -> usize {
        let id = self.objects.len();
        self.objects.push(object);
        id
    }
    fn parent(&self, id: usize) -> Option<usize> {
        match self.objects.get(id)? {
            Object::Group { .. } => Some(id),
            Object::Routes { parent, .. } => Some(*parent),
            _ => None,
        }
    }
    fn attach(&mut self, parent: usize, id: usize) {
        if let Object::Group { items, .. } = &mut self.objects[parent] {
            items.push(id);
        }
    }
    fn resolve(&self, name: &str) -> String {
        if name.starts_with('\\') {
            return name.trim_start_matches('\\').into();
        }
        let (head, tail) = name.split_once('\\').unwrap_or((name, ""));
        if let Some(alias) = self.aliases.get(head).or_else(|| {
            self.aliases
                .iter()
                .find(|(alias, _)| alias.eq_ignore_ascii_case(head))
                .map(|(_, full)| full)
        }) {
            if tail.is_empty() {
                alias.clone()
            } else {
                format!("{alias}\\{tail}")
            }
        } else if self.namespace.is_empty() {
            name.into()
        } else {
            format!("{}\\{name}", self.namespace)
        }
    }
    fn eval(&mut self, expr: &Expr) -> Runtime {
        self.steps += 1;
        if self.steps > 100000 {
            return self.unknown();
        }
        match &expr.kind {
            E::Literal(value) => Runtime::Data(value.clone()),
            E::Unknown | E::Call(..) => self.unknown(),
            E::Var(name) => self.vars.get(name).cloned().unwrap_or(Runtime::Unknown),
            E::Name(name) => match name.as_str() {
                "__DIR__" => Runtime::Data(Value::String(
                    self.path
                        .parent()
                        .unwrap_or(Path::new(""))
                        .to_string_lossy()
                        .into(),
                )),
                "__FILE__" => Runtime::Data(Value::String(self.path.to_string_lossy().into())),
                "null" => Runtime::Data(Value::Unknown),
                _ if name.parse::<i64>().is_ok() => Runtime::Data(Value::String(name.clone())),
                _ => self.unknown(),
            },
            E::Array(pairs) => {
                let pairs = pairs
                    .iter()
                    .map(|(k, v)| {
                        let key = k.as_ref().and_then(|k| self.eval(k).string());
                        let source_line =
                            line(self.text, k.as_ref().map(|key| key.at).unwrap_or(v.at));
                        let value = Value::Located(Box::new(self.eval(v).value()), source_line);
                        (key, value)
                    })
                    .collect();
                Runtime::Data(Value::Array(pairs))
            }
            E::Concat(a, b) => {
                let a = self.eval(a).string();
                let b = self.eval(b).string();
                match (a, b) {
                    (Some(a), Some(b)) => Runtime::Data(Value::String(a + &b)),
                    _ => self.unknown(),
                }
            }
            E::Equal(a, b, equal) => {
                let a = self.eval(a).string();
                let b = self.eval(b).string();
                match (a, b) {
                    (Some(a), Some(b)) => Runtime::Data(Value::Bool((a == b) == *equal)),
                    _ => self.unknown(),
                }
            }
            E::Closure(params, body) => Runtime::Closure(params.clone(), body.clone()),
            E::Static(name, member, args) => {
                if member == "class" {
                    return Runtime::Data(Value::String(self.resolve(name)));
                }
                if member == "config"
                    && matches!(
                        self.resolve(name).as_str(),
                        "Symfony\\Component\\Routing\\Loader\\Configurator\\Routes"
                            | "Symfony\\Component\\Routing\\Loader\\Configurator\\RoutesReference"
                    )
                {
                    let value = args
                        .first()
                        .map(|(_, e)| self.eval(e).value())
                        .unwrap_or(Value::Unknown);
                    let entries = definitions(
                        self.path,
                        &value,
                        line(self.text, expr.at),
                        self.env,
                        self.inventory,
                    );
                    let id = self.push(Object::Group {
                        items: Vec::new(),
                        modifier: Modifier::default(),
                    });
                    for entry in entries {
                        let object = match entry {
                            Entry::Route(route) => Object::Raw(route),
                            Entry::Import(import) => Object::Import(import),
                            _ => continue,
                        };
                        let child = self.push(object);
                        self.attach(id, child);
                    }
                    Runtime::Object(id)
                } else {
                    self.unknown()
                }
            }
            E::New(name, args) => {
                let name = self.resolve(name);
                if matches!(
                    name.as_str(),
                    "Symfony\\Component\\Routing\\RouteCollection"
                        | "Symfony\\Component\\Routing\\RouteCollectionBuilder"
                ) {
                    let id = self.push(Object::Group {
                        items: Vec::new(),
                        modifier: Modifier::default(),
                    });
                    if name.ends_with("RouteCollectionBuilder") {
                        self.builders.insert(id);
                    } else {
                        self.collections.insert(id);
                    }
                    return Runtime::Object(id);
                }
                if name != "Symfony\\Component\\Routing\\Route" {
                    return self.unknown();
                }
                let values = self.arguments(args);
                let path = arg(&values, 0, "path").and_then(Value::string);
                let Some(path) = path else {
                    return self.unknown();
                };
                let route = Route {
                    name: String::new(),
                    path,
                    methods: arg(&values, 6, "methods")
                        .map(|v| methods(v.strings()))
                        .unwrap_or_else(|| "ANY".into()),
                    controller: arg(&values, 1, "defaults")
                        .and_then(|v| v.get("_controller"))
                        .and_then(Value::string)
                        .unwrap_or_default(),
                    location: Some(Location {
                        path: self.path.into(),
                        line: line(self.text, expr.at),
                    }),
                };
                let id = self.push(Object::Raw(route));
                Runtime::Object(id)
            }
            E::Member(receiver, method, args) => {
                let receiver = self.eval(receiver);
                let Runtime::Object(id) = receiver else {
                    return self.unknown();
                };
                if method == "env" {
                    return Runtime::Data(Value::String(self.env.into()));
                }
                if method == "addCollection" {
                    if let Some((_, expr)) = args.first() {
                        if let Runtime::Object(child) = self.eval(expr) {
                            if let Some(parent) = self.parent(id) {
                                self.attach(parent, child);
                                return Runtime::Object(id);
                            }
                        }
                    }
                    return self.unknown();
                }
                if method == "build" && self.builders.contains(&id) {
                    return Runtime::Object(id);
                }
                if method == "createBuilder" && self.builders.contains(&id) {
                    let child = self.push(Object::Group {
                        items: Vec::new(),
                        modifier: Modifier::default(),
                    });
                    self.builders.insert(child);
                    return Runtime::Object(child);
                }
                if method == "mount" && self.builders.contains(&id) {
                    let prefix = args.first().and_then(|(_, e)| self.eval(e).string());
                    let child = args.get(1).map(|(_, e)| self.eval(e));
                    if let (Some(prefix), Some(Runtime::Object(child))) = (prefix, child) {
                        if let Object::Group { modifier, .. } = &mut self.objects[child] {
                            modifier.prefixes = vec![(None, prefix)];
                        }
                        self.attach(id, child);
                        return Runtime::Object(id);
                    }
                    return self.unknown();
                }
                if method == "addRoute" && self.builders.contains(&id) {
                    let child = args.first().map(|(_, e)| self.eval(e));
                    let name = args.get(1).and_then(|(_, e)| self.eval(e).string());
                    if let Some(Runtime::Object(child)) = child {
                        if let Object::Raw(route) = &mut self.objects[child] {
                            route.name =
                                name.unwrap_or_else(|| format!("_rustphp_unnamed_{child}"));
                        }
                        self.attach(id, child);
                        return Runtime::Object(id);
                    }
                    return self.unknown();
                }
                if method == "add" && self.builders.contains(&id) {
                    let values = self.arguments(args);
                    let Some(path) = arg(&values, 0, "path").and_then(Value::string) else {
                        return self.unknown();
                    };
                    let Some(controller) = arg(&values, 1, "controller").and_then(controller)
                    else {
                        return self.unknown();
                    };
                    let name = arg(&values, 2, "name")
                        .and_then(Value::string)
                        .unwrap_or_else(|| format!("_rustphp_unnamed_{}", self.objects.len()));
                    let child = self.push(Object::Raw(Route {
                        name,
                        path,
                        controller,
                        methods: "ANY".into(),
                        location: Some(Location {
                            path: self.path.into(),
                            line: line(self.text, expr.at),
                        }),
                    }));
                    self.attach(id, child);
                    return Runtime::Object(child);
                }
                if method == "add" {
                    let Some(parent) = self.parent(id) else {
                        return self.unknown();
                    };
                    let values = self.arguments(args);
                    let name = arg(&values, 0, "name").and_then(Value::string);
                    let Some(name) = name else {
                        return self.unknown();
                    };
                    let path = arg(&values, 1, "path");
                    let paths = path.map(Value::paths).unwrap_or_default();
                    let mut routes = Vec::new();
                    if !paths.is_empty() {
                        for (locale, path) in paths {
                            routes.push(Route {
                                name: locale
                                    .map(|locale| format!("{name}.{locale}"))
                                    .unwrap_or_else(|| name.clone()),
                                path,
                                methods: "ANY".into(),
                                controller: String::new(),
                                location: Some(Location {
                                    path: self.path.into(),
                                    line: line(self.text, expr.at),
                                }),
                            });
                        }
                    } else if let Some((_, e)) = args.get(1) {
                        if let Runtime::Object(raw) = self.eval(e) {
                            if let Object::Raw(mut route) = self.objects[raw].clone() {
                                route.name = name;
                                routes.push(route);
                            }
                        }
                    }
                    if routes.is_empty() {
                        return self.unknown();
                    }
                    if let Object::Group { modifier, .. } = &self.objects[parent] {
                        let defaults = Modifier {
                            methods: modifier.methods.clone(),
                            controller: modifier.controller.clone(),
                            ..Default::default()
                        };
                        if !self.builders.contains(&parent) && !self.collections.contains(&parent) {
                            routes = defaults.apply(routes, false, self.inventory);
                        }
                    }
                    let child = self.push(Object::Routes { routes, parent });
                    self.attach(parent, child);
                    return Runtime::Object(child);
                }
                let values = self.arguments(args);
                if method == "collection" {
                    let Some(parent) = self.parent(id) else {
                        return self.unknown();
                    };
                    let name = arg(&values, 0, "name")
                        .and_then(Value::string)
                        .unwrap_or_default();
                    let mut modifier = Modifier {
                        name,
                        ..Default::default()
                    };
                    if let Object::Group {
                        modifier: defaults, ..
                    } = &self.objects[parent]
                    {
                        modifier.methods = defaults.methods.clone();
                        modifier.controller = defaults.controller.clone();
                    }
                    let child = self.push(Object::Group {
                        items: Vec::new(),
                        modifier,
                    });
                    self.attach(parent, child);
                    return Runtime::Object(child);
                }
                if method == "import" {
                    let Some(resource) = arg(&values, 0, "resource").and_then(|value| {
                        value
                            .string()
                            .or_else(|| value.get("path").and_then(Value::string))
                    }) else {
                        return self.unknown();
                    };
                    let import = Import {
                        resource,
                        ty: arg(
                            &values,
                            if self.builders.contains(&id) { 2 } else { 1 },
                            "type",
                        )
                        .and_then(Value::string)
                        .unwrap_or_default(),
                        optional: matches!(
                            arg(&values, 2, "ignoreErrors"),
                            Some(Value::Bool(true))
                        ),
                        exclude: arg(&values, 3, "exclude")
                            .map(Value::strings)
                            .unwrap_or_default(),
                        modifier: Modifier {
                            prefixes: if self.builders.contains(&id) {
                                arg(&values, 1, "prefix")
                                    .map(Value::paths)
                                    .unwrap_or_default()
                            } else {
                                Vec::new()
                            },
                            ..Default::default()
                        },
                    };
                    let child = self.push(Object::Import(import));
                    if let Some(parent) = self.parent(id) {
                        self.attach(parent, child);
                    }
                    return Runtime::Object(child);
                }
                let first = values
                    .first()
                    .map(|(_, v)| v.clone())
                    .unwrap_or(Value::Unknown);
                if self.collections.contains(&id)
                    && matches!(
                        method.as_str(),
                        "addPrefix" | "addNamePrefix" | "setMethods" | "addDefaults"
                    )
                {
                    let mut modifier = Modifier::default();
                    match method.as_str() {
                        "addPrefix" => modifier.prefixes = first.paths(),
                        "addNamePrefix" => modifier.name = first.string().unwrap_or_default(),
                        "setMethods" => modifier.methods = Some(methods(first.strings())),
                        "addDefaults" => {
                            modifier.controller = first.get("_controller").and_then(controller)
                        }
                        _ => {}
                    }
                    let items = if let Object::Group { items, .. } = &mut self.objects[id] {
                        std::mem::take(items)
                    } else {
                        Vec::new()
                    };
                    let wrapper = self.push(Object::Group { items, modifier });
                    self.applied.insert(wrapper);
                    self.attach(id, wrapper);
                    return Runtime::Object(id);
                }
                match &mut self.objects[id] {
                    Object::Group { modifier, .. } | Object::Import(Import { modifier, .. }) => {
                        match method.as_str() {
                            "prefix" | "addPrefix" => {
                                let prefixes = first.paths();
                                if prefixes.is_empty() {
                                    self.inventory.incomplete = true;
                                } else {
                                    modifier.prefixes = prefixes;
                                }
                                modifier.trailing_slash = !matches!(
                                    arg(&values, 1, "trailingSlashOnRoot"),
                                    Some(Value::Bool(false))
                                );
                            }
                            "namePrefix" | "addNamePrefix" => {
                                if let Some(name) = first.string() {
                                    modifier.name = name;
                                } else {
                                    self.inventory.incomplete = true;
                                }
                            }
                            "methods" | "setMethods" => {
                                modifier.methods = Some(methods(first.strings()))
                            }
                            "controller" => modifier.controller = controller(&first),
                            "setDefault" => {
                                if first.string().as_deref() == Some("_controller") {
                                    modifier.controller =
                                        arg(&values, 1, "value").and_then(controller);
                                }
                            }
                            "defaults" | "addDefaults" => {
                                if let Some(value) = first.get("_controller") {
                                    modifier.controller = controller(value);
                                    if modifier.controller.is_none() {
                                        self.inventory.incomplete = true;
                                    }
                                }
                            }
                            "requirements" | "options" | "host" | "schemes" | "condition"
                            | "locale" | "format" | "stateless" | "utf8" | "priority" => {}
                            _ => self.inventory.incomplete = true,
                        }
                    }
                    Object::Routes { routes, .. } => {
                        for route in routes {
                            match method.as_str() {
                                "controller" => {
                                    if let Some(controller) = controller(&first) {
                                        route.controller = controller;
                                    } else {
                                        self.inventory.incomplete = true;
                                    }
                                }
                                "methods" | "setMethods" => {
                                    route.methods = methods(first.strings())
                                }
                                "defaults" | "addDefaults" => {
                                    if let Some(controller) =
                                        first.get("_controller").and_then(controller)
                                    {
                                        route.controller = controller;
                                    }
                                }
                                "requirements" | "options" | "host" | "schemes" | "condition"
                                | "locale" | "format" | "stateless" | "utf8" | "priority" => {}
                                _ => self.inventory.incomplete = true,
                            }
                        }
                    }
                    Object::Raw(route) => match method.as_str() {
                        "setPath" => {
                            if let Some(path) = first.string() {
                                route.path = path;
                            }
                        }
                        "setMethods" => route.methods = methods(first.strings()),
                        "setDefault" => {
                            if first.string().as_deref() == Some("_controller") {
                                route.controller = arg(&values, 1, "value")
                                    .and_then(controller)
                                    .unwrap_or_default();
                            }
                        }
                        "setDefaults" => {
                            route.controller = first
                                .get("_controller")
                                .and_then(controller)
                                .unwrap_or_default();
                        }
                        "addDefaults" => {
                            if let Some(value) = first.get("_controller") {
                                route.controller = controller(value).unwrap_or_default();
                            }
                        }
                        _ => self.inventory.incomplete = true,
                    },
                }
                Runtime::Object(id)
            }
        }
    }
    fn arguments(&mut self, args: &[(Option<String>, Expr)]) -> Vec<(Option<String>, Value)> {
        args.iter()
            .map(|(k, e)| (k.clone(), self.eval(e).value()))
            .collect()
    }
    fn statements(&mut self, statements: &[Stmt]) -> Option<Runtime> {
        for statement in statements {
            match statement {
                Stmt::Assign(name, expr) => {
                    let value = self.eval(expr);
                    self.vars.insert(name.clone(), value);
                }
                Stmt::Expr(expr) => {
                    self.eval(expr);
                }
                Stmt::Return(expr) => return Some(self.eval(expr)),
                Stmt::If(expr, yes, no) => {
                    let value = self.eval(expr).value();
                    let body = match value {
                        Value::Bool(true) => yes,
                        Value::Bool(false) => no,
                        _ => {
                            self.inventory.incomplete = true;
                            continue;
                        }
                    };
                    if let Some(value) = self.statements(body) {
                        return Some(value);
                    }
                }
                Stmt::Unknown => self.inventory.incomplete = true,
            }
        }
        None
    }
    fn entries(&mut self, id: usize, active: &mut BTreeSet<usize>) -> Vec<Entry> {
        if !active.insert(id) || active.len() > 64 {
            self.inventory.incomplete = true;
            return Vec::new();
        }
        let entries = match self.objects[id].clone() {
            Object::Group { items, modifier } => {
                let mut entries = Vec::new();
                for child in items {
                    entries.extend(self.entries(child, active));
                }
                let mut modifier = modifier;
                if !self.builders.contains(&id) && !self.applied.contains(&id) {
                    modifier.methods = None;
                    modifier.controller = None;
                }
                vec![Entry::Group(entries, modifier, self.applied.contains(&id))]
            }
            Object::Routes { routes, .. } => routes.into_iter().map(Entry::Route).collect(),
            Object::Raw(route) => vec![Entry::Route(route)],
            Object::Import(import) => vec![Entry::Import(import)],
        };
        active.remove(&id);
        entries
    }
}
fn arg<'a>(args: &'a [(Option<String>, Value)], index: usize, name: &str) -> Option<&'a Value> {
    args.iter()
        .find(|(key, _)| key.as_deref() == Some(name))
        .map(|(_, v)| v)
        .or_else(|| args.get(index).filter(|(k, _)| k.is_none()).map(|(_, v)| v))
}
fn controller(value: &Value) -> Option<String> {
    match value.unwrapped() {
        Value::String(s) => Some(s.clone()),
        Value::Array(values) if values.len() == 2 => Some(format!(
            "{}::{}",
            values[0].1.string()?,
            values[1].1.string()?
        )),
        _ => None,
    }
}
pub(in crate::php::symfony) fn names(text: &str) -> (String, BTreeMap<String, String>) {
    let mut namespace = String::new();
    let mut aliases = BTreeMap::new();
    // Top-level use declarations (including grouped and aliased imports).
    let (tokens, _) = php::tokenize(text);
    let tokens: Vec<_> = tokens.into_iter().filter(|t| !t.kind.is_trivia()).collect();
    let mut at = 0;
    let mut depth = 0;
    while at < tokens.len() {
        let word = tokens[at].text(text);
        if word == "namespace" && depth == 0 {
            let mut next = at + 1;
            let mut name = String::new();
            while next < tokens.len() && !matches!(tokens[next].text(text), ";" | "{") {
                name.push_str(tokens[next].text(text));
                next += 1;
            }
            namespace = name;
        }
        if word == "{" {
            depth += 1;
        }
        if word == "}" {
            depth -= 1;
        }
        if word != "use" || depth != 0 {
            at += 1;
            continue;
        }
        at += 1;
        let from = at;
        while at < tokens.len() && tokens[at].text(text) != ";" {
            at += 1;
        }
        let words = tokens[from..at]
            .iter()
            .map(|t| t.text(text))
            .collect::<Vec<_>>()
            .join(" ");
        let function_use = words.starts_with("function ");
        let words = if function_use {
            words.trim_start_matches("function ").to_string()
        } else {
            words
        };
        let (prefix, body) = if let Some((prefix, body)) = words.split_once('{') {
            (
                prefix.replace(' ', ""),
                body.trim_end_matches('}').trim().to_string(),
            )
        } else {
            (String::new(), words)
        };
        for part in body.split(',') {
            let parts: Vec<_> = part.split_whitespace().collect();
            if parts.is_empty() || parts[0] == "const" {
                continue;
            }
            let function = function_use || parts[0] == "function";
            let parts = if parts[0] == "function" {
                &parts[1..]
            } else {
                &parts[..]
            };
            if parts.is_empty() {
                continue;
            }
            let full = format!("{prefix}{}", parts[0])
                .trim_start_matches('\\')
                .to_string();
            let alias = if parts.len() == 3 && parts[1] == "as" {
                parts[2].to_string()
            } else {
                full.rsplit('\\').next().unwrap_or("").to_string()
            };
            aliases.insert(
                if function {
                    format!("function {alias}")
                } else {
                    alias
                },
                full,
            );
        }
    }
    (namespace, aliases)
}
pub(super) fn parse(path: &Path, text: &str, env: &str, inventory: &mut Inventory) -> Vec<Entry> {
    let (tokens, errors) = php::tokenize(text);
    if !errors.is_empty() {
        inventory.incomplete = true;
    }
    let tokens = tokens
        .into_iter()
        .filter(|t| {
            !t.kind.is_trivia()
                && !matches!(
                    t.kind,
                    PhpTokenKind::OpenTag | PhpTokenKind::CloseTag | PhpTokenKind::InlineHtml
                )
        })
        .map(|t| Token {
            text: t.text(text).into(),
            at: usize::from(t.range.start()),
        })
        .collect();
    let mut parser = Parser {
        tokens,
        at: 0,
        depth: 0,
    };
    let statements = parser.statements(false);
    let (namespace, aliases) = names(text);
    let mut eval = Eval {
        path,
        text,
        env,
        vars: BTreeMap::new(),
        namespace,
        aliases,
        builders: BTreeSet::new(),
        collections: BTreeSet::new(),
        applied: BTreeSet::new(),
        objects: vec![Object::Group {
            items: Vec::new(),
            modifier: Modifier::default(),
        }],
        inventory,
        steps: 0,
    };
    eval.vars.insert("$loader".into(), Runtime::Object(0));
    eval.vars.insert("$this".into(), Runtime::Object(0));
    let mut returned = eval.statements(&statements);
    if let Some(Runtime::Closure(params, body)) = returned {
        for (param, ty) in params {
            if eval.resolve(&ty) == "Symfony\\Component\\Routing\\RouteCollectionBuilder" {
                eval.builders.insert(0);
            }
            eval.vars.insert(param, Runtime::Object(0));
        }
        // PhpFileLoader ignores the callback's return value and keeps its injected collection.
        eval.statements(&body);
        returned = Some(Runtime::Object(0));
    }
    match returned {
        Some(Runtime::Object(id)) => eval.entries(id, &mut BTreeSet::new()),
        Some(Runtime::Data(value)) => definitions(path, &value, 1, env, eval.inventory),
        Some(Runtime::Unknown) => {
            eval.inventory.incomplete = true;
            Vec::new()
        }
        _ => eval.entries(0, &mut BTreeSet::new()),
    }
}
/// Doctrine-style @Route annotations: only the official imported/FQN annotation
/// is recognized, and only a declaration's own docblock is consulted.
pub(super) fn annotations(
    path: &Path,
    text: &str,
    env: &str,
    inventory: &mut Inventory,
) -> Vec<Route> {
    let (namespace, aliases) = names(text);
    let (tokens, _) = php::tokenize(text);
    let significant: Vec<_> = tokens
        .into_iter()
        .filter(|t| !t.kind.is_trivia() || t.kind == PhpTokenKind::DocComment)
        .collect();
    let mut class = String::new();
    let mut prefix = Vec::new();
    let mut name_prefix = String::new();
    let mut class_methods = Vec::new();
    let mut class_env = None;
    let mut out = Vec::new();
    let mut invokables = Vec::new();
    let mut class_args = Vec::new();
    let mut class_doc_line = 1;
    let mut doc = None;
    for (index, token) in significant.iter().enumerate() {
        if token.kind == PhpTokenKind::DocComment {
            doc = Some(*token);
            continue;
        }
        let word = token.text(text);
        if word == "class"
            && !index
                .checked_sub(1)
                .and_then(|at| significant.get(at))
                .is_some_and(|t| t.text(text) == "::")
        {
            if let Some(name) = significant.get(index + 1) {
                prefix.clear();
                name_prefix.clear();
                class_methods.clear();
                class_env = None;
                class_args.clear();
                class = if namespace.is_empty() {
                    name.text(text).into()
                } else {
                    format!("{namespace}\\{}", name.text(text))
                };
                if let Some(doc) = doc.take() {
                    class_doc_line = line(text, usize::from(doc.range.start()));
                    class_args = annotation_arguments(doc.text(text), &aliases);
                    for args in &class_args {
                        prefix = annotation_paths(args).unwrap_or_else(|| {
                            inventory.incomplete = true;
                            Vec::new()
                        });
                        name_prefix = annotation_value(&args, "name").unwrap_or_default();
                        class_env = annotation_value(&args, "env");
                        class_methods = annotation_methods(&args);
                    }
                }
            }
            continue;
        }
        if word == "function" && !class.is_empty() {
            let mut next = index + 1;
            if significant.get(next).is_some_and(|t| t.text(text) == "&") {
                next += 1;
            }
            let Some(method) = significant.get(next) else {
                continue;
            };
            if method.text(text) == "__invoke" {
                for args in &class_args {
                    if annotation_value(args, "env")
                        .as_deref()
                        .is_some_and(|e| e != env)
                    {
                        continue;
                    }
                    let name = annotation_value(args, "name")
                        .unwrap_or_else(|| default_name(&class, "__invoke", 0));
                    let Some(paths) = annotation_paths(args) else {
                        inventory.incomplete = true;
                        continue;
                    };
                    for (locale, route_path) in paths {
                        invokables.push(Route {
                            name: locale
                                .map(|locale| format!("{name}.{locale}"))
                                .unwrap_or_else(|| name.clone()),
                            path: route_path,
                            methods: methods(annotation_methods(args)),
                            controller: class.clone(),
                            location: Some(Location {
                                path: path.into(),
                                line: class_doc_line,
                            }),
                        });
                    }
                }
            }
            let Some(doc) = doc.take() else {
                continue;
            };
            if class_env.as_deref().is_some_and(|e| e != env) {
                continue;
            }
            let mut unnamed = 0;
            for args in annotation_arguments(doc.text(text), &aliases) {
                if annotation_value(&args, "env")
                    .as_deref()
                    .is_some_and(|e| e != env)
                {
                    continue;
                }
                let method = method.text(text);
                let name = annotation_value(&args, "name").unwrap_or_else(|| {
                    let name = default_name(&class, method, unnamed);
                    unnamed += 1;
                    name
                });
                let Some(paths) = annotation_paths(&args) else {
                    inventory.incomplete = true;
                    continue;
                };
                let mut verbs = class_methods.clone();
                verbs.extend(annotation_methods(&args));
                let location = Some(Location {
                    path: path.into(),
                    line: line(text, usize::from(doc.range.start())),
                });
                let routes = paths
                    .into_iter()
                    .map(|(locale, route_path)| Route {
                        name: locale
                            .map(|locale| format!("{name}.{locale}"))
                            .unwrap_or_else(|| name.clone()),
                        path: route_path,
                        methods: methods(verbs.clone()),
                        controller: if method == "__invoke" {
                            class.clone()
                        } else {
                            format!("{class}::{method}")
                        },
                        location: location.clone(),
                    })
                    .collect();
                out.extend(
                    Modifier {
                        prefixes: prefix.clone(),
                        name: name_prefix.clone(),
                        ..Default::default()
                    }
                    .apply(routes, false, inventory),
                );
            }
        }
        // A property's or unrelated statement's docblock never attaches to a later method.
        if matches!(word, ";" | "}") {
            doc = None;
        }
    }
    let known_routes = out.clone();
    for route in invokables {
        if !known_routes.iter().any(|known| {
            known.controller == route.controller
                || known
                    .controller
                    .starts_with(&format!("{}::", route.controller))
        }) {
            out.push(route);
        }
    }
    out
}
fn default_name(class: &str, method: &str, index: usize) -> String {
    let mut name = format!("{}_{}", class.replace('\\', "_"), method).to_lowercase();
    if index > 0 {
        name.push_str(&format!("_{index}"));
    }
    let name = regex::Regex::new("(bundle|controller)_")
        .unwrap()
        .replace_all(&name, "_")
        .into_owned();
    let name = if method.ends_with("Action") || method.ends_with("_action") {
        regex::Regex::new(r"action(_\d+)?$")
            .unwrap()
            .replace(&name, "$1")
            .into_owned()
    } else {
        name
    };
    name.replace("__", "_")
}
fn annotation_paths(args: &str) -> Option<Vec<(Option<String>, String)>> {
    let args = args.trim();
    let value = if args.starts_with(['\'', '"', '{']) {
        args
    } else if let Some(found) = regex::Regex::new(r"\bpath\s*=\s*").ok()?.find(args) {
        &args[found.end()..]
    } else if args.is_empty() || regex::Regex::new(r"^\w+\s*=").ok()?.is_match(args) {
        return Some(vec![(None, String::new())]);
    } else {
        return None;
    };
    if value.starts_with(['\'', '"']) {
        return annotation_first(value).map(|path| vec![(None, path)]);
    }
    if !value.starts_with('{') {
        return None;
    }
    let mut converted = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut depth = 0;
    for c in value.chars() {
        if let Some(q) = quote {
            converted.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => {
                quote = Some(c);
                converted.push(c);
            }
            '{' => {
                depth += 1;
                converted.push('[');
            }
            '}' => {
                depth -= 1;
                converted.push(']');
                if depth == 0 {
                    break;
                }
            }
            '=' => converted.push_str("=>"),
            _ => converted.push(c),
        }
    }
    if depth != 0 {
        return None;
    }
    let code = format!("<?php {converted}");
    let (tokens, errors) = php::tokenize(&code);
    if !errors.is_empty() {
        return None;
    }
    let tokens = tokens
        .into_iter()
        .filter(|t| !t.kind.is_trivia() && t.kind != PhpTokenKind::OpenTag)
        .map(|t| Token {
            text: t.text(&code).into(),
            at: usize::from(t.range.start()),
        })
        .collect();
    let mut parser = Parser {
        tokens,
        at: 0,
        depth: 0,
    };
    fn literal(expr: &Expr) -> Option<Value> {
        match &expr.kind {
            E::Literal(v) => Some(v.clone()),
            E::Array(pairs) => Some(Value::Array(
                pairs
                    .iter()
                    .map(|(k, v)| {
                        Some((
                            match k {
                                Some(key) => Some(literal(key)?.string()?),
                                None => None,
                            },
                            literal(v)?,
                        ))
                    })
                    .collect::<Option<Vec<_>>>()?,
            )),
            _ => None,
        }
    }
    let value = literal(&parser.expr())?;
    let paths = value.paths();
    (!paths.is_empty()).then_some(paths)
}
fn annotation_arguments(text: &str, aliases: &BTreeMap<String, String>) -> Vec<String> {
    let mut out = Vec::new();
    let re = regex::Regex::new(r"@([A-Za-z_\\][A-Za-z_0-9\\]*)\s*\(").unwrap();
    for m in re.captures_iter(text) {
        let name = &m[1];
        let resolved = if name.starts_with('\\') {
            name.trim_start_matches('\\').to_string()
        } else {
            let (head, tail) = name.split_once('\\').unwrap_or((name, ""));
            aliases
                .get(head)
                .or_else(|| {
                    aliases
                        .iter()
                        .find(|(alias, _)| alias.eq_ignore_ascii_case(head))
                        .map(|(_, full)| full)
                })
                .map(|base| {
                    if tail.is_empty() {
                        base.clone()
                    } else {
                        format!("{base}\\{tail}")
                    }
                })
                .unwrap_or_else(|| name.into())
        };
        if !matches!(
            resolved.as_str(),
            "Symfony\\Component\\Routing\\Annotation\\Route"
                | "Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\Route"
        ) {
            continue;
        }
        let start = m.get(0).unwrap().end();
        let mut depth = 1;
        let mut quote = None;
        let mut escaped = false;
        for (at, c) in text[start..].char_indices() {
            if let Some(q) = quote {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == q {
                    quote = None;
                }
            } else {
                match c {
                    '\'' | '"' => quote = Some(c),
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            out.push(
                                text[start..start + at]
                                    .lines()
                                    .map(|line| {
                                        line.trim_start().trim_start_matches('*').trim_start()
                                    })
                                    .collect::<Vec<_>>()
                                    .join(" "),
                            );
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    out
}
fn annotation_value(args: &str, key: &str) -> Option<String> {
    let re = regex::Regex::new(&format!(r#"\b{}\s*=\s*(['"])"#, regex::escape(key))).ok()?;
    let found = re.find(args)?;
    annotation_first(&args[found.end() - 1..])
}
fn annotation_first(args: &str) -> Option<String> {
    let args = args.trim();
    let quote = args.chars().next()?;
    if !matches!(quote, '\'' | '"') {
        return None;
    }
    let mut escaped = false;
    for (at, c) in args[1..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
            continue;
        }
        if c == quote {
            return string(&args[..at + 2]);
        }
    }
    None
}
fn annotation_methods(args: &str) -> Vec<String> {
    let Some(at) = args.find("methods") else {
        return Vec::new();
    };
    let rest = &args[at..];
    let end = rest
        .find('}')
        .or_else(|| rest.find(']'))
        .unwrap_or(rest.len());
    let re = regex::Regex::new(r#"['"]([A-Za-z]+)['"]"#).unwrap();
    re.captures_iter(&rest[..end])
        .map(|m| m[1].into())
        .collect()
}

pub(in crate::php::symfony) fn script(text: &str) -> (Vec<Stmt>, bool) {
    let (tokens, errors) = php::tokenize(text);
    let tokens = tokens
        .into_iter()
        .filter(|t| {
            !t.kind.is_trivia()
                && !matches!(
                    t.kind,
                    PhpTokenKind::OpenTag | PhpTokenKind::CloseTag | PhpTokenKind::InlineHtml
                )
        })
        .map(|t| Token {
            text: t.text(text).into(),
            at: usize::from(t.range.start()),
        })
        .collect();
    let mut parser = Parser {
        tokens,
        at: 0,
        depth: 0,
    };
    (parser.statements(false), !errors.is_empty())
}
pub(in crate::php::symfony) fn expression(text: &str) -> Expr {
    let code = format!("<?php {text}");
    let (tokens, _) = php::tokenize(&code);
    let tokens = tokens
        .into_iter()
        .filter(|t| !t.kind.is_trivia() && t.kind != PhpTokenKind::OpenTag)
        .map(|t| Token {
            text: t.text(&code).into(),
            at: usize::from(t.range.start()).saturating_sub(6),
        })
        .collect();
    Parser {
        tokens,
        at: 0,
        depth: 0,
    }
    .expr()
}

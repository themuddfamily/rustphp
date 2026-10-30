//! Small bounded routing XML reader. No DTDs, external entities or includes.
use super::*;
#[derive(Clone, Debug, Default)]
pub(in crate::php::symfony) struct Node {
    pub(in crate::php::symfony) name: String,
    qualified: String,
    pub(in crate::php::symfony) attrs: BTreeMap<String, String>,
    pub(in crate::php::symfony) children: Vec<Node>,
    pub(in crate::php::symfony) text: String,
    pub(in crate::php::symfony) line: usize,
}
fn decode(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let end = rest[at..].find(';')? + at;
        let value = &rest[at + 1..end];
        match value {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ => {
                let number = if let Some(n) = value.strip_prefix("#x") {
                    u32::from_str_radix(n, 16).ok()?
                } else {
                    value.strip_prefix('#')?.parse().ok()?
                };
                out.push(char::from_u32(number)?);
            }
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}
fn node(tag: &str, line: usize) -> Option<Node> {
    let mut chars = tag.char_indices().peekable();
    let mut name = String::new();
    while let Some((_, c)) = chars.peek() {
        if c.is_whitespace() || *c == '/' {
            break;
        }
        name.push(*c);
        chars.next();
    }
    let mut attrs = BTreeMap::new();
    while let Some((_, c)) = chars.peek() {
        if c.is_whitespace() || *c == '/' {
            chars.next();
            continue;
        }
        let mut key = String::new();
        while let Some((_, c)) = chars.peek() {
            if *c == '=' || c.is_whitespace() {
                break;
            }
            key.push(*c);
            chars.next();
        }
        while chars.peek().is_some_and(|(_, c)| c.is_whitespace()) {
            chars.next();
        }
        if chars.next()?.1 != '=' {
            return None;
        }
        while chars.peek().is_some_and(|(_, c)| c.is_whitespace()) {
            chars.next();
        }
        let quote = chars.next()?.1;
        if !matches!(quote, '\'' | '"') {
            return None;
        }
        let mut value = String::new();
        let mut closed = false;
        for (_, c) in chars.by_ref() {
            if c == quote {
                closed = true;
                break;
            }
            value.push(c);
        }
        if !closed {
            return None;
        }
        attrs.insert(key, decode(&value)?);
    }
    Some(Node {
        qualified: name.clone(),
        name: name.rsplit(':').next()?.into(),
        attrs,
        children: Vec::new(),
        text: String::new(),
        line,
    })
}
pub(in crate::php::symfony) fn tree(text: &str) -> Option<Node> {
    let mut stack = vec![Node::default()];
    let mut at = 0;
    let mut count = 0;
    while at < text.len() {
        let Some(open) = text[at..].find('<').map(|i| at + i) else {
            break;
        };
        stack.last_mut()?.text.push_str(&decode(&text[at..open])?);
        if text[open..].starts_with("<!--") {
            at = open + 4 + text[open + 4..].find("-->")? + 3;
            continue;
        }
        if text[open..].starts_with("<?") {
            at = open + 2 + text[open + 2..].find("?>")? + 2;
            continue;
        }
        if text[open..].starts_with("<!") {
            return None;
        }
        let mut quote = None;
        let mut close = None;
        for (i, c) in text[open + 1..].char_indices() {
            if let Some(q) = quote {
                if c == q {
                    quote = None;
                }
            } else if matches!(c, '\'' | '"') {
                quote = Some(c);
            } else if c == '>' {
                close = Some(open + 1 + i);
                break;
            }
        }
        let close = close?;
        let tag = text[open + 1..close].trim();
        if let Some(name) = tag.strip_prefix('/') {
            let child = stack.pop()?;
            if child.qualified != name.trim() || stack.is_empty() {
                return None;
            }
            stack.last_mut()?.children.push(child);
        } else {
            count += 1;
            if count > 100000 || stack.len() > 64 {
                return None;
            }
            let child = node(tag, line(text, open))?;
            if tag.ends_with('/') {
                stack.last_mut()?.children.push(child);
            } else {
                stack.push(child);
            }
        }
        at = close + 1;
    }
    if stack.len() != 1 {
        return None;
    }
    let root = stack.pop()?.children.into_iter().next()?;

    Some(root)
}
fn paths(node: &Node, tag: &str, attribute: &str) -> Vec<(Option<String>, String)> {
    let paths: Vec<_> = node
        .children
        .iter()
        .filter(|n| n.name == tag)
        .map(|n| (n.attrs.get("locale").cloned(), n.text.clone()))
        .collect();
    if paths.is_empty() {
        node.attrs
            .get(attribute)
            .map(|p| vec![(None, p.clone())])
            .unwrap_or_default()
    } else {
        paths
    }
}
fn controller(node: &Node) -> Option<String> {
    node.attrs.get("controller").cloned().or_else(|| {
        node.children
            .iter()
            .find(|n| n.name == "default" && n.attrs.get("key").is_some_and(|k| k == "_controller"))
            .map(|n| n.text.trim().to_string())
    })
}
fn entries(
    path: &Path,
    nodes: &[Node],
    env: &str,
    inventory: &mut Inventory,
    namespaces: &BTreeMap<String, String>,
) -> Vec<Entry> {
    let mut out = Vec::new();
    for node in nodes {
        let mut scope = namespaces.clone();
        for (key, value) in &node.attrs {
            if key == "xmlns" {
                scope.insert(String::new(), value.clone());
            } else if let Some(prefix) = key.strip_prefix("xmlns:") {
                scope.insert(prefix.into(), value.clone());
            }
        }
        let prefix = node
            .qualified
            .split_once(':')
            .map(|(prefix, _)| prefix)
            .unwrap_or("");
        if scope
            .get(prefix)
            .is_some_and(|uri| uri != "http://symfony.com/schema/routing")
        {
            continue;
        }
        if !prefix.is_empty() && !scope.contains_key(prefix) {
            inventory.incomplete = true;
            continue;
        }
        match node.name.as_str() {
            "when" => {
                if node.attrs.get("env").is_some_and(|e| e == env) {
                    out.extend(entries(path, &node.children, env, inventory, &scope));
                }
            }
            "route" => {
                let Some(name) = node.attrs.get("id") else {
                    inventory.incomplete = true;
                    continue;
                };
                let paths = paths(node, "path", "path");
                if paths.is_empty() {
                    inventory.incomplete = true;
                }
                for (locale, route_path) in paths {
                    out.push(Entry::Route(Route {
                        name: locale
                            .map(|locale| format!("{name}.{locale}"))
                            .unwrap_or_else(|| name.clone()),
                        path: route_path,
                        methods: node
                            .attrs
                            .get("methods")
                            .map(|m| methods(vec![m.clone()]))
                            .unwrap_or_else(|| "ANY".into()),
                        controller: controller(node).unwrap_or_default(),
                        location: Some(Location {
                            path: path.into(),
                            line: node.line,
                        }),
                    }));
                }
            }
            "import" => {
                let Some(resource) = node.attrs.get("resource") else {
                    inventory.incomplete = true;
                    continue;
                };
                let mut exclude = node
                    .attrs
                    .get("exclude")
                    .map(|s| vec![s.clone()])
                    .unwrap_or_default();
                exclude.extend(
                    node.children
                        .iter()
                        .filter(|n| n.name == "exclude")
                        .map(|n| n.text.clone()),
                );
                out.push(Entry::Import(Import {
                    resource: resource.clone(),
                    ty: node.attrs.get("type").cloned().unwrap_or_default(),
                    exclude,
                    optional: node.attrs.get("ignore-errors").is_some_and(|s| s == "true"),
                    modifier: Modifier {
                        prefixes: paths(node, "prefix", "prefix"),
                        name: node.attrs.get("name-prefix").cloned().unwrap_or_default(),
                        methods: node.attrs.get("methods").map(|m| methods(vec![m.clone()])),
                        controller: controller(node),
                        trailing_slash: node
                            .attrs
                            .get("trailing-slash-on-root")
                            .is_none_or(|s| s != "false"),
                    },
                }));
            }
            _ => inventory.incomplete = true,
        }
    }
    out
}
pub(super) fn parse(path: &Path, text: &str, env: &str, inventory: &mut Inventory) -> Vec<Entry> {
    let Some(root) = tree(text) else {
        inventory.incomplete = true;
        inventory.errors.push(format!(
            "Cannot statically parse routing XML {}",
            path.display()
        ));
        return Vec::new();
    };
    if root.name != "routes" {
        inventory.incomplete = true;
        return Vec::new();
    }
    let namespaces: BTreeMap<_, _> = root
        .attrs
        .iter()
        .filter_map(|(key, value)| {
            if key == "xmlns" {
                Some((String::new(), value.clone()))
            } else {
                key.strip_prefix("xmlns:")
                    .map(|prefix| (prefix.into(), value.clone()))
            }
        })
        .collect();
    let prefix = root
        .qualified
        .split_once(':')
        .map(|(prefix, _)| prefix)
        .unwrap_or("");
    if namespaces
        .get(prefix)
        .is_some_and(|uri| uri != "http://symfony.com/schema/routing")
    {
        inventory.incomplete = true;
        return Vec::new();
    }
    entries(path, &root.children, env, inventory, &namespaces)
}

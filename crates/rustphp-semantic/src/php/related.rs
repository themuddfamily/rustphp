//! Source-only framework relationships, never route-name/filename coincidences.
//! All targets must be physical captured files. Queries do not read the FS,
//! execute PHP, resolve runtime loaders or install overlays in a shared database.
use super::{
    db::PhpDb,
    doctrine,
    model::Location,
    names::{NameContext, NameRole},
    query,
    twig::{self, TwigProject},
    types::{decode_string, PhpType},
};
use rustphp_core::{CancellationToken, TextRange, TextSize};
use rustphp_syntax::{
    blade,
    php::{
        ast::{self, PhpAstNode},
        PhpNodeKind as N, PhpSyntaxNode,
    },
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    View,
    Render,
    Template,
    Migration,
    Model,
    Entity,
}
impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::View => "View",
            Self::Render => "Render site",
            Self::Template => "Template reference",
            Self::Migration => "Migration",
            Self::Model => "Model",
            Self::Entity => "Entity",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub location: Location,
    pub evidence: Location,
    pub kind: Kind,
}
#[derive(Clone, Copy)]
pub struct Project<'a> {
    pub root: &'a Path,
    pub db: &'a PhpDb,
    pub php_files: &'a [PathBuf],
    pub templates: &'a [(PathBuf, String)],
    pub doctrine_xml: &'a [(PathBuf, String)],
    pub twig_loader: Option<&'a twig::loader::TwigLoader>,
    pub laravel: bool,
    pub symfony: bool,
    pub blade_directives: &'a [blade::CustomDirective],
    pub cancellation: Option<&'a CancellationToken>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Edge {
    left: Location,
    scope: TextRange,
    right: Location,
    evidence: Location,
    left_kind: Kind,
    right_kind: Kind,
}
#[derive(Default)]
pub struct Graph {
    edges: Vec<Edge>,
    pub partial: bool,
}
impl Graph {
    fn add(&mut self, edge: Edge) {
        if self.edges.len() >= 4096 {
            self.partial = true;
            return;
        }
        if !self.edges.contains(&edge) {
            self.edges.push(edge)
        }
    }
    /// PHP declarations select their innermost function/class scope. Template
    /// files expose actual include/render relationships in both directions.
    pub fn related(&self, project: &Project<'_>, path: &Path, offset: TextSize) -> Vec<Hit> {
        let focus = if project
            .templates
            .iter()
            .any(|(template, _)| template == path)
        {
            None
        } else {
            project
                .db
                .parse(path)
                .map(|parse| {
                    let root = parse.syntax_node();
                    root.descendants()
                        .filter(|n| {
                            matches!(
                                n.kind().node(),
                                Some(
                                    N::MethodDecl
                                        | N::FunctionDecl
                                        | N::Closure
                                        | N::ArrowFunction
                                        | N::ClassDecl
                                        | N::TraitDecl
                                        | N::InterfaceDecl
                                )
                            ) && n.text_range().contains_inclusive(offset)
                        })
                        .min_by_key(|n| n.text_range().len())
                        .map(|n| n.text_range())
                })
                .flatten()
        };
        let mut out = Vec::new();
        for edge in &self.edges {
            let target = if edge.left.path == path
                && (focus.is_none_or(|f| {
                    f.contains_range(edge.evidence.range) || edge.scope.contains_range(f)
                }) || edge.scope.contains_inclusive(offset))
            {
                Some((&edge.right, edge.right_kind))
            } else if edge.right.path == path
                && focus.is_none_or(|scope| scope.contains_range(edge.right.range))
            {
                Some((&edge.left, edge.left_kind))
            } else {
                None
            };
            if let Some((location, kind)) = target {
                if location.path == path
                    && (kind != Kind::Entity || edge.left.range == edge.right.range)
                {
                    continue;
                }
                let hit = Hit {
                    location: location.clone(),
                    evidence: edge.evidence.clone(),
                    kind,
                };
                if !out.contains(&hit) {
                    out.push(hit)
                }
            }
        }
        out.sort_by(|a, b| {
            (&a.location.path, a.location.range.start())
                .cmp(&(&b.location.path, b.location.range.start()))
        });
        out
    }
}
fn owner(path: &Path, node: &PhpSyntaxNode) -> (Location, TextRange) {
    let function = node.ancestors().find_map(ast::FunctionLike::cast);
    let range = function
        .as_ref()
        .and_then(|f| f.name())
        .map(|n| n.syntax().text_range())
        .unwrap_or(node.text_range());
    (
        Location {
            path: path.into(),
            range,
        },
        function.map_or(node.text_range(), |f| f.syntax().text_range()),
    )
}
fn literal(node: &PhpSyntaxNode) -> Option<String> {
    if node.kind().node() != Some(N::Literal) {
        return None;
    }
    decode_string(&node.text().to_string())
}
fn args(list: Option<ast::ArgList>, names: &[&str]) -> Option<Vec<Option<ast::Expr>>> {
    let mut values = vec![None; names.len()];
    let mut pos = 0;
    for arg in list?.args() {
        if arg.is_spread() {
            return None;
        }
        let slot = if let Some(name) = arg.name() {
            names
                .iter()
                .position(|n| *n == name.syntax().text().to_string())?
        } else {
            let n = pos;
            pos += 1;
            n
        };
        if slot >= values.len() || values[slot].is_some() {
            return None;
        }
        values[slot] = Some(arg.value()?);
    }
    Some(values)
}
fn view<'a>(p: &'a Project<'_>, name: &str) -> Option<&'a PathBuf> {
    let (ns, name) = name
        .split_once("::")
        .map_or((None, name), |(ns, name)| (Some(ns), name));
    if name.is_empty()
        || name
            .split(['.', '/'])
            .any(|part| part.is_empty() || part == "..")
        || name.contains('\\')
        || name.contains("::")
    {
        return None;
    }
    let mut root = p.root.join("resources/views");
    if let Some(ns) = ns {
        if ns.is_empty() || ns.contains(['.', '/', '\\']) {
            return None;
        }
        root = root.join("vendor").join(ns)
    }
    let base = root.join(name.replace('.', '/'));
    for suffix in [".blade.php", ".php", "/index.blade.php"] {
        let candidate = PathBuf::from(format!("{}{suffix}", base.display()));
        if let Some((path, _)) = p.templates.iter().find(|(path, _)| path == &candidate) {
            return Some(path);
        }
    }
    None
}
fn template_edge(graph: &mut Graph, path: &Path, node: &PhpSyntaxNode, target: &Path) {
    let (left, scope) = owner(path, node);
    graph.add(Edge {
        left,
        scope,
        right: Location {
            path: target.into(),
            range: TextRange::empty(0.into()),
        },
        evidence: Location {
            path: path.into(),
            range: node.text_range(),
        },
        left_kind: Kind::Render,
        right_kind: Kind::View,
    })
}
fn receiver(
    p: &Project<'_>,
    path: &Path,
    root: &PhpSyntaxNode,
    node: &PhpSyntaxNode,
    bases: &[&str],
) -> bool {
    let unit = query::unit_at(p.db, path, root, node.text_range().start());
    let Some(PhpType::Named { fqn, .. }) = unit.types.type_of(node) else {
        return false;
    };
    if p.db.class_declaration_files(fqn).len() > 1 {
        return false;
    }
    bases
        .iter()
        .any(|base| fqn.eq_ignore_ascii_case(base) || p.db.is_subclass(fqn, base))
}
fn laravel_render(p: &Project<'_>, graph: &mut Graph, path: &Path, root: &PhpSyntaxNode) {
    for node in root.descendants() {
        if p.cancellation.is_some_and(|c| c.is_cancelled()) {
            return;
        }
        let (list, first) = if let Some(call) = ast::FuncCall::cast(node.clone()) {
            let Some(name) = call.name() else { continue };
            let names = NameContext::at(root, name.syntax().text_range().start());
            let candidates =
                names.resolve_function_or_constant(&name.text_name(), NameRole::Function);
            let resolved = p.db.first_function(&candidates);
            let fqn = resolved
                .as_ref()
                .map(|f| f.fqn.as_str())
                .unwrap_or_else(|| candidates.last().map(String::as_str).unwrap_or(""));
            if !fqn.eq_ignore_ascii_case("view") {
                continue;
            }
            if resolved.as_ref().is_some_and(|f| {
                !f.location
                    .path
                    .to_string_lossy()
                    .replace('\\', "/")
                    .contains("Illuminate/Foundation/helpers.php")
            }) {
                continue;
            }
            (call.args(), false)
        } else if let Some(call) = ast::StaticCall::cast(node.clone()) {
            let Some(class) = call.class().filter(|n| n.kind().node() == Some(N::Name)) else {
                continue;
            };
            let name = NameContext::at(root, class.text_range().start())
                .resolve_class_name(&crate::php::names::compact_text(&class));
            let method = call
                .name()
                .map(|n| n.name().to_ascii_lowercase())
                .unwrap_or_default();
            if name.eq_ignore_ascii_case("Illuminate\\Support\\Facades\\View")
                && matches!(method.as_str(), "make" | "first")
            {
                (call.args(), method == "first")
            } else {
                continue;
            }
        } else if let Some(call) = ast::MethodCall::cast(node.clone()) {
            let Some(object) = call.object() else {
                continue;
            };
            let name = call
                .name()
                .map(|n| n.name().to_ascii_lowercase())
                .unwrap_or_default();
            if !matches!(name.as_str(), "make" | "first")
                || !receiver(
                    p,
                    path,
                    root,
                    object.syntax(),
                    &[
                        "Illuminate\\Contracts\\View\\Factory",
                        "Illuminate\\View\\Factory",
                    ],
                )
            {
                continue;
            }
            (call.args(), name == "first")
        } else {
            continue;
        };
        let Some(values) = args(
            list,
            if first {
                &["views", "data", "mergeData"]
            } else {
                &["view", "data", "mergeData"]
            },
        ) else {
            continue;
        };
        let Some(value) = values.first().and_then(Option::as_ref) else {
            continue;
        };
        let target = if first {
            let Some(array) = ast::ArrayExpr::cast(value.syntax().clone()) else {
                continue;
            };
            let mut chosen = None;
            let mut invalid = false;
            for item in array.items() {
                if item.is_spread() {
                    invalid = true;
                    break;
                }
                let Some(name) = item.value().and_then(|v| literal(v.syntax())) else {
                    invalid = true;
                    break;
                };
                if chosen.is_none() {
                    chosen = view(p, &name)
                }
            }
            if invalid {
                None
            } else {
                chosen
            }
        } else {
            literal(value.syntax()).and_then(|name| view(p, &name))
        };
        if let Some(target) = target {
            template_edge(graph, path, &node, target)
        }
    }
}
fn template_links(p: &Project<'_>, graph: &mut Graph) {
    for (path, text) in p.templates {
        if p.cancellation.is_some_and(|c| c.is_cancelled()) {
            return;
        }
        let refs: Vec<(PathBuf, TextRange)> =
            if path.to_string_lossy().ends_with(".blade.php") && p.laravel {
                let tokens = blade::tokenize_with(text, p.blade_directives);
                blade::view_references(text, &tokens)
                    .into_iter()
                    .filter_map(|r| {
                        view(p, &r.name).map(|target| {
                            (
                                target.clone(),
                                TextRange::new(
                                    TextSize::new(r.range.start as u32),
                                    TextSize::new(r.range.end as u32),
                                ),
                            )
                        })
                    })
                    .collect()
            } else if path.extension().is_some_and(|e| e == "twig") && p.symfony {
                let tokens = rustphp_syntax::twig::tokenize(text);
                rustphp_syntax::twig::template_references(text, &tokens)
                    .into_iter()
                    .filter_map(|r| {
                        p.twig_loader?
                            .resolve(&r.name, p.templates)
                            .map(|(target, _)| {
                                (
                                    target.clone(),
                                    TextRange::new(
                                        TextSize::new(r.range.start as u32),
                                        TextSize::new(r.range.end as u32),
                                    ),
                                )
                            })
                    })
                    .collect()
            } else {
                vec![]
            };
        for (target, range) in refs {
            graph.add(Edge {
                left: Location {
                    path: path.clone(),
                    range,
                },
                scope: TextRange::new(0.into(), TextSize::new(text.len() as u32)),
                right: Location {
                    path: target,
                    range: TextRange::empty(0.into()),
                },
                evidence: Location {
                    path: path.clone(),
                    range,
                },
                left_kind: Kind::Template,
                right_kind: Kind::Template,
            })
        }
    }
}
#[path = "related_storage.rs"]
mod storage;
/// Build one immutable source graph. Positive links carry original host ranges;
/// dynamic names, unknown receivers and unresolved loaders contribute no edge.
pub fn collect(p: &Project<'_>) -> Graph {
    let mut graph = Graph::default();
    if p.php_files.len() > 2048 || p.templates.len() > 1024 {
        graph.partial = true;
        return graph;
    }
    if p.symfony {
        let roots = vec![p.root.join("templates")];
        let twig = TwigProject {
            db: p.db,
            php_files: p.php_files,
            templates: p.templates,
            roots: &roots,
            loader: p.twig_loader,
            cancellation: p.cancellation,
        };
        for site in twig::render_sites(&twig) {
            graph.add(Edge {
                left: site.caller.clone(),
                scope: site.scope,
                right: Location {
                    path: site.template,
                    range: TextRange::empty(0.into()),
                },
                evidence: Location {
                    path: site.caller.path,
                    range: site.evidence,
                },
                left_kind: Kind::Render,
                right_kind: Kind::View,
            });
        }
    }
    if p.laravel {
        for path in p.php_files {
            if p.cancellation.is_some_and(|c| c.is_cancelled()) {
                return Graph::default();
            }
            if let Some(parse) = p.db.parse(path) {
                laravel_render(p, &mut graph, path, &parse.syntax_node())
            }
        }
    }
    template_links(p, &mut graph);
    storage::append(p, &mut graph);
    graph
}
#[cfg(test)]
#[path = "related_tests.rs"]
mod tests;

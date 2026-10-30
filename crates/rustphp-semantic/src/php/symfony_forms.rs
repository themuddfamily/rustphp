//! Source-only Symfony form options. Reads indexed declarations/overlays and
//! never instantiates a form, OptionsResolver, service container or extension.
use super::{db::PhpDb, model::Location, names::NameContext, query::type_at, types::PhpType};
use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::ast::{self, PhpAstNode};
use rustphp_syntax::php::query::significant_token_at;
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
const TYPE: &str = "Symfony\\Component\\Form\\FormTypeInterface";
const ABSTRACT: &str = "Symfony\\Component\\Form\\AbstractType";
const EXTENSION: &str = "Symfony\\Component\\Form\\FormTypeExtensionInterface";
const RESOLVER: &str = "Symfony\\Component\\OptionsResolver\\OptionsResolver";
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormOption {
    pub name: String,
    pub location: Location,
    pub owner: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormContext {
    pub range: TextRange,
    pub prefix: String,
    pub name: String,
    pub quote: char,
    pub type_class: String,
}
fn kind(n: &PhpSyntaxNode) -> Option<N> {
    n.kind().node()
}
fn is_type(db: &PhpDb, class: &str) -> bool {
    [TYPE, ABSTRACT]
        .iter()
        .any(|base| class.eq_ignore_ascii_case(base) || db.is_subclass(class, base))
}
fn literal(n: &PhpSyntaxNode) -> Option<String> {
    let text = n.text().to_string();
    let (value, _) = super::doctrine::dql::literal(text.trim())?;
    Some(value)
}
fn parts(call: &PhpSyntaxNode) -> Option<(String, PhpSyntaxNode, Vec<PhpSyntaxNode>)> {
    let receiver = call.children().next()?;
    let name = call
        .children()
        .find(|n| kind(n) == Some(N::Identifier))?
        .text()
        .to_string();
    let args = call
        .children()
        .find(|n| kind(n) == Some(N::ArgList))?
        .children()
        .filter(|n| kind(n) == Some(N::Arg))
        .filter_map(|n| {
            ast::Arg::cast(n)
                .and_then(|a| a.value())
                .map(|e| e.syntax().clone())
        })
        .collect();
    Some((name.trim().to_ascii_lowercase(), receiver, args))
}
fn class_expr(root: &PhpSyntaxNode, n: &PhpSyntaxNode) -> Option<String> {
    if let Some(raw) = literal(n) {
        return Some(raw.trim_start_matches('\\').into());
    }
    let raw = n.text().to_string();
    let raw = raw.trim().strip_suffix("::class")?.trim();
    if raw.is_empty()
        || !raw
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '\\'))
    {
        return None;
    }
    Some(NameContext::at(root, n.text_range().start()).resolve_class_name(raw))
}
struct Method {
    node: PhpSyntaxNode,
    path: std::path::PathBuf,
    owner: String,
    param: Option<String>,
}
fn method(db: &PhpDb, class: &str, name: &str) -> Option<Method> {
    for (c, _) in db.hierarchy(&PhpType::named(class)) {
        let Some(m) = c.methods.iter().find(|m| m.name.eq_ignore_ascii_case(name)) else {
            continue;
        };
        let parse = db.parse(&m.location.path)?;
        let root = parse.syntax_node();
        let node = root
            .descendants()
            .filter(|n| {
                kind(n) == Some(N::MethodDecl)
                    && n.text_range().start() <= m.location.range.start()
                    && m.location.range.end() <= n.text_range().end()
            })
            .min_by_key(|n| n.text_range().len())?;
        if usize::from(node.text_range().len()) > 128 * 1024 {
            return None;
        }
        let param = m
            .params
            .first()
            .filter(|p| {
                p.ty.class_names()
                    .iter()
                    .any(|c| c.eq_ignore_ascii_case(RESOLVER) || db.is_subclass(c, RESOLVER))
            })
            .map(|p| format!("${}", p.name.trim_start_matches('$')));
        return Some(Method {
            node,
            path: m.location.path.clone(),
            owner: c.fqn.clone(),
            param,
        });
    }
    None
}
fn owned(n: &PhpSyntaxNode, method: &PhpSyntaxNode) -> bool {
    n.ancestors()
        .skip(1)
        .find(|n| {
            matches!(
                kind(n),
                Some(N::MethodDecl | N::Closure | N::ArrowFunction | N::FunctionDecl)
            )
        })
        .is_some_and(|n| n == *method)
}
fn returns(db: &PhpDb, class: &str, name: &str) -> Option<Vec<String>> {
    let m = method(db, class, name)?;
    let root = db.parse(&m.path)?.syntax_node();
    let mut values = Vec::new();
    for ret in m
        .node
        .descendants()
        .filter(|n| matches!(kind(n), Some(N::ReturnStmt | N::YieldExpr)) && owned(n, &m.node))
    {
        let expr = ret.children().next()?;
        if kind(&ret) == Some(N::YieldExpr) && !name.eq_ignore_ascii_case("getExtendedTypes") {
            return None;
        }
        if kind(&expr) == Some(N::ArrayExpr) {
            if !name.eq_ignore_ascii_case("getExtendedTypes") {
                return None;
            }
            for item in expr.children().filter(|n| kind(n) == Some(N::ArrayItem)) {
                let value = ast::ArrayItem::cast(item)?.value()?;
                values.push(class_expr(&root, value.syntax())?);
            }
        } else {
            values.push(class_expr(&root, &expr)?);
        }
    }
    (!values.is_empty() && values.len() <= 128).then_some(values)
}
/// Class names are canonical; legacy aliases are accepted only when a unique
/// indexed form type actually returns that string from getName().
fn resolve_type(db: &PhpDb, name: &str) -> Option<String> {
    if is_type(db, name) {
        return db.declared_class(name).map(|c| c.fqn.clone());
    }
    let mut matches = BTreeSet::new();
    for s in db.source().symbols("", 2048) {
        if is_type(db, &s.fqn)
            && returns(db, &s.fqn, "getName")
                .is_some_and(|names| names.len() == 1 && names[0] == name)
        {
            matches.insert(s.fqn);
        }
    }
    (matches.len() == 1)
        .then(|| matches.into_iter().next())
        .flatten()
}
fn receiver_is(db: &PhpDb, path: &Path, n: &PhpSyntaxNode, bases: &[&str]) -> bool {
    if n.text_range().is_empty() {
        return false;
    }
    let end = n.text_range().end() - TextSize::new(1);
    let Some(ty) = type_at(db, path, end) else {
        return false;
    };
    let classes = ty.class_names();
    !classes.is_empty()
        && classes.iter().all(|c| {
            bases
                .iter()
                .any(|b| c.eq_ignore_ascii_case(b) || db.is_subclass(c, b))
        })
}
/// Typed builder/factory/controller calls, only direct keys of the options
/// argument. Values and nested option arrays are deliberately excluded.
pub fn context(db: &PhpDb, path: &Path, offset: usize) -> Option<FormContext> {
    let parse = db.parse(path)?;
    let root = parse.syntax_node();
    let token = significant_token_at(&root, TextSize::new(offset.try_into().ok()?))?;
    if token.kind() != T::ConstantEncapsedString {
        return None;
    }
    let start = usize::from(token.text_range().start()) + 1;
    let end = usize::from(token.text_range().end()).checked_sub(1)?;
    if offset < start || offset > end {
        return None;
    }
    let raw = token.text().to_string();
    let (decoded, map) = super::doctrine::dql::literal(&raw)?;
    let caret = map
        .iter()
        .position(|n| *n == offset - usize::from(token.text_range().start()))?;
    let literal_node = token.parent()?;
    let item = literal_node.parent()?;
    if kind(&item) != Some(N::ArrayItem) || item.children().next() != Some(literal_node) {
        return None;
    }
    let array = item.parent()?;
    if kind(&array) != Some(N::ArrayExpr) {
        return None;
    }
    let arg = array.parent()?;
    if kind(&arg) != Some(N::Arg) {
        return None;
    }
    let list = arg.parent()?;
    let args: Vec<_> = list
        .children()
        .filter(|n| kind(n) == Some(N::Arg))
        .collect();
    let index = args.iter().position(|n| *n == arg)?;
    let call = list.parent()?;
    if !matches!(kind(&call), Some(N::MethodCall | N::NullsafeMethodCall)) {
        return None;
    }
    let (name, receiver, _) = parts(&call)?;
    let (type_index, option_index, allowed) = match name.as_str() {
        "add" => (
            1,
            2,
            receiver_is(
                db,
                path,
                &receiver,
                &[
                    "Symfony\\Component\\Form\\FormBuilderInterface",
                    "Symfony\\Component\\Form\\FormInterface",
                ],
            ),
        ),
        "create" | "createbuilder" => (
            0,
            2,
            receiver_is(
                db,
                path,
                &receiver,
                &["Symfony\\Component\\Form\\FormFactoryInterface"],
            ),
        ),
        "createnamed" | "createnamedbuilder" => (
            1,
            3,
            receiver_is(
                db,
                path,
                &receiver,
                &["Symfony\\Component\\Form\\FormFactoryInterface"],
            ),
        ),
        "createformbuilder" => (
            usize::MAX,
            1,
            receiver_is(
                db,
                path,
                &receiver,
                &["Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController"],
            ),
        ),
        "createform" => (
            0,
            2,
            receiver_is(
                db,
                path,
                &receiver,
                &["Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController"],
            ),
        ),
        _ => return None,
    };
    if !allowed {
        return None;
    }
    let bound: Vec<_> = args
        .iter()
        .map(|n| ast::Arg::cast(n.clone()))
        .collect::<Option<Vec<_>>>()?;
    if bound.iter().any(|a| a.is_spread()) {
        return None;
    }
    let option_arg = &bound[index];
    let option_named = option_arg.name().map(|n| n.name());
    if option_named.as_deref().is_some_and(|n| n != "options")
        || option_named.is_none() && index != option_index
    {
        return None;
    }
    let named_types: Vec<_> = bound
        .iter()
        .filter(|a| a.name().is_some_and(|n| n.name() == "type"))
        .collect();
    let name = if name == "createformbuilder" {
        "Symfony\\Component\\Form\\Extension\\Core\\Type\\FormType".to_string()
    } else if named_types.len() == 1 {
        class_expr(&root, named_types[0].value()?.syntax())?
    } else if named_types.is_empty() {
        if let Some(arg) = bound.get(type_index).filter(|a| a.name().is_none()) {
            class_expr(&root, arg.value()?.syntax())?
        } else if matches!(
            name.as_str(),
            "create" | "createbuilder" | "createnamed" | "createnamedbuilder"
        ) {
            "Symfony\\Component\\Form\\Extension\\Core\\Type\\FormType".to_string()
        } else {
            return None;
        }
    } else {
        return None;
    };
    let type_class = resolve_type(db, &name)?;
    Some(FormContext {
        range: TextRange::new(TextSize::new(start as u32), TextSize::new(offset as u32)),
        prefix: decoded[..caret].into(),
        name: decoded,
        quote: raw.chars().next()?,
        type_class,
    })
}
fn option_node(n: &PhpSyntaxNode, m: &Method) -> Option<FormOption> {
    let name = literal(n)?;
    if name.is_empty() || name.len() > 256 {
        return None;
    }
    Some(FormOption {
        name,
        location: Location {
            path: m.path.clone(),
            range: n.text_range(),
        },
        owner: m.owner.clone(),
    })
}
fn resolver_base(n: &PhpSyntaxNode, param: &str) -> bool {
    let mut node = n.clone();
    for _ in 0..64 {
        if kind(&node) == Some(N::Variable) {
            return node.text().to_string().trim() == param;
        }
        if kind(&node) != Some(N::MethodCall)
            || !parts(&node).is_some_and(|(name, _, _)| {
                matches!(
                    name.as_str(),
                    "setdefault"
                        | "setdefaults"
                        | "setdefined"
                        | "setrequired"
                        | "remove"
                        | "setallowedtypes"
                        | "setallowedvalues"
                        | "setnormalizer"
                        | "addnormalizer"
                )
            })
        {
            return false;
        }
        let Some(receiver) = node.children().next() else {
            return false;
        };
        node = receiver;
    }
    false
}

fn declarations(
    db: &PhpDb,
    class: &str,
    out: &mut BTreeMap<String, FormOption>,
    seen: &mut BTreeSet<String>,
    depth: usize,
) {
    if depth > 24
        || seen.len() > 128
        || out.len() > 1024
        || !seen.insert(class.to_ascii_lowercase())
    {
        return;
    }
    let Some(m) = method(db, class, "configureOptions") else {
        return;
    };
    let Some(param) = m.param.as_deref() else {
        return;
    };
    if m.node.descendants().any(|n| {
        kind(&n) == Some(N::AssignExpr)
            && owned(&n, &m.node)
            && n.children()
                .next()
                .is_some_and(|v| v.text().to_string().trim() == param)
    }) {
        return;
    }
    let mut calls: Vec<_> = m
        .node
        .descendants()
        .filter(|n| matches!(kind(n), Some(N::MethodCall | N::StaticCall)) && owned(n, &m.node))
        .collect();
    calls.sort_by_key(|n| (n.text_range().end(), n.text_range().len()));
    for call in calls {
        let Some((name, receiver, args)) = parts(&call) else {
            continue;
        };
        if kind(&call) == Some(N::StaticCall) {
            if name == "configureoptions"
                && receiver
                    .text()
                    .to_string()
                    .trim()
                    .eq_ignore_ascii_case("parent")
                && args
                    .first()
                    .is_some_and(|n| n.text().to_string().trim() == param)
            {
                if let Some(parent) = db.declared_class(&m.owner).and_then(|c| c.parent.clone()) {
                    declarations(db, &parent, out, seen, depth + 1);
                }
            }
            continue;
        }
        if !resolver_base(&receiver, param) {
            continue;
        }
        let Some(first) = args.first() else { continue };
        let mut nodes = Vec::new();
        match name.as_str() {
            "setdefault" | "define" => nodes.push(first.clone()),
            "setdefaults" => {
                if kind(first) == Some(N::ArrayExpr) {
                    for item in first.children().filter(|n| kind(n) == Some(N::ArrayItem)) {
                        if let Some(key) = ast::ArrayItem::cast(item).and_then(|item| item.key()) {
                            nodes.push(key.syntax().clone());
                        }
                    }
                }
            }
            "setdefined" | "setrequired" | "remove" => {
                if kind(first) == Some(N::ArrayExpr) {
                    nodes.extend(
                        first
                            .children()
                            .filter(|n| kind(n) == Some(N::ArrayItem))
                            .filter_map(|n| n.children().next()),
                    );
                } else {
                    nodes.push(first.clone());
                }
            }
            _ => continue,
        }
        for n in nodes {
            if let Some(option) = option_node(&n, &m) {
                if name == "remove" {
                    out.remove(&option.name);
                } else {
                    out.insert(option.name.clone(), option);
                }
            }
        }
    }
}
/// Native option declarations, closest type overrides inherited declarations.
/// Extension discovery requires an indexed static registration provider; merely
/// having a class in vendor is not evidence that its extension is active.
pub fn options(db: &PhpDb, type_class: &str) -> Vec<FormOption> {
    if !is_type(db, type_class) {
        return Vec::new();
    }
    let mut chain = Vec::new();
    let mut seen = BTreeSet::new();
    let mut current = Some(type_class.to_string());
    while let Some(class) = current {
        if chain.len() >= 24 || !seen.insert(class.to_ascii_lowercase()) {
            break;
        }
        chain.push(class.clone());
        current = returns(db, &class, "getParent")
            .filter(|r| r.len() == 1)
            .and_then(|r| resolve_type(db, &r[0]));
    }
    let extensions = registered_extensions(db);
    let mut out = BTreeMap::new();
    for class in chain.into_iter().rev() {
        declarations(db, &class, &mut out, &mut BTreeSet::new(), 0);
        for extension in &extensions {
            let targets = returns(db, extension, "getExtendedTypes")
                .or_else(|| returns(db, extension, "getExtendedType"));
            if targets.is_some_and(|types| types.iter().any(|t| t.eq_ignore_ascii_case(&class))) {
                declarations(db, extension, &mut out, &mut BTreeSet::new(), 0);
            }
        }
    }
    out.into_values().take(1024).collect()
}

fn new_class(root: &PhpSyntaxNode, node: &PhpSyntaxNode) -> Option<String> {
    if kind(node) != Some(N::NewExpr) {
        return None;
    }
    let name = node.children().find(|n| kind(n) == Some(N::Name))?;
    Some(
        NameContext::at(root, name.text_range().start())
            .resolve_class_name(name.text().to_string().trim()),
    )
}
fn registered_extensions(db: &PhpDb) -> BTreeSet<String> {
    let mut extensions = BTreeSet::new();
    let mut providers = BTreeSet::new();
    // Core is the standard Forms factory provider. Other providers/extensions
    // require an actual typed factory-builder registration in indexed source.
    let core = "Symfony\\Component\\Form\\Extension\\Core\\CoreExtension";
    if db.declared_class(core).is_some() {
        providers.insert(core.to_string());
    }
    let mut files = BTreeSet::new();
    for symbol in db.source().symbols("", 2048) {
        for path in db
            .source()
            .class_files(&symbol.fqn)
            .into_iter()
            .chain(db.source().function_files(&symbol.fqn))
        {
            if files.len() < 128 {
                files.insert(path);
            }
        }
    }
    for path in files {
        let Some(text) = db.text(&path).filter(|t| t.len() <= 256 * 1024) else {
            continue;
        };
        if !text.contains("addTypeExtension") && !text.contains("addExtension") {
            continue;
        }
        let Some(parse) = db.parse(&path) else {
            continue;
        };
        let root = parse.syntax_node();
        for call in root
            .descendants()
            .filter(|n| kind(n) == Some(N::MethodCall))
            .take(4096)
        {
            let Some((name, receiver, args)) = parts(&call) else {
                continue;
            };
            let provider = matches!(name.as_str(), "addextension" | "addextensions");
            if !provider && !matches!(name.as_str(), "addtypeextension" | "addtypeextensions") {
                continue;
            }
            if !receiver_is(
                db,
                &path,
                &receiver,
                &["Symfony\\Component\\Form\\FormFactoryBuilderInterface"],
            ) {
                continue;
            }
            let Some(first) = args.first() else { continue };
            let nodes = if kind(first) == Some(N::ArrayExpr) {
                first
                    .children()
                    .filter(|n| kind(n) == Some(N::ArrayItem))
                    .filter_map(|n| {
                        ast::ArrayItem::cast(n)
                            .and_then(|a| a.value())
                            .map(|e| e.syntax().clone())
                    })
                    .collect()
            } else {
                vec![first.clone()]
            };
            for node in nodes {
                if let Some(class) = new_class(&root, &node) {
                    if provider
                        && db
                            .is_subclass(&class, "Symfony\\Component\\Form\\FormExtensionInterface")
                    {
                        providers.insert(class);
                    } else if !provider && db.is_subclass(&class, EXTENSION) {
                        extensions.insert(class);
                    }
                }
            }
        }
    }
    for provider in providers {
        for name in ["getTypeExtensions", "loadTypeExtensions"] {
            let Some(m) = method(db, &provider, name) else {
                continue;
            };
            let Some(parse) = db.parse(&m.path) else {
                continue;
            };
            let root = parse.syntax_node();
            for n in m
                .node
                .descendants()
                .filter(|n| kind(n) == Some(N::NewExpr) && owned(n, &m.node))
                .take(256)
            {
                if let Some(class) = new_class(&root, &n) {
                    if db.is_subclass(&class, EXTENSION) {
                        extensions.insert(class);
                    }
                }
            }
        }
    }
    extensions
}

#[cfg(test)]
mod tests {
    use super::super::db::MemorySource;
    use super::*;
    use std::sync::Arc;
    fn fixture() -> (PhpDb, Arc<MemorySource>) {
        let s = Arc::new(MemorySource::new());
        s.insert("/vendor/Form.php",r#"<?php namespace Symfony\Component\Form;
interface FormTypeInterface {} interface FormTypeExtensionInterface {} interface FormExtensionInterface {}
interface FormBuilderInterface {} interface FormFactoryInterface {} interface FormFactoryBuilderInterface {}
abstract class AbstractType implements FormTypeInterface {
public function getParent(): ?string { return \Symfony\Component\Form\Extension\Core\Type\FormType::class; }
public function configureOptions(\Symfony\Component\OptionsResolver\OptionsResolver $resolver): void {}
}
abstract class AbstractTypeExtension implements FormTypeExtensionInterface {}
"#);
        s.insert(
            "/vendor/Resolver.php",
            r"<?php namespace Symfony\Component\OptionsResolver; class OptionsResolver {}",
        );
        s.insert("/vendor/Core.php",r#"<?php namespace Symfony\Component\Form\Extension\Core\Type;
class FormType extends \Symfony\Component\Form\AbstractType {
public function getParent(): ?string { return null; }
public function configureOptions(\Symfony\Component\OptionsResolver\OptionsResolver $resolver): void {
$resolver->setDefaults(['label'=>null,'disabled'=>false]);
}
}"#);
        s.insert("/src/Types.php",r#"<?php namespace App\Form;
use Symfony\Component\Form\AbstractType;
use Symfony\Component\OptionsResolver\OptionsResolver;
class BaseType extends AbstractType {
public function configureOptions(OptionsResolver $r): void {$r->setDefault('base',1); $r->setDefined('gone');}
}
class FancyType extends BaseType {
public function getName(): string {return 'fancy';}
public function configureOptions(OptionsResolver $r): void {
parent::configureOptions($r);
$r->setDefaults(['custom'=>42,'label'=>'overridden']);
$r->setDefined(['extra','chain'])->remove('gone')->remove('chain');
$r->setRequired('required');
$other->setDefault('unrelated',true);
$fn=function(OptionsResolver $r){$r->setDefault('closure_only',true);};
$r->setDefault($dynamic,true);
}
}
class EmptyType implements \Symfony\Component\Form\FormTypeInterface {}
class NoParentCall extends BaseType {
public function configureOptions(OptionsResolver $r): void {$r->setDefault('only_own',true);}
}
class Extra extends \Symfony\Component\Form\AbstractTypeExtension {
public static function getExtendedTypes(): iterable { return [FancyType::class]; }
public function configureOptions(OptionsResolver $r): void { $r->setDefined('extension_option'); }
}
class Unregistered extends \Symfony\Component\Form\AbstractTypeExtension {
public static function getExtendedTypes(): iterable {return [FancyType::class];}
public function configureOptions(OptionsResolver $r): void {$r->setDefault('inactive_extension',true);}
}
class Setup { public function configure(\Symfony\Component\Form\FormFactoryBuilderInterface $b) { $b->addTypeExtension(new Extra); } }
"#);
        (PhpDb::new(s.clone()), s)
    }
    #[test]
    fn actual_type_inherited_resolver_options_and_registered_extensions() {
        let (db, _) = fixture();
        let options = options(&db, r"App\Form\FancyType");
        let names: Vec<_> = options.iter().map(|o| o.name.as_str()).collect();
        for name in [
            "label",
            "disabled",
            "base",
            "custom",
            "extra",
            "required",
            "extension_option",
        ] {
            assert!(names.contains(&name), "{names:?}");
        }
        for name in [
            "gone",
            "chain",
            "unrelated",
            "closure_only",
            "inactive_extension",
        ] {
            assert!(!names.contains(&name), "{names:?}");
        }
        let label = options.iter().find(|o| o.name == "label").unwrap();
        assert_eq!(label.owner, r"App\Form\FancyType");
        assert_eq!(
            &db.text(&label.location.path).unwrap()[label.location.range],
            "'label'"
        );
        assert!(super::options(&db, r"App\Form\EmptyType").is_empty());
        let own = super::options(&db, r"App\Form\NoParentCall");
        assert!(own.iter().any(|o| o.name == "only_own"));
        assert!(!own.iter().any(|o| o.name == "base"));
        assert_eq!(
            resolve_type(&db, "fancy"),
            Some(r"App\Form\FancyType".into())
        );
        assert!(resolve_type(&db, "text").is_none());
    }
    #[test]
    fn typed_call_contexts_named_arguments_and_non_key_rejection() {
        let (db, _) = fixture();
        let path = Path::new("/src/Use.php");
        let src = r#"<?php use App\Form\FancyType;
function build(\Symfony\Component\Form\FormBuilderInterface $b, \Symfony\Component\Form\FormFactoryInterface $f) {
$b->add('x',FancyType::class,['cus'=>1]);
$f->createNamed('x',FancyType::class,null,['ext'=>1]);
$f->create(options:['req'=>true], type: FancyType::class);
$b->add('x','fancy',['bas'=>true]);
$b->add('x',FancyType::class,['nested'=>['cus'=>1]]);
$b->add('x',FancyType::class,['label'=>'cus']);
$other->add('x',FancyType::class,['cus'=>1]);
}"#;
        db.set_overlay(path, src);
        for needle in ["['cus", "['ext", "['req", "['bas"] {
            let at = src.find(needle).unwrap() + needle.len();
            let c = context(&db, path, at).unwrap();
            assert_eq!(c.type_class, r"App\Form\FancyType");
            assert_eq!(&src[c.range], c.prefix);
        }
        let nested = src.find("'nested'=>['cus").unwrap() + "'nested'=>['cus".len();
        assert!(context(&db, path, nested).is_none());
        let value = src.find("'label'=>'cus").unwrap() + "'label'=>'cus".len();
        assert!(context(&db, path, value).is_none());
        let unknown = src.rfind("['cus").unwrap() + "['cus".len();
        assert!(context(&db, path, unknown).is_none());
    }
    #[test]
    fn unsaved_changes_cycles_and_reassigned_resolver_fail_conservatively() {
        let (db, source) = fixture();
        source.insert("/src/Cycles.php",r"<?php namespace App\Form;
class Loop extends \Symfony\Component\Form\AbstractType {
public function getParent(): string {return Loop::class;}
public function configureOptions(\Symfony\Component\OptionsResolver\OptionsResolver $r):void {$r->setDefault('live',true);}}
class Reassigned extends \Symfony\Component\Form\AbstractType {
public function configureOptions(\Symfony\Component\OptionsResolver\OptionsResolver $r):void {$r=$other; $r->setDefault('wrong',true);}}");
        assert!(super::options(&db, r"App\Form\Loop")
            .iter()
            .any(|o| o.name == "live"));
        assert!(!super::options(&db, r"App\Form\Reassigned")
            .iter()
            .any(|o| o.name == "wrong"));
        let path = Path::new("/src/Types.php");
        let before = super::options(&db, r"App\Form\FancyType");
        assert!(before.iter().any(|o| o.name == "custom"));
        let changed = db.text(path).unwrap().replace("'custom'", "'changed'");
        db.set_overlay(path, &changed);
        let after = super::options(&db, r"App\Form\FancyType");
        assert!(!after.iter().any(|o| o.name == "custom"));
        assert!(after.iter().any(|o| o.name == "changed"));
    }
}

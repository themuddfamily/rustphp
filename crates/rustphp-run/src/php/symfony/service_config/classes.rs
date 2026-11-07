//! Native CST metadata for constructor/Required injection and DI attributes.
use super::*;
use route_config::php::{self as expressions, Expr, E};
use rustphp_syntax::php::{
    self,
    ast::{self, ClassLike, Member, Modifier, PhpAstNode},
};
pub(in crate::php::symfony) fn resolve(
    name: &str,
    namespace: &str,
    aliases: &BTreeMap<String, String>,
) -> String {
    if let Some(tail) = name.strip_prefix("namespace\\") {
        return if namespace.is_empty() {
            tail.into()
        } else {
            format!("{namespace}\\{tail}")
        };
    }
    if name.starts_with('\\') {
        return name.trim_start_matches('\\').into();
    }
    let (head, tail) = name.split_once('\\').unwrap_or((name, ""));
    if let Some(full) = aliases.get(head).or_else(|| {
        aliases
            .iter()
            .find(|(alias, _)| alias.eq_ignore_ascii_case(head))
            .map(|(_, v)| v)
    }) {
        if tail.is_empty() {
            full.clone()
        } else {
            format!("{full}\\{tail}")
        }
    } else if namespace.is_empty() {
        name.into()
    } else {
        format!("{namespace}\\{name}")
    }
}
pub(in crate::php::symfony) fn function_name(
    raw: &str,
    namespace: &str,
    aliases: &BTreeMap<String, String>,
) -> Option<String> {
    let full = if raw.contains('\\') {
        resolve(raw, namespace, aliases)
    } else if let Some(full) = aliases.get(&format!("function {raw}")) {
        full.clone()
    } else if namespace == "Symfony\\Component\\DependencyInjection\\Loader\\Configurator" {
        format!("{namespace}\\{raw}")
    } else {
        return None;
    };
    full.strip_prefix("Symfony\\Component\\DependencyInjection\\Loader\\Configurator\\")
        .map(str::to_string)
}
pub(super) fn data(
    expr: &Expr,
    path: &Path,
    namespace: &str,
    aliases: &BTreeMap<String, String>,
) -> ConfigValue {
    match &expr.kind {
        E::Literal(route_config::Value::String(s)) => literal(s),
        E::Literal(route_config::Value::Bool(b)) => ConfigValue::Literal(b.to_string()),
        E::Name(name) => match name.as_str() {
            "null" => ConfigValue::Null,
            "__DIR__" => ConfigValue::Literal(
                path.parent()
                    .unwrap_or(Path::new(""))
                    .to_string_lossy()
                    .into(),
            ),
            "__FILE__" => ConfigValue::Literal(path.to_string_lossy().into()),
            _ if name.parse::<f64>().is_ok() => ConfigValue::Literal(name.clone()),
            _ => ConfigValue::Unknown,
        },
        E::Array(pairs) => ConfigValue::Array(
            pairs
                .iter()
                .map(|(k, v)| {
                    (
                        k.as_ref().and_then(|k| {
                            data(k, path, namespace, aliases)
                                .string()
                                .map(str::to_string)
                        }),
                        data(v, path, namespace, aliases),
                    )
                })
                .collect(),
        ),
        E::Static(name, member, _) if member == "class" => {
            ConfigValue::Literal(resolve(name, namespace, aliases))
        }
        E::Concat(a, b) => match (
            data(a, path, namespace, aliases),
            data(b, path, namespace, aliases),
        ) {
            (ConfigValue::Literal(a), ConfigValue::Literal(b)) => ConfigValue::Literal(a + &b),
            _ => ConfigValue::Unknown,
        },
        E::Call(callee, args) => {
            let name = if let E::Name(raw) = &callee.kind {
                let Some(name) = function_name(raw, namespace, aliases) else {
                    return ConfigValue::Unknown;
                };
                name
            } else {
                return ConfigValue::Unknown;
            };
            let first = args
                .first()
                .map(|(_, v)| data(v, path, namespace, aliases))
                .unwrap_or_default();
            match name.as_str() {
                "service" | "ref" => first
                    .string()
                    .map(|id| ConfigValue::Reference {
                        id: id.into(),
                        optional: false,
                    })
                    .unwrap_or_default(),
                "param" => first
                    .string()
                    .map(|id| ConfigValue::Parameter(id.into()))
                    .unwrap_or_default(),
                "env" => first
                    .string()
                    .map(|id| ConfigValue::Env(id.into()))
                    .unwrap_or_default(),
                "tagged_iterator" | "tagged_locator" => first
                    .string()
                    .map(|tag| ConfigValue::Tagged {
                        tag: tag.into(),
                        locator: name == "tagged_locator",
                    })
                    .unwrap_or_default(),
                _ => ConfigValue::Unknown,
            }
        }
        _ => ConfigValue::Unknown,
    }
}
fn attributes(
    groups: impl Iterator<Item = ast::AttributeGroup>,
    path: &Path,
    namespace: &str,
    aliases: &BTreeMap<String, String>,
) -> Vec<ConfigInvocation> {
    groups
        .flat_map(|g| g.attributes().collect::<Vec<_>>())
        .filter_map(|attribute| {
            let name = resolve(&attribute.name()?.text_name(), namespace, aliases);
            let args = attribute
                .args()
                .map(|args| {
                    let raw = args.syntax().text().to_string();
                    let expr = expressions::expression(&format!("__attribute{raw}"));
                    if let E::Call(_, args) = expr.kind {
                        args.iter()
                            .map(|(k, v)| (k.clone(), data(v, path, namespace, aliases)))
                            .collect()
                    } else {
                        Vec::new()
                    }
                })
                .unwrap_or_default();
            Some((name, args))
        })
        .collect()
}
fn arg<'a>(
    args: &'a [(Option<String>, ConfigValue)],
    index: usize,
    name: &str,
) -> Option<&'a ConfigValue> {
    args.iter()
        .find(|(k, _)| k.as_deref() == Some(name))
        .map(|(_, v)| v)
        .or_else(|| args.get(index).filter(|(k, _)| k.is_none()).map(|(_, v)| v))
}
fn types(raw: &str, namespace: &str, aliases: &BTreeMap<String, String>) -> Vec<Vec<String>> {
    raw.trim_start_matches('?')
        .split('|')
        .map(|branch| {
            branch
                .trim_matches(['(', ')'])
                .split('&')
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != "null")
                .map(|name| {
                    if matches!(
                        name.to_ascii_lowercase().as_str(),
                        "string"
                            | "int"
                            | "float"
                            | "bool"
                            | "array"
                            | "iterable"
                            | "callable"
                            | "mixed"
                            | "object"
                            | "false"
                            | "true"
                    ) {
                        name.to_ascii_lowercase()
                    } else {
                        resolve(name, namespace, aliases)
                    }
                })
                .collect()
        })
        .filter(|branch: &Vec<String>| !branch.is_empty())
        .collect()
}
fn point(
    path: &Path,
    source: &str,
    namespace: &str,
    aliases: &BTreeMap<String, String>,
    method: &str,
    param: ast::Param,
) -> Option<Point> {
    let name = param.name()?;
    let raw = param
        .ty()
        .map(|ty| ty.syntax().text().to_string())
        .unwrap_or_default();
    let optional = param.default().is_some()
        || raw.starts_with('?')
        || raw.split('|').any(|s| s.trim() == "null");
    let mut point = Point {
        method: method.into(),
        name,
        types: types(&raw, namespace, aliases),
        optional,
        variadic: param.is_variadic(),
        range: param
            .variable()
            .map(|token| {
                (
                    usize::from(token.text_range().start()),
                    usize::from(token.text_range().end()),
                )
            })
            .unwrap_or_default(),
        location: location(
            path,
            source[..usize::from(param.syntax().text_range().start())]
                .bytes()
                .filter(|b| *b == b'\n')
                .count()
                + 1,
        ),
        ..Default::default()
    };
    for (name, args) in attributes(param.attributes(), path, namespace, aliases) {
        match name.as_str() {
            "Symfony\\Component\\DependencyInjection\\Attribute\\Autowire" => {
                point.value = arg(&args, 0, "value")
                    .cloned()
                    .filter(|v| !matches!(v, ConfigValue::Null));
                if let Some(service) =
                    arg(&args, usize::MAX, "service").and_then(ConfigValue::string)
                {
                    point.value = Some(ConfigValue::Reference {
                        id: service.into(),
                        optional,
                    });
                }
                if let Some(parameter) =
                    arg(&args, usize::MAX, "param").and_then(ConfigValue::string)
                {
                    point.value = Some(ConfigValue::Parameter(parameter.into()));
                }
                if let Some(env) = arg(&args, usize::MAX, "env").and_then(ConfigValue::string) {
                    point.value = Some(ConfigValue::Env(env.into()));
                }
                if arg(&args, usize::MAX, "expression").is_some() {
                    point.value = Some(ConfigValue::Unknown);
                }
            }
            "Symfony\\Component\\DependencyInjection\\Attribute\\AutowireDecorated" => {
                point.value = Some(ConfigValue::Reference {
                    id: ".inner".into(),
                    optional: false,
                })
            }
            "Symfony\\Component\\DependencyInjection\\Attribute\\Target" => {
                point.target = arg(&args, 0, "name")
                    .and_then(ConfigValue::string)
                    .map(str::to_string)
            }
            "Symfony\\Component\\DependencyInjection\\Attribute\\AutowireIterator"
            | "Symfony\\Component\\DependencyInjection\\Attribute\\TaggedIterator"
            | "Symfony\\Component\\DependencyInjection\\Attribute\\AutowireLocator"
            | "Symfony\\Component\\DependencyInjection\\Attribute\\TaggedLocator" => {
                if let Some(tag) = arg(&args, 0, "tag").and_then(ConfigValue::string) {
                    point.value = Some(ConfigValue::Tagged {
                        tag: tag.into(),
                        locator: name.ends_with("Locator"),
                    });
                }
            }
            _ => {}
        }
    }
    Some(point)
}
pub(super) fn scan(files: &BTreeMap<PathBuf, String>) -> BTreeMap<String, Class> {
    let mut out = BTreeMap::new();
    for (path, source) in files {
        if path.extension().is_none_or(|ext| ext != "php") {
            continue;
        }
        let (namespace, aliases) = expressions::names(source);
        let parse = php::parse(source);
        let root = parse.syntax_node();
        for class in root.descendants().filter_map(ClassLike::cast) {
            let Some(name) = class.name() else {
                continue;
            };
            let name = if namespace.is_empty() {
                name.name()
            } else {
                format!("{namespace}\\{}", name.name())
            };
            let mut metadata = Class {
                name: name.clone(),
                parent: class
                    .extends()
                    .first()
                    .map(|name| resolve(&name.text_name(), &namespace, &aliases)),
                interfaces: class
                    .implements()
                    .iter()
                    .map(|name| resolve(&name.text_name(), &namespace, &aliases))
                    .collect(),
                abstract_: class.modifiers().is_some_and(|m| m.has(Modifier::Abstract)),
                interface: matches!(
                    class,
                    ClassLike::InterfaceDecl(_) | ClassLike::TraitDecl(_) | ClassLike::EnumDecl(_)
                ),
                location: location(
                    path,
                    source[..usize::from(class.syntax().text_range().start())]
                        .bytes()
                        .filter(|b| *b == b'\n')
                        .count()
                        + 1,
                ),
                ..Default::default()
            };
            for (name, args) in attributes(class.attributes(), path, &namespace, &aliases) {
                match name.as_str() {
                    "Symfony\\Component\\DependencyInjection\\Attribute\\Exclude" => {
                        metadata.excluded = true
                    }
                    "Symfony\\Component\\DependencyInjection\\Attribute\\AsDecorator" => {
                        if let Some(target) =
                            arg(&args, 0, "decorates").and_then(ConfigValue::string)
                        {
                            metadata.decoration = Some((
                                target.into(),
                                arg(&args, 1, "priority")
                                    .and_then(ConfigValue::string)
                                    .and_then(|s| s.parse().ok())
                                    .unwrap_or(0),
                            ));
                        }
                    }
                    "Symfony\\Component\\DependencyInjection\\Attribute\\When" => {
                        metadata.when.extend(
                            arg(&args, 0, "env")
                                .map(ConfigValue::list)
                                .unwrap_or_default(),
                        )
                    }
                    "Symfony\\Component\\DependencyInjection\\Attribute\\WhenNot" => {
                        metadata.when_not.extend(
                            arg(&args, 0, "env")
                                .map(ConfigValue::list)
                                .unwrap_or_default(),
                        )
                    }
                    "Symfony\\Component\\DependencyInjection\\Attribute\\AsAlias" => {
                        metadata.aliases.push((
                            arg(&args, 0, "id")
                                .and_then(ConfigValue::string)
                                .map(str::to_string),
                            arg(&args, 1, "public")
                                .and_then(ConfigValue::boolean)
                                .unwrap_or(false),
                            arg(&args, usize::MAX, "when")
                                .map(ConfigValue::list)
                                .unwrap_or_default(),
                            arg(&args, usize::MAX, "target")
                                .and_then(ConfigValue::string)
                                .map(str::to_string),
                        ))
                    }
                    "Symfony\\Component\\DependencyInjection\\Attribute\\AutoconfigureTag" => {
                        if let Some(tag) = arg(&args, 0, "name").and_then(ConfigValue::string) {
                            metadata.tags.push(tag.into());
                        }
                    }
                    "Symfony\\Component\\DependencyInjection\\Attribute\\Autoconfigure" => {
                        if let Some(tags) = arg(&args, usize::MAX, "tags") {
                            metadata.tags.extend(tags.list());
                        }
                    }
                    _ => {
                        if let Some(tag) = autoconfigured_tag(&name) {
                            metadata.tags.push(tag.into());
                        }
                    }
                }
            }
            for member in class.members() {
                if let Member::PropertyDecl(property) = &member {
                    let public = property
                        .modifiers()
                        .is_some_and(|m| m.has(Modifier::Public))
                        || property
                            .syntax()
                            .text()
                            .to_string()
                            .trim_start()
                            .starts_with("var ");
                    let static_ = property
                        .modifiers()
                        .is_some_and(|m| m.has(Modifier::Static));
                    if public && !static_ {
                        let required = attributes(
                            property
                                .syntax()
                                .children()
                                .filter_map(ast::AttributeGroup::cast),
                            path,
                            &namespace,
                            &aliases,
                        )
                        .iter()
                        .any(|(name, _)| {
                            name == "Symfony\\Contracts\\Service\\Attribute\\Required"
                        });
                        let raw = property
                            .ty()
                            .map(|ty| ty.syntax().text().to_string())
                            .unwrap_or_default();
                        for item in property.items() {
                            if let Some(name) = item.name() {
                                let token = item
                                    .syntax()
                                    .descendants_with_tokens()
                                    .filter_map(|e| e.into_token())
                                    .find(|t| {
                                        t.kind().token() == Some(php::PhpTokenKind::Variable)
                                    });
                                if let Some(token) = token {
                                    let range = (
                                        usize::from(token.text_range().start()),
                                        usize::from(token.text_range().end()),
                                    );
                                    metadata.methods.push(format!("${name}"));
                                    metadata.points.push(Point {
                                        method: format!("${name}"),
                                        name,
                                        types: types(&raw, &namespace, &aliases),
                                        range,
                                        location: location(
                                            path,
                                            source[..range.0]
                                                .bytes()
                                                .filter(|b| *b == b'\n')
                                                .count()
                                                + 1,
                                        ),
                                        configured_only: !required,
                                        ..Default::default()
                                    });
                                }
                            }
                        }
                    }
                }
                if let Member::MethodDecl(method) = member {
                    let Some(name) = method.name().map(|n| n.name()) else {
                        continue;
                    };
                    metadata.methods.push(name.clone());
                    let function = ast::FunctionLike::MethodDecl(method.clone());
                    let method_attributes = attributes(
                        function
                            .syntax()
                            .children()
                            .filter_map(ast::AttributeGroup::cast),
                        path,
                        &namespace,
                        &aliases,
                    );
                    let required = method_attributes.iter().any(|(name, _)| {
                        name == "Symfony\\Contracts\\Service\\Attribute\\Required"
                    });
                    // Method-level `#[AsEventListener]`/`#[AsTwigFilter]`… tag the class.
                    for (attribute, _) in &method_attributes {
                        if let Some(tag) = autoconfigured_tag(attribute) {
                            if !metadata.tags.iter().any(|t| t == tag) {
                                metadata.tags.push(tag.into());
                            }
                        }
                    }
                    if name == "__construct" || required {
                        metadata.points.extend(method.params().filter_map(|param| {
                            point(path, source, &namespace, &aliases, &name, param)
                        }));
                    }
                }
            }
            out.insert(name, metadata);
        }
    }
    out
}

/// The container tag that autoconfiguration adds for a standard Symfony
/// marker attribute (`AutoconfigureAttributePass` and the bundle extensions).
/// Only when the definition is autoconfigured; see `ContainerModel::finish`.
pub(crate) fn autoconfigured_tag(attribute: &str) -> Option<&'static str> {
    Some(match attribute {
        "Symfony\\Component\\EventDispatcher\\Attribute\\AsEventListener" => {
            "kernel.event_listener"
        }
        "Symfony\\Component\\Console\\Attribute\\AsCommand" => "console.command",
        "Symfony\\Component\\HttpKernel\\Attribute\\AsController" => "controller.service_arguments",
        "Symfony\\Component\\HttpKernel\\Attribute\\AsTargetedValueResolver" => {
            "controller.targeted_value_resolver"
        }
        "Symfony\\Component\\Messenger\\Attribute\\AsMessageHandler" => "messenger.message_handler",
        "Symfony\\Component\\Scheduler\\Attribute\\AsSchedule" => "scheduler.schedule_provider",
        "Symfony\\Component\\Scheduler\\Attribute\\AsCronTask"
        | "Symfony\\Component\\Scheduler\\Attribute\\AsPeriodicTask" => "scheduler.task",
        "Symfony\\Component\\RemoteEvent\\Attribute\\AsRemoteEventConsumer" => {
            "remote_event.consumer"
        }
        "Symfony\\Component\\Serializer\\Attribute\\AsSerializerNormalizer" => {
            "serializer.normalizer"
        }
        "Symfony\\Component\\Notifier\\Attribute\\AsNotifierChannel" => "notifier.channel",
        "Symfony\\Component\\HttpKernel\\Attribute\\AsPinnedValueResolver" => {
            "controller.targeted_value_resolver"
        }
        "Symfony\\Component\\Validator\\Attribute\\AsValidator" => "validator.constraint_validator",
        "Symfony\\Component\\Security\\Http\\Attribute\\AsVoter" => "security.voter",
        "Twig\\Attribute\\AsTwigFilter"
        | "Twig\\Attribute\\AsTwigFunction"
        | "Twig\\Attribute\\AsTwigTest" => "twig.attribute_extension",
        "Doctrine\\Bundle\\DoctrineBundle\\Attribute\\AsEntityListener" => {
            "doctrine.orm.entity_listener"
        }
        "Doctrine\\Bundle\\DoctrineBundle\\Attribute\\AsDoctrineListener" => {
            "doctrine.event_listener"
        }
        "Doctrine\\Bundle\\DoctrineBundle\\Attribute\\AsMiddleware" => "doctrine.middleware",
        _ => return None,
    })
}

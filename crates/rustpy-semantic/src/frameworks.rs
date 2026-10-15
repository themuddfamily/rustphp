//! Framework model facts from immutable Analysis files and resolved import bindings.
//! No project imports, interpreter processes or parallel source index.
use crate::{
    db::{Analysis, FileInfo},
    features::{CompletionItem, CompletionKind, Location},
    infer::Inferer,
    scope::BindingKind,
    types::{ClassRef, Type},
};
use rustpy_core::{TextRange, TextSize};
use rustpy_syntax::ast::{self, AstNode};
use std::sync::Arc;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Django,
    SqlAlchemy,
    Pydantic,
    Form,
    Admin,
}
#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub range: TextRange,
    pub scalar: String,
    pub related: Option<String>,
    pub reverse: Option<String>,
}
#[derive(Clone, Debug)]
pub struct Model {
    pub class: ClassRef,
    pub family: Family,
    pub fields: Vec<Field>,
}
fn expression(file: &FileInfo, range: TextRange) -> Option<ast::Expr> {
    file.parse
        .syntax_node()
        .descendants()
        .filter(|node| node.text_range() == range)
        .find_map(ast::Expr::cast)
}
pub fn origin(file: &FileInfo, expr: &ast::Expr) -> Option<String> {
    origin_inner(file, expr, 0)
}
fn origin_inner(file: &FileInfo, expr: &ast::Expr, depth: usize) -> Option<String> {
    if depth > 8 {
        return None;
    }
    match expr.clone().unparen() {
        ast::Expr::Attribute(attr) => Some(format!(
            "{}.{}",
            origin_inner(file, &attr.object()?, depth + 1)?,
            attr.attr_text()
        )),
        ast::Expr::Call(call) => origin_inner(file, &call.callee()?, depth + 1),
        ast::Expr::Name(name) => {
            let ids = file.scopes.resolve(
                file.scopes.scope_at(name.syntax().text_range().start()),
                &name.name_text(),
            )?;
            if ids.len() != 1 {
                return None;
            }
            let binding = file.scopes.binding(ids[0]);
            match &binding.kind {
                BindingKind::Import(info) if info.level == 0 => Some(match &info.name {
                    Some(name) => format!("{}.{}", info.module, name),
                    None => info.module.to_string(),
                }),
                BindingKind::Assignment => {
                    origin_inner(file, &expression(file, binding.value?)?, depth + 1)
                }
                _ => None,
            }
        }
        _ => None,
    }
}
fn keyword(call: &ast::CallExpr, name: &str) -> Option<ast::Expr> {
    call.arg_list()?
        .keywords()
        .find(|keyword| keyword.name_text() == name)?
        .value()
}
fn string(expr: ast::Expr) -> Option<String> {
    if let ast::Expr::String(string) = expr.unparen() {
        Some(string.value())
    } else {
        None
    }
}
fn positional(call: &ast::CallExpr) -> Vec<ast::Expr> {
    call.arg_list()
        .map(|args| {
            args.args()
                .filter_map(|arg| match arg {
                    ast::AnyArg::Positional(arg) => arg.expr(),
                    _ => None,
                })
                .take(64)
                .collect()
        })
        .unwrap_or_default()
}
fn family(file: &FileInfo, class: &ast::ClassDef) -> Option<Family> {
    for base in class.bases() {
        let Some(origin) = origin(file, &base) else {
            continue;
        };
        if origin.starts_with("django.db.models.") && origin.ends_with("Model") {
            return Some(Family::Django);
        }
        if (origin.starts_with("sqlalchemy.") || origin.starts_with("flask_sqlalchemy."))
            && (origin.ends_with("DeclarativeBase")
                || origin.ends_with("declarative_base")
                || origin.ends_with(".Model")
                || origin.ends_with("SQLAlchemy.Model"))
        {
            return Some(Family::SqlAlchemy);
        }
        if (origin.starts_with("pydantic.") || origin.starts_with("pydantic_settings."))
            && (origin.ends_with("BaseModel") || origin.ends_with("BaseSettings"))
        {
            return Some(Family::Pydantic);
        }
        if origin == "django.contrib.admin.ModelAdmin" {
            return Some(Family::Admin);
        }
        if origin.starts_with("django.forms.")
            && (origin.ends_with("Form") || origin.ends_with("ModelForm"))
        {
            return Some(Family::Form);
        }
    }
    None
}
pub fn models(file: &Arc<FileInfo>) -> Vec<Model> {
    type Entry = (std::sync::Weak<FileInfo>, Vec<Model>);
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Vec<Entry>>> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Ok(values) = cache.try_lock() {
        if let Some((_, models)) = values.iter().find(|(owner, _)| {
            owner
                .upgrade()
                .is_some_and(|owner| Arc::ptr_eq(&owner, file))
        }) {
            return models.clone();
        }
    }
    let models = models_uncached(file);
    if let Ok(mut values) = cache.try_lock() {
        values.retain(|(owner, _)| owner.strong_count() > 0);
        if values.len() >= 256 {
            values.remove(0);
        }
        values.push((Arc::downgrade(file), models.clone()));
    }
    models
}
fn models_uncached(file: &Arc<FileInfo>) -> Vec<Model> {
    if file.text.len() > 2 * 1024 * 1024 {
        return Vec::new();
    }
    if !["django", "sqlalchemy", "pydantic", "sqlmodel"]
        .iter()
        .any(|name| file.text.contains(name))
    {
        return Vec::new();
    }
    models_with_classifier(file, |class| family(file, class))
}
thread_local! {static INHERITANCE_QUERY:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};}
/// Live dependency-aware family query. Direct facts retain their exact-FileInfo cache;
/// inherited family is recomputed against current Analysis/MRO, never cached by child alone.
pub fn models_in_analysis(db: &Analysis, file: &Arc<FileInfo>) -> Vec<Model> {
    if INHERITANCE_QUERY.with(|active| active.replace(true)) {
        return models(file);
    }
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            INHERITANCE_QUERY.with(|active| active.set(false));
        }
    }
    let _reset = Reset;
    let inf = Inferer::new(db);
    models_with_classifier(file, |class| {
        family(file, class).or_else(|| {
            let name = class.name()?;
            let reference = ClassRef {
                file: file.id,
                range: class.syntax().text_range(),
                name: name.text().into(),
            };
            for (ancestor, _) in inf
                .mro_with_args(&reference, &[])
                .into_iter()
                .skip(1)
                .take(64)
            {
                let Some(source) = db.file(ancestor.file) else {
                    continue;
                };
                if let Some(model) = models(&source).into_iter().find(|m| m.class == ancestor) {
                    return Some(model.family);
                }
            }
            None
        })
    })
}
fn models_with_classifier(
    file: &Arc<FileInfo>,
    classify: impl Fn(&ast::ClassDef) -> Option<Family>,
) -> Vec<Model> {
    if file.text.len() > 2 * 1024 * 1024 {
        return vec![];
    }
    let mut out = Vec::new();
    for class in file
        .parse
        .syntax_node()
        .descendants()
        .take(20000)
        .filter_map(ast::ClassDef::cast)
        .take(256)
    {
        let Some(family) = classify(&class) else {
            continue;
        };
        let Some(name) = class.name() else {
            continue;
        };
        let mut fields = Vec::new();
        if let Some(body) = class.body() {
            for statement in body.statements().take(2048) {
                let (target, annotation, value) = match statement {
                    ast::Stmt::Assign(assign) => {
                        (assign.targets().into_iter().next(), None, assign.value())
                    }
                    ast::Stmt::AnnAssign(assign) => {
                        (assign.target(), assign.annotation(), assign.value())
                    }
                    _ => continue,
                };
                let Some(ast::Expr::Name(target)) = target else {
                    continue;
                };
                let name = target.name_text();
                if name.starts_with('_') || name == "model_config" {
                    continue;
                }
                let mut scalar = annotation
                    .as_ref()
                    .map(|expr| expr.syntax().text().to_string())
                    .unwrap_or_default();
                let mut related = None;
                let mut reverse = None;
                if let Some(ast::Expr::Call(call)) = value {
                    if let Some(head) = call.callee().and_then(|expr| origin(file, &expr)) {
                        let last = head.rsplit('.').next().unwrap_or("");
                        let valid = match family {
                            Family::Django => head.starts_with("django.db.models."),
                            Family::SqlAlchemy => {
                                head.starts_with("sqlalchemy.")
                                    || head.starts_with("flask_sqlalchemy.")
                            }
                            Family::Form => head.starts_with("django.forms."),
                            Family::Admin => head.starts_with("django.contrib.admin."),
                            Family::Pydantic => head.starts_with("pydantic."),
                        };
                        if !valid && scalar.is_empty() {
                            continue;
                        }
                        if scalar.is_empty() && matches!(last, "Column" | "mapped_column") {
                            if let Some(first) = positional(&call).first() {
                                let ty = origin(file, first)
                                    .unwrap_or_else(|| first.syntax().text().to_string());
                                scalar = match ty.rsplit('.').next().unwrap_or("") {
                                    "Integer" | "BigInteger" | "SmallInteger" => "int",
                                    "String" | "Text" | "Unicode" => "str",
                                    "Float" | "Numeric" | "DECIMAL" => "float",
                                    "Boolean" => "bool",
                                    _ => "",
                                }
                                .into();
                            }
                        }
                        if scalar.is_empty() {
                            scalar = match last {
                                "CharField" | "TextField" | "EmailField" | "SlugField"
                                | "URLField" | "String" | "Text" => "str",
                                "IntegerField" | "BigIntegerField" | "AutoField" | "Integer"
                                | "BigInteger" => "int",
                                "BooleanField" | "Boolean" => "bool",
                                "FloatField" | "Float" | "DecimalField" => "float",
                                _ => "Unknown",
                            }
                            .into();
                        }
                        if matches!(
                            last,
                            "ForeignKey" | "OneToOneField" | "ManyToManyField" | "relationship"
                        ) {
                            related = positional(&call)
                                .first()
                                .cloned()
                                .map(|expr| {
                                    string(expr.clone())
                                        .unwrap_or_else(|| expr.syntax().text().to_string())
                                })
                                .or_else(|| keyword(&call, "to").and_then(string));
                            reverse = keyword(&call, "related_name")
                                .and_then(string)
                                .filter(|name| name != "+");
                        }
                    }
                }
                if !scalar.is_empty() {
                    fields.push(Field {
                        name: name.into(),
                        range: target.syntax().text_range(),
                        scalar,
                        related,
                        reverse,
                    });
                }
            }
        }
        out.push(Model {
            class: ClassRef {
                file: file.id,
                range: class.syntax().text_range(),
                name: name.text().into(),
            },
            family,
            fields,
        });
    }
    out
}
fn known(db: &Analysis, file: &Arc<FileInfo>) -> Vec<Model> {
    let mut files = db
        .files_with_limit(256)
        .unwrap_or_else(|| vec![file.clone()]);
    if !files.iter().any(|other| other.id == file.id) {
        files.push(file.clone());
    }
    for binding in file.scopes.bindings.iter().take(2048) {
        if let BindingKind::Import(info) = &binding.kind {
            if let Some(imported) = db.module_from(file, &info.module) {
                if !files.iter().any(|file| file.id == imported.id) && files.len() < 256 {
                    files.push(imported);
                }
            }
        }
    }
    files
        .iter()
        .flat_map(|file| models_in_analysis(db, file))
        .take(2048)
        .collect()
}
fn model_for_type<'a>(models: &'a [Model], ty: &Type) -> Option<&'a Model> {
    let class = match ty {
        Type::Class(class, _) | Type::Instance(class, _) | Type::SelfType(class) => class,
        _ => return None,
    };
    models.iter().find(|model| &model.class == class)
}
pub fn field_type(
    inf: &Inferer<'_>,
    file: &Arc<FileInfo>,
    class: &ClassRef,
    name: &str,
) -> Option<Type> {
    let mut model = models(file).into_iter().find(|model| &model.class == class);
    if model.is_none() {
        for base in inf.mro(class).iter().skip(1) {
            if let Some(source) = inf.db.file(base.file) {
                model = models(&source)
                    .into_iter()
                    .find(|model| &model.class == base);
                if model.is_some() {
                    break;
                }
            }
        }
    }
    let model = model?;
    let field = model.fields.iter().find(|field| field.name == name)?;
    if let Some(target) = &field.related {
        if target == "self" {
            return Some(Type::Instance(model.class.clone(), Vec::new()));
        }
        if let Some(related) = known(inf.db, file)
            .into_iter()
            .find(|model| model.class.name.as_str() == target.rsplit('.').next().unwrap_or(target))
        {
            return Some(Type::Instance(related.class, vec![]));
        }
    }
    let scalar = field
        .scalar
        .strip_prefix("Mapped[")
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(&field.scalar);
    match scalar {
        "str" | "int" | "float" | "bool" => Some(inf.instance_of(scalar)),
        _ => None,
    }
}
fn query_model<'a>(
    db: &Analysis,
    file: &Arc<FileInfo>,
    expr: &ast::Expr,
    models: &'a [Model],
    depth: usize,
) -> Option<&'a Model> {
    if depth > 12 {
        return None;
    }
    let inf = Inferer::new(db);
    match expr.clone().unparen() {
        ast::Expr::Call(call) => {
            let head = call.callee()?;
            if origin(file, &head)
                .is_some_and(|name| name.starts_with("sqlalchemy.") && name.ends_with(".select"))
            {
                if let Some(model) = positional(&call).first() {
                    return model_for_type(models, &inf.type_of_expr(file, model));
                }
            }
            if let ast::Expr::Attribute(attr) = &head {
                let method = attr.attr_text();
                if matches!(
                    method.as_str(),
                    "filter"
                        | "exclude"
                        | "all"
                        | "get"
                        | "first"
                        | "last"
                        | "order_by"
                        | "select_related"
                        | "prefetch_related"
                        | "annotate"
                        | "values"
                        | "distinct"
                        | "query"
                        | "where"
                        | "join"
                        | "scalars"
                        | "execute"
                ) {
                    if method == "execute" || method == "scalars" {
                        if let Some(target) = positional(&call).first() {
                            if let Some(model) = query_model(db, file, target, models, depth + 1) {
                                return Some(model);
                            }
                        }
                    }
                    if method == "query" {
                        if let Some(target) = positional(&call).first() {
                            return model_for_type(models, &inf.type_of_expr(file, target));
                        }
                    }
                    return query_model(db, file, &attr.object()?, models, depth + 1);
                }
            }
            None
        }
        ast::Expr::Attribute(attr)
            if matches!(
                attr.attr_text().as_str(),
                "objects" | "_default_manager" | "query"
            ) =>
        {
            model_for_type(models, &inf.type_of_expr(file, &attr.object()?))
        }
        ast::Expr::Name(name) => {
            let definition = inf.resolve_name(
                file,
                file.scopes.scope_at(name.syntax().text_range().start()),
                &name.name_text(),
            )?;
            if let Some(range) = definition.binding().value {
                let expr = expression(&definition.file, range)?;
                return query_model(db, &definition.file, &expr, models, depth + 1);
            }
            None
        }
        _ => None,
    }
}
fn completion(name: &str, detail: &str) -> CompletionItem {
    CompletionItem {
        label: name.into(),
        insert: name.into(),
        detail: detail.into(),
        kind: CompletionKind::Attribute,
        caret_offset: None,
        priority: 0,
    }
}
pub fn complete(
    db: &Analysis,
    file: &Arc<FileInfo>,
    offset: TextSize,
) -> Option<crate::basic_completion::BasicCompletion> {
    let end = usize::from(offset).min(file.text.len());
    let before = &file.text[..end];
    let mut start = before
        .rfind(|c: char| !rustpy_core::is_ident_continue(c))
        .map_or(0, |at| {
            at + before[at..].chars().next().map_or(0, char::len_utf8)
        });
    let mut prefix = &file.text[start..end];
    let line = before.rsplit('\n').next().unwrap_or_default();
    if !line.contains(['.', '(', '\'', '"']) {
        return None;
    }
    let models = known(db, file);
    let root = file.parse.syntax_node();
    let mut items = Vec::new();
    // ORM keyword/string lookup arguments retain the model receiver, including chained queries.
    for call in root
        .descendants()
        .filter_map(ast::CallExpr::cast)
        .filter(|call| call.syntax().text_range().contains_inclusive(offset))
        .take(128)
    {
        let Some(ast::Expr::Attribute(attr)) = call.callee() else {
            continue;
        };
        let Some(model) = attr
            .object()
            .and_then(|expr| query_model(db, file, &expr, &models, 0))
        else {
            continue;
        };
        if !matches!(
            attr.attr_text().as_str(),
            "filter"
                | "exclude"
                | "get"
                | "order_by"
                | "select_related"
                | "prefetch_related"
                | "values"
                | "values_list"
        ) {
            continue;
        }
        for field in &model.fields {
            items.push(completion(
                &field.name,
                &format!("{:?} field: {}", model.family, field.scalar),
            ));
            if model.family == Family::Django
                && matches!(attr.attr_text().as_str(), "filter" | "exclude" | "get")
            {
                for lookup in [
                    "exact",
                    "iexact",
                    "contains",
                    "icontains",
                    "in",
                    "isnull",
                    "gt",
                    "gte",
                    "lt",
                    "lte",
                    "startswith",
                    "endswith",
                ] {
                    items.push(completion(
                        &format!("{}__{lookup}", field.name),
                        "Django ORM lookup",
                    ));
                }
            }
        }
        for other in &models {
            for field in &other.fields {
                if field.related.as_ref().is_some_and(|target| {
                    target.rsplit('.').next() == Some(model.class.name.as_str())
                }) {
                    let reverse = field.reverse.clone().unwrap_or_else(|| {
                        if matches!(
                            attr.attr_text().as_str(),
                            "filter" | "get" | "exclude" | "select_related"
                        ) {
                            other.class.name.to_lowercase()
                        } else {
                            format!("{}_set", other.class.name.to_lowercase())
                        }
                    });
                    items.push(completion(&reverse, "Reverse model relation"));
                }
            }
        }
        break;
    }
    if items.is_empty() {
        for attribute in root
            .descendants()
            .filter_map(ast::AttributeExpr::cast)
            .filter(|attribute| attribute.syntax().text_range().contains_inclusive(offset))
            .take(128)
        {
            let Some(object) = attribute.object() else {
                continue;
            };
            if origin(file, &object).as_deref() == Some("django.conf.settings") {
                for source in db
                    .files_with_limit(256)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|source| {
                        source
                            .module_name
                            .as_ref()
                            .is_some_and(|name| name.split('.').any(|part| part == "settings"))
                    })
                {
                    for binding in source
                        .scopes
                        .bindings
                        .iter()
                        .filter(|binding| {
                            binding.name.chars().any(char::is_alphabetic)
                                && binding
                                    .name
                                    .chars()
                                    .all(|c| !c.is_alphabetic() || c.is_uppercase())
                        })
                        .take(4096)
                    {
                        items.push(completion(&binding.name, "Django settings key"));
                    }
                }
            }
            if let Some(model) = query_model(db, file, &object, &models, 0) {
                for method in [
                    "filter",
                    "exclude",
                    "get",
                    "create",
                    "all",
                    "first",
                    "last",
                    "count",
                    "exists",
                    "order_by",
                    "select_related",
                    "prefetch_related",
                    "values",
                    "values_list",
                    "annotate",
                    "aggregate",
                    "distinct",
                    "update",
                    "delete",
                    "get_or_create",
                    "update_or_create",
                ] {
                    items.push(completion(
                        method,
                        &format!("{:?} query for {}", model.family, model.class.name),
                    ));
                }
            } else if let Some(model) =
                model_for_type(&models, &Inferer::new(db).type_of_expr(file, &object))
            {
                if model.family == Family::Django {
                    items.push(completion("objects", "Django model manager"));
                }
                for field in &model.fields {
                    items.push(completion(&field.name, &format!("{} field", field.scalar)));
                }
            }
            if !items.is_empty() {
                break;
            }
        }
    }
    if items.is_empty() {
        items = string_completions(db, file, offset, &models);
        if !items.is_empty() {
            if let Some(node) = root
                .descendants()
                .filter_map(ast::StringExpr::cast)
                .find(|node| node.syntax().text_range().contains_inclusive(offset))
            {
                let raw = &file.text[usize::from(node.syntax().text_range().start())..end];
                if let Some(quote) = raw.find(['\'', '"']) {
                    start = usize::from(node.syntax().text_range().start()) + quote + 1;
                    prefix = &file.text[start..end];
                }
            }
        }
    }
    if items.is_empty() {
        return None;
    }
    items.retain(|item| crate::features::matches_prefix(&item.label, &prefix.to_lowercase()));
    items.sort_by(|a, b| a.label.cmp(&b.label));
    items.dedup_by(|a, b| a.label == b.label);
    let count = items.len();
    Some(crate::basic_completion::BasicCompletion {
        items,
        imports: vec![None; count],
        prefix_start: TextSize::new(start as u32),
        replace_segment: false,
        import_classes: false,
    })
}
pub fn definition(db: &Analysis, file: &Arc<FileInfo>, offset: TextSize) -> Vec<Location> {
    let root = file.parse.syntax_node();
    let model_list = known(db, file);
    for attribute in root
        .descendants()
        .filter_map(ast::AttributeExpr::cast)
        .filter(|attribute| attribute.syntax().text_range().contains_inclusive(offset))
        .take(128)
    {
        if attribute
            .object()
            .and_then(|object| origin(file, &object))
            .as_deref()
            == Some("django.conf.settings")
        {
            for source in db
                .files_with_limit(256)
                .unwrap_or_default()
                .into_iter()
                .filter(|source| {
                    source
                        .module_name
                        .as_ref()
                        .is_some_and(|name| name.split('.').any(|part| part == "settings"))
                })
            {
                if let Some(binding) = source
                    .scopes
                    .bindings
                    .iter()
                    .find(|binding| binding.name == attribute.attr_text())
                {
                    return vec![Location {
                        path: source.path.clone(),
                        range: binding.range,
                        is_stub: source.is_stub,
                    }];
                }
            }
        }
    }
    if let Some(string_node) = root
        .descendants()
        .filter_map(ast::StringExpr::cast)
        .find(|node| node.syntax().text_range().contains_inclusive(offset))
    {
        let name = string_node.value();
        if let Some(call) = string_node
            .syntax()
            .ancestors()
            .find_map(ast::CallExpr::cast)
        {
            let identity = call
                .callee()
                .and_then(|expr| origin(file, &expr))
                .unwrap_or_default();
            if identity == "flask.url_for" {
                for source in db.files_with_limit(256).unwrap_or_default() {
                    if let Some((_, range)) = flask_names(&source)
                        .into_iter()
                        .find(|(endpoint, _)| endpoint == &name)
                    {
                        return vec![Location {
                            path: source.path.clone(),
                            range,
                            is_stub: source.is_stub,
                        }];
                    }
                }
            }
            if identity == "django.urls.reverse" || identity == "django.urls.reverse_lazy" {
                for source in db.files_with_limit(256).unwrap_or_default() {
                    for declaration in source
                        .parse
                        .syntax_node()
                        .descendants()
                        .filter_map(ast::CallExpr::cast)
                        .take(4096)
                    {
                        if declaration
                            .callee()
                            .and_then(|expr| origin(&source, &expr))
                            .is_some_and(|identity| {
                                matches!(
                                    identity.as_str(),
                                    "django.urls.path" | "django.urls.re_path"
                                )
                            })
                        {
                            if let Some(value) = keyword(&declaration, "name")
                                .filter(|value| string(value.clone()).as_deref() == Some(&name))
                            {
                                return vec![Location {
                                    path: source.path.clone(),
                                    range: value.syntax().text_range(),
                                    is_stub: source.is_stub,
                                }];
                            }
                        }
                    }
                }
            }
            if identity.starts_with("pydantic.")
                && matches!(
                    identity.rsplit('.').next(),
                    Some("validator" | "field_validator")
                )
            {
                if let Some(model) = model_list.iter().find(|model| {
                    model.class.file == file.id && model.class.range.contains_inclusive(offset)
                }) {
                    if let Some(field) = model.fields.iter().find(|field| field.name == name) {
                        return vec![Location {
                            path: file.path.clone(),
                            range: field.range,
                            is_stub: file.is_stub,
                        }];
                    }
                }
            }
        }
    }

    for call in root
        .descendants()
        .filter_map(ast::CallExpr::cast)
        .filter(|call| call.syntax().text_range().contains_inclusive(offset))
        .take(128)
    {
        let Some(ast::Expr::Attribute(attr)) = call.callee() else {
            continue;
        };
        let Some(model) = attr
            .object()
            .and_then(|expr| query_model(db, file, &expr, &model_list, 0))
        else {
            continue;
        };
        let token = root.token_at_offset(offset).left_biased();
        let Some(token) = token else { continue };
        let text = token.text().trim_matches(['\'', '"']);
        let field = text.split("__").next().unwrap_or(text);
        if let Some(field) = model
            .fields
            .iter()
            .find(|candidate| candidate.name == field)
        {
            if let Some(source) = db.file(model.class.file) {
                return vec![Location {
                    path: source.path.clone(),
                    range: field.range,
                    is_stub: source.is_stub,
                }];
            }
        }
    }
    Vec::new()
}
pub fn call_result(inf: &Inferer<'_>, file: &Arc<FileInfo>, call: &ast::CallExpr) -> Option<Type> {
    if call
        .callee()
        .and_then(|head| origin(file, &head))
        .as_deref()
        == Some("django.contrib.auth.get_user_model")
    {
        let mut selected = "auth.User".to_owned();
        for source in inf.db.files_with_limit(256).unwrap_or_default() {
            if let Some(binding) = source
                .scopes
                .bindings
                .iter()
                .find(|binding| binding.name == "AUTH_USER_MODEL")
            {
                if let Some(value) = binding
                    .value
                    .and_then(|range| expression(&source, range))
                    .and_then(string)
                {
                    selected = value;
                    break;
                }
            }
        }
        if let Some((app, name)) = selected.rsplit_once('.') {
            if let Some(source) = inf.db.module(&format!("{app}.models")) {
                if let Some(model) = models(&source)
                    .into_iter()
                    .find(|model| model.class.name == name)
                {
                    return Some(Type::Class(model.class, Vec::new()));
                }
            }
            if app == "auth" {
                if let Some(source) = inf.db.module("django.contrib.auth.models") {
                    if let Some(ids) = source.scopes.resolve(source.scopes.module_scope(), name) {
                        if let Some(id) = ids.last() {
                            return Some(inf.type_of_binding(&source, *id));
                        }
                    }
                }
            }
        }
    }

    if call
        .callee()
        .and_then(|head| origin(file, &head))
        .as_deref()
        == Some("fastapi.Depends")
    {
        if let Some(dependency) = positional(call).first() {
            match inf.type_of_expr(file, dependency) {
                Type::Function(signature) | Type::Callable(signature) => {
                    return Some(signature.ret.clone())
                }
                _ => {}
            }
        }
    }
    let ast::Expr::Attribute(attr) = call.callee()? else {
        return None;
    };
    if !matches!(
        attr.attr_text().as_str(),
        "get" | "first" | "last" | "create" | "get_or_create" | "update_or_create"
    ) {
        return None;
    }
    let models = known(inf.db, file);
    let model = query_model(inf.db, file, &attr.object()?, &models, 0)?;
    let instance = Type::Instance(model.class.clone(), Vec::new());
    match attr.attr_text().as_str() {
        "count" => return Some(inf.instance_of("int")),
        "exists" => return Some(inf.instance_of("bool")),
        "all" => {
            if let Type::Instance(class, _) = inf.instance_of("list") {
                return Some(Type::Instance(class, vec![instance]));
            }
        }
        _ => {}
    }

    if matches!(
        attr.attr_text().as_str(),
        "get_or_create" | "update_or_create"
    ) {
        Some(Type::Tuple(vec![instance, inf.instance_of("bool")]))
    } else if matches!(
        attr.attr_text().as_str(),
        "first" | "last" | "one_or_none" | "scalar_one_or_none"
    ) {
        Some(Type::Union(vec![instance, Type::None]))
    } else {
        Some(instance)
    }
}
#[cfg(test)]
mod fixtures {
    use super::*;
    use crate::module::ModuleResolver;
    #[test]
    fn imported_aliases_and_shadowing_control_model_facts() {
        let db = Analysis::new(ModuleResolver::new(vec![], vec![], (3, 13)));
        let id=db.set_file_text(std::path::Path::new("/project/models.py"),"from django.db import models as m\nclass Book(m.Model):\n title=m.CharField(max_length=90)\n count=m.IntegerField()\n");
        let file = db.file(id).unwrap();
        let facts = models(&file);
        assert_eq!(facts[0].fields[0].scalar, "str");
        assert_eq!(facts[0].fields[1].scalar, "int");
        let id = db.set_file_text(
            std::path::Path::new("/project/shadow.py"),
            "class models: pass\nclass Fake(models.Model):\n name=models.CharField()\n",
        );
        assert!(models(&db.file(id).unwrap()).is_empty());
    }
}

fn string_completions(
    db: &Analysis,
    file: &Arc<FileInfo>,
    offset: TextSize,
    models: &[Model],
) -> Vec<CompletionItem> {
    let Some(node) = file
        .parse
        .syntax_node()
        .descendants()
        .filter_map(ast::StringExpr::cast)
        .find(|string| string.syntax().text_range().contains_inclusive(offset))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let parent = node.syntax().ancestors().find_map(ast::CallExpr::cast);
    if let Some(call) = parent {
        let identity = call
            .callee()
            .and_then(|expr| origin(file, &expr))
            .unwrap_or_default();
        if identity == "django.urls.reverse"
            || identity == "django.urls.reverse_lazy"
            || identity == "flask.url_for"
        {
            for source in db.files_with_limit(256).unwrap_or_default() {
                if identity.starts_with("django.") {
                    for declaration in source
                        .parse
                        .syntax_node()
                        .descendants()
                        .filter_map(ast::CallExpr::cast)
                        .take(4096)
                    {
                        if declaration
                            .callee()
                            .and_then(|expr| origin(&source, &expr))
                            .is_some_and(|name| {
                                matches!(name.as_str(), "django.urls.path" | "django.urls.re_path")
                            })
                        {
                            if let Some(name) = keyword(&declaration, "name").and_then(string) {
                                out.push(completion(&name, "Django URL name"));
                            }
                        }
                    }
                } else {
                    for endpoint in crate::endpoints::scan_file(&source.path, &source.text) {
                        if endpoint.framework == "Flask" {
                            out.push(completion(&endpoint.handler, "Flask endpoint"));
                        }
                    }
                }
            }
        }
        if identity.starts_with("pydantic.")
            && matches!(
                identity.rsplit('.').next(),
                Some("validator" | "field_validator")
            )
        {
            if let Some(model) = models.iter().find(|model| {
                model.class.file == file.id && model.class.range.contains_inclusive(offset)
            }) {
                for field in &model.fields {
                    out.push(completion(&field.name, "Pydantic validator field"));
                }
            }
        }
    }

    if let Some(class) = node
        .syntax()
        .ancestors()
        .filter_map(ast::ClassDef::cast)
        .find(|class| {
            models.iter().any(|model| {
                model.class.range == class.syntax().text_range()
                    && matches!(model.family, Family::Form | Family::Admin)
            })
        })
    {
        let line = file.text[..usize::from(offset)]
            .rsplit('\n')
            .next()
            .unwrap_or_default();
        if [
            "fields",
            "exclude",
            "list_display",
            "list_filter",
            "search_fields",
            "readonly_fields",
            "ordering",
        ]
        .iter()
        .any(|name| line.contains(name))
        {
            let mut target = None;
            for assignment in class
                .syntax()
                .descendants()
                .filter_map(ast::AssignStmt::cast)
                .take(256)
            {
                if assignment.targets().iter().any(
                    |target| matches!(target,ast::Expr::Name(name) if name.name_text()=="model"),
                ) {
                    if let Some(value) = assignment.value() {
                        target =
                            model_for_type(models, &Inferer::new(db).type_of_expr(file, &value));
                        break;
                    }
                }
            }
            if target.is_none() {
                for decorator in class.decorators() {
                    if let Some(ast::Expr::Call(call)) = decorator.expr() {
                        if call
                            .callee()
                            .and_then(|head| origin(file, &head))
                            .as_deref()
                            == Some("django.contrib.admin.register")
                        {
                            if let Some(model) = positional(&call).first() {
                                target = model_for_type(
                                    models,
                                    &Inferer::new(db).type_of_expr(file, model),
                                );
                            }
                        }
                    }
                }
            }
            if let Some(target) = target {
                for field in &target.fields {
                    out.push(completion(
                        &field.name,
                        "ModelForm / Django admin model field",
                    ));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod query_fixtures {
    use super::*;
    use crate::module::ModuleResolver;
    #[test]
    fn django_alias_receiver_drives_lookup_completion_and_get_inference() {
        let db = Analysis::new(ModuleResolver::new(vec![], vec![], (3, 13)));
        let source="from django.db import models as m\nclass Book(m.Model):\n title=m.CharField(max_length=90)\nbook=Book.objects.get(title='x')\nBook.objects.filter(title__icontains='x')\n";
        let id = db.set_file_text(std::path::Path::new("/project/models.py"), source);
        let file = db.file(id).unwrap();
        let offset = TextSize::new((source.find("title__icontains").unwrap() + 6) as u32);
        let complete = complete(&db, &file, offset).unwrap();
        assert!(complete
            .items
            .iter()
            .any(|item| item.label == "title__icontains"));
        let call = file
            .parse
            .syntax_node()
            .descendants()
            .filter_map(ast::CallExpr::cast)
            .find(|call| {
                call.callee()
                    .is_some_and(|callee| callee.syntax().text().to_string() == "Book.objects.get")
            })
            .unwrap();
        assert!(
            matches!(call_result(&Inferer::new(&db),&file,&call),Some(Type::Instance(class,_))if class.name=="Book")
        );
    }
}

fn flask_names(file: &Arc<FileInfo>) -> Vec<(String, TextRange)> {
    let mut out = Vec::new();
    for function in file
        .parse
        .syntax_node()
        .descendants()
        .filter_map(ast::FuncDef::cast)
        .take(2048)
    {
        let Some(function_name) = function.name() else {
            continue;
        };
        for decorator in function.decorators() {
            let Some(ast::Expr::Call(call)) = decorator.expr() else {
                continue;
            };
            let Some(ast::Expr::Attribute(attribute)) = call.callee() else {
                continue;
            };
            let identity =
                origin(file, &ast::Expr::Attribute(attribute.clone())).unwrap_or_default();
            if !identity.starts_with("flask.")
                || !matches!(
                    attribute.attr_text().as_str(),
                    "route" | "get" | "post" | "put" | "delete" | "patch"
                )
            {
                continue;
            }
            let mut name = keyword(&call, "endpoint")
                .and_then(string)
                .unwrap_or_else(|| function_name.text().into());
            if let Some(ast::Expr::Name(object)) = attribute.object() {
                if let Some(ids) = file.scopes.resolve(
                    file.scopes
                        .scope_at(attribute.syntax().text_range().start()),
                    &object.name_text(),
                ) {
                    if ids.len() == 1 {
                        if let Some(ast::Expr::Call(constructor)) = file
                            .scopes
                            .binding(ids[0])
                            .value
                            .and_then(|range| expression(file, range))
                        {
                            if constructor
                                .callee()
                                .and_then(|head| origin(file, &head))
                                .as_deref()
                                == Some("flask.Blueprint")
                            {
                                if let Some(prefix) =
                                    positional(&constructor).first().cloned().and_then(string)
                                {
                                    name = format!("{prefix}.{name}");
                                }
                            }
                        }
                    }
                }
            }
            out.push((name, function_name.text_range()));
        }
    }
    out
}

#[cfg(test)]
mod inherited_diagram_models {
    use super::*;
    use crate::module::ModuleResolver;
    #[test]
    fn inherited_family_uses_current_base_dependency_while_child_arc_stays_identical() {
        let dir = tempdir::TempDir::new("rustpy-diagram-models").unwrap();
        let base = dir.path().join("base.py");
        let child = dir.path().join("models.py");
        let base_text =
            "from django.db import models\nclass Base(models.Model):\n title=models.CharField()\n";
        let child_text = "from base import Base\nclass Child(Base):\n pass\n";
        std::fs::write(&base, base_text).unwrap();
        std::fs::write(&child, child_text).unwrap();
        let db = Analysis::new(ModuleResolver::new(
            vec![dir.path().to_path_buf()],
            vec![],
            (3, 13),
        ));
        db.set_file_text(&base, base_text);
        let id = db.set_file_text(&child, child_text);
        let captured = db.file(id).unwrap();
        assert!(models(&captured).is_empty());
        let live = models_in_analysis(&db, &captured);
        assert!(live
            .iter()
            .any(|m| m.class.name.as_str() == "Child" && m.family == Family::Django));
        db.set_file_text(&base, "class Base:\n pass\n");
        assert!(Arc::ptr_eq(&captured, &db.file(id).unwrap()));
        assert!(models_in_analysis(&db, &captured).is_empty());
    }
    #[test]
    fn same_file_multilevel_models_keep_declared_fields_without_duplicate_class_nodes() {
        let db = Analysis::new(ModuleResolver::new(vec![], vec![], (3, 13)));
        let id=db.set_file_text(std::path::Path::new("/project/models.py"),"from django.db import models as m\nclass Parent(m.Model):\n id=m.IntegerField()\nclass Child(Parent):\n parent=m.ForeignKey('Parent',on_delete=m.CASCADE)\nclass Leaf(Child):\n label=m.CharField()\n");
        let file = db.file(id).unwrap();
        let models = models_in_analysis(&db, &file);
        assert_eq!(models.len(), 3);
        assert_eq!(
            models
                .iter()
                .find(|m| m.class.name.as_str() == "Child")
                .unwrap()
                .fields[0]
                .related
                .as_deref(),
            Some("Parent")
        );
    }
}

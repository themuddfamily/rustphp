//! Proven probable bugs. Unknown dynamic behavior and incomplete syntax never
//! establish a recursion proof; switch comments explicitly document fall-through.
use super::*;
use rustphp_semantic::php::model::Location;
use rustphp_semantic::php::types::{scalar_compatible, scalar_disjoint};
const NORMAL: u8 = 1;
const RECURSE: u8 = 2;
const ESCAPE: u8 = 4;
const UNKNOWN: u8 = 8;
impl Cx<'_> {
    pub(super) fn probable_bugs(&mut self, node: &PhpSyntaxNode) {
        if !matches!(
            kind(node),
            Some(
                N::ForeachStmt
                    | N::SwitchStmt
                    | N::FunctionDecl
                    | N::MethodDecl
                    | N::BinaryExpr
                    | N::TernaryExpr
                    | N::ExprStmt
                    | N::FuncCall
            )
        ) {
            return;
        }
        if node.descendants().any(|n| kind(&n) == Some(N::Error)) {
            return;
        }
        match kind(node) {
            Some(N::ForeachStmt) => {
                self.foreach_value(node);
                self.loop_overwrite(node);
            }
            Some(N::SwitchStmt) => self.switch_fallthrough(node),
            Some(N::FunctionDecl | N::MethodDecl) => self.infinite_recursion(node),
            Some(N::BinaryExpr) => {
                self.incompatible_comparison(node);
                self.mixed_precedence(node);
            }
            Some(N::TernaryExpr) => self.mixed_precedence(node),
            Some(N::ExprStmt) => self.unused_match(node),
            Some(N::FuncCall) => self.invalid_preg(node),
            _ => (),
        }
    }
    fn foreach_value(&mut self, node: &PhpSyntaxNode) {
        if self.types(node).statement_is_reachable(node) == Some(false) {
            return;
        }
        let Some(expr) = ast::ForeachStmt::cast(node.clone()).and_then(|f| f.exprs().next()) else {
            return;
        };
        if let Some(ty) = self.type_of(expr.syntax()).filter(definitely_non_iterable) {
            self.problem(
                FOREACH_NON_ITERABLE,
                expr.syntax().text_range(),
                format!("foreach expects an array or object; this expression is {ty}"),
            );
        }
    }
    fn loop_overwrite(&mut self, node: &PhpSyntaxNode) {
        let Some(foreach) = ast::ForeachStmt::cast(node.clone()) else {
            return;
        };
        let Some(iterable) = foreach
            .exprs()
            .next()
            .and_then(|e| self.type_of(e.syntax()))
        else {
            return;
        };
        if !iteration_can_enter(&iterable) {
            return;
        }
        let Some(body) = node.children().find(|n| Stmt::can_cast(n.kind())) else {
            return;
        };
        let head = TextRange::new(node.text_range().start(), body.text_range().start());
        // By-reference foreach writes deliberately mutate the underlying array.
        if self.text[head].contains('&') {
            return;
        }
        let variables: Vec<_> = foreach
            .exprs()
            .skip(1)
            .filter(|e| kind(e.syntax()) == Some(N::Variable))
            .map(|e| e.syntax().text().to_string())
            .collect();
        let first = if matches!(kind(&body), Some(N::Block | N::AltBlock)) {
            statements(&body)
                .into_iter()
                .find(|s| kind(s) != Some(N::EmptyStmt))
        } else {
            Some(body)
        };
        let Some(assignment) = first
            .and_then(ast::ExprStmt::cast)
            .and_then(|e| e.expr())
            .and_then(|e| ast::AssignExpr::cast(e.syntax().clone()))
        else {
            return;
        };
        if assignment.op().is_none_or(|op| op.text() != "=") {
            return;
        }
        let (Some(target), Some(value)) = (assignment.target(), assignment.value()) else {
            return;
        };
        if kind(target.syntax()) != Some(N::Variable) {
            return;
        }
        let name = target.syntax().text().to_string();
        if !variables.iter().any(|n| n.trim() == name.trim())
            || value.syntax().descendants().any(|n| {
                kind(&n) == Some(N::Variable) && n.text().to_string().trim() == name.trim()
            })
        {
            return;
        }
        if !simple_value(value.syntax()) {
            return;
        }
        self.problem(
            LOOP_VARIABLE_OVERWRITE,
            target.syntax().text_range(),
            format!("Loop value {name} is overwritten before its value is read"),
        );
    }
    fn mixed_precedence(&mut self, node: &PhpSyntaxNode) {
        let opposite = if kind(node) == Some(N::TernaryExpr) {
            Some(N::BinaryExpr)
        } else if coalesce(node) {
            Some(N::TernaryExpr)
        } else {
            None
        };
        let Some(opposite) = opposite else {
            return;
        };
        if node
            .children()
            .any(|n| kind(&n) == Some(opposite) && (opposite != N::BinaryExpr || coalesce(&n)))
        {
            // One report for the containing mixed expression, never parenthesized children.
            if node.parent().is_some_and(|p| mixed_node(&p)) {
                return;
            }
            self.problem(
                TERNARY_COALESCE_PRECEDENCE,
                node.text_range(),
                "Mixed ternary and null-coalescing operators need explicit parentheses".into(),
            );
        }
    }
    fn incompatible_comparison(&mut self, node: &PhpSyntaxNode) {
        let Some(bin) = ast::BinaryExpr::cast(node.clone()) else {
            return;
        };
        let Some(op) = bin.op() else {
            return;
        };
        if !matches!(op.text(), "===" | "!==" | "==" | "!=") {
            return;
        }
        let (Some(left), Some(right)) = (bin.lhs(), bin.rhs()) else {
            return;
        };
        let (Some(a), Some(b)) = (self.type_of(left.syntax()), self.type_of(right.syntax())) else {
            return;
        };
        let strict = matches!(op.text(), "===" | "!==");
        if incompatible(&a, &b, strict) {
            self.problem(
                INCOMPATIBLE_COMPARISON,
                node.text_range(),
                format!(
                    "Values of types {a} and {b} cannot be equal with '{}'",
                    op.text()
                ),
            );
        }
    }
    fn unused_match(&mut self, node: &PhpSyntaxNode) {
        let Some(expr) = ast::ExprStmt::cast(node.clone()).and_then(|s| s.expr()) else {
            return;
        };
        let Some(m) = ast::MatchExpr::cast(expr.syntax().clone()) else {
            return;
        };
        let arms: Vec<_> = m.arms().collect();
        // An effectful arm is a valid use of match as statement dispatch.
        if !arms.is_empty()
            && arms
                .iter()
                .all(|a| a.exprs().last().is_some_and(|v| simple_value(v.syntax())))
        {
            self.problem(
                UNUSED_MATCH_RESULT,
                m.syntax().text_range(),
                "The value selected by this match expression is discarded".into(),
            );
        }
    }
    fn switch_fallthrough(&mut self, node: &PhpSyntaxNode) {
        let cases: Vec<_> = node
            .children()
            .find(|n| kind(n) == Some(N::CaseList))
            .into_iter()
            .flat_map(|n| {
                n.children()
                    .filter(|n| kind(n) == Some(N::CaseClause))
                    .collect::<Vec<_>>()
            })
            .collect();
        for pair in cases.windows(2) {
            if self.options.cancelled() {
                return;
            }
            let stmts: Vec<_> = statements(&pair[0])
                .into_iter()
                .filter(|n| kind(n) != Some(N::EmptyStmt))
                .collect();
            if stmts.is_empty() {
                continue;
            }
            if self.fallthrough_sequence(&stmts) != NORMAL {
                continue;
            }
            let last = stmts.last().unwrap();
            let end = last
                .descendants_with_tokens()
                .filter_map(|e| e.into_token())
                .filter(|t| !t.kind().is_trivia())
                .last()
                .map_or(last.text_range().end(), |t| t.text_range().end());
            let next = pair[1]
                .descendants_with_tokens()
                .filter_map(|e| e.into_token())
                .find(|t| !t.kind().is_trivia())
                .map_or(pair[1].text_range().start(), |t| t.text_range().start());
            // This interval is between two significant statement/label tokens,
            // hence contains only trailing trivia, never a string expression.
            let intentional = intentional_fallthrough(&self.text[TextRange::new(end, next)]);
            if !intentional {
                self.problem(SWITCH_FALLTHROUGH,pair[0].text_range(),"Nonempty switch case can fall through to the next case; add a terminator or an intentional fall-through comment".into());
            }
        }
    }
    fn fallthrough_sequence(&mut self, nodes: &[PhpSyntaxNode]) -> u8 {
        let mut state = NORMAL;
        for node in nodes {
            if state != NORMAL {
                break;
            }
            state = self.fallthrough_statement(node);
        }
        state
    }
    fn fallthrough_statement(&mut self, node: &PhpSyntaxNode) -> u8 {
        match kind(node) {
            Some(N::ReturnStmt | N::BreakStmt | N::ContinueStmt | N::GotoStmt) => ESCAPE,
            Some(N::Block | N::AltBlock) => self.fallthrough_sequence(&statements(node)),
            Some(N::IfStmt) => {
                if node
                    .children()
                    .find(|n| Expr::can_cast(n.kind()))
                    .and_then(|n| self.type_of(&n))
                    == Some(PhpType::Never)
                {
                    return ESCAPE;
                }
                let paths = self.probable_branches(node);
                let mut outcomes = Vec::new();
                for branch in paths {
                    outcomes.push(self.fallthrough_sequence(&branch));
                }
                if outcomes.contains(&NORMAL) {
                    NORMAL
                } else if outcomes.contains(&UNKNOWN) {
                    UNKNOWN
                } else {
                    ESCAPE
                }
            }
            Some(N::ExprStmt) => {
                let expr = node.first_child();
                if expr.as_ref().is_some_and(|e| {
                    matches!(kind(e), Some(N::ThrowExpr | N::ExitExpr))
                        || self.type_of(e) == Some(PhpType::Never)
                }) {
                    ESCAPE
                } else {
                    NORMAL
                }
            }
            Some(
                N::WhileStmt
                | N::DoWhileStmt
                | N::ForStmt
                | N::ForeachStmt
                | N::SwitchStmt
                | N::TryStmt,
            ) => UNKNOWN,
            Some(
                N::FunctionDecl
                | N::ClassDecl
                | N::TraitDecl
                | N::InterfaceDecl
                | N::EnumDecl
                | N::LabelStmt,
            ) => UNKNOWN,
            _ => NORMAL,
        }
    }
    fn probable_branches(&mut self, node: &PhpSyntaxNode) -> Vec<Vec<PhpSyntaxNode>> {
        let mut out = Vec::new();
        let mut clauses = vec![node.clone()];
        clauses.extend(node.children().filter(|n| kind(n) == Some(N::ElseIfClause)));
        for clause in clauses {
            let ty = clause
                .children()
                .find(|n| Expr::can_cast(n.kind()))
                .and_then(|n| self.type_of(&n));
            let truth = ty.as_ref().and_then(|t| {
                if t.truthy() == PhpType::Never {
                    Some(false)
                } else if t.falsey() == PhpType::Never {
                    Some(true)
                } else {
                    None
                }
            });
            if truth != Some(false) {
                out.push(statements(&clause));
            }
            if truth == Some(true) {
                return out;
            }
        }
        out.push(
            node.children()
                .find(|n| kind(n) == Some(N::ElseClause))
                .map_or_else(Vec::new, |n| statements(&n)),
        );
        out
    }
    fn infinite_recursion(&mut self, node: &PhpSyntaxNode) {
        if node.text_range().len() > TextSize::from(64 * 1024) {
            return;
        }
        // Recovery can record a missing delimiter without creating an Error
        // node. Such a partial callable cannot establish a recursion proof.
        let Some(parse) = self.db.parse(self.path) else {
            return;
        };
        if parse.errors().iter().any(|error| {
            error.range.start() <= node.text_range().end()
                && error.range.end() >= node.text_range().start()
        }) {
            return;
        }
        let Some(function) = FunctionLike::cast(node.clone()) else {
            return;
        };
        let Some(body) = function.body() else {
            return;
        };
        let Some(name) = function.name() else {
            return;
        };
        if own_descendants(body.syntax()).any(|n| {
            matches!(
                kind(&n),
                Some(N::YieldExpr | N::YieldFromExpr | N::GotoStmt | N::LabelStmt | N::TryStmt)
            )
        }) {
            return;
        }
        let location = Location {
            path: self.path.to_owned(),
            range: name.syntax().text_range(),
        };
        let result = self.recursion_sequence(&statements(body.syntax()), &location, 0);
        if result == RECURSE {
            self.problem(
                INFINITE_RECURSION,
                name.syntax().text_range(),
                "Every normal path calls this same physical callable again before returning".into(),
            );
        }
    }
    fn recursion_sequence(
        &mut self,
        nodes: &[PhpSyntaxNode],
        location: &Location,
        depth: usize,
    ) -> u8 {
        if depth > 64 || self.options.cancelled() {
            return UNKNOWN;
        }
        let mut paths = NORMAL;
        for node in nodes {
            if paths & NORMAL == 0 {
                break;
            }
            paths = (paths & !NORMAL) | self.recursion_statement(node, location, depth + 1);
        }
        paths
    }
    fn recursion_statement(
        &mut self,
        node: &PhpSyntaxNode,
        location: &Location,
        depth: usize,
    ) -> u8 {
        match kind(node) {
            Some(N::Block | N::AltBlock) => {
                self.recursion_sequence(&statements(node), location, depth)
            }
            Some(N::IfStmt) => {
                if node
                    .children()
                    .filter(|n| Expr::can_cast(n.kind()))
                    .any(|n| !simple_condition(&n))
                {
                    return UNKNOWN;
                }
                for clause in node.children().filter(|n| kind(n) == Some(N::ElseIfClause)) {
                    if clause
                        .children()
                        .filter(|n| Expr::can_cast(n.kind()))
                        .any(|n| !simple_condition(&n))
                    {
                        return UNKNOWN;
                    }
                }
                self.probable_branches(node)
                    .iter()
                    .fold(0, |state, branch| {
                        state | self.recursion_sequence(branch, location, depth)
                    })
            }
            Some(N::ReturnStmt) => node.first_child().map_or(ESCAPE, |expr| {
                if self.proven_self_call(&expr, location) {
                    RECURSE
                } else {
                    ESCAPE
                }
            }),
            Some(N::ExprStmt) => node.first_child().map_or(NORMAL, |expr| {
                if self.proven_self_call(&expr, location) {
                    RECURSE
                } else if simple_value(&expr) {
                    NORMAL
                } else {
                    UNKNOWN
                }
            }),
            Some(N::EmptyStmt) => NORMAL,
            _ => UNKNOWN,
        }
    }
    fn proven_self_call(&mut self, node: &PhpSyntaxNode, location: &Location) -> bool {
        if !matches!(
            kind(node),
            Some(N::FuncCall | N::MethodCall | N::StaticCall)
        ) {
            return false;
        }
        let Some(callee) = self.callee(node) else {
            return false;
        };
        if callee.location != *location {
            return false;
        }
        if kind(node) == Some(N::FuncCall) {
            let Some(call) = ast::FuncCall::cast(node.clone()) else {
                return false;
            };
            let Some(name) = call.name() else {
                return false;
            };
            let candidates = self
                .names(node)
                .resolve_function_or_constant(&name_text(name.syntax()), NameRole::Function);
            let Some(function) = self.db.first_function(&candidates) else {
                return false;
            };
            if self
                .db
                .source()
                .function_files(&function.fqn)
                .iter()
                .any(|p| p != self.path)
            {
                return false;
            }
            if self.db.file_model(self.path).is_none_or(|m| {
                m.functions
                    .iter()
                    .filter(|f| f.fqn.eq_ignore_ascii_case(&function.fqn))
                    .count()
                    != 1
            }) {
                return false;
            }
        } else {
            let Some(class) = self.enclosing_class(node) else {
                return false;
            };
            if !matches!(class.kind, ClassKind::Class | ClassKind::Enum) {
                return false;
            }
            let Some(method) = class.methods.iter().find(|m| m.location == *location) else {
                return false;
            };
            let written = node
                .first_child()
                .map(|n| n.text().to_string())
                .unwrap_or_default();
            if kind(node) == Some(N::MethodCall)
                && (written.trim() != "$this"
                    || !(class.is_final
                        || method.is_final
                        || method.visibility == Visibility::Private))
            {
                return false;
            }
            if kind(node) == Some(N::StaticCall)
                && !(written.trim().eq_ignore_ascii_case("self")
                    || class.is_final
                    || method.is_final)
            {
                return false;
            }
            if self
                .db
                .class_declaration_files(&class.fqn)
                .iter()
                .any(|p| p != self.path)
            {
                return false;
            }
            if class
                .methods
                .iter()
                .filter(|m| m.name.eq_ignore_ascii_case(&method.name))
                .count()
                != 1
                || self.db.file_model(self.path).is_none_or(|m| {
                    m.classes
                        .iter()
                        .filter(|c| c.fqn.eq_ignore_ascii_case(&class.fqn))
                        .count()
                        != 1
                })
            {
                return false;
            }
        }
        let Some(signature) = self.signature(location) else {
            return false;
        };
        let Some(args) = node.children().find_map(ast::ArgList::cast) else {
            return false;
        };
        if args.is_first_class_callable() || args.is_partial_application() {
            return false;
        }
        let actual: Vec<_> = args.args().collect();
        if actual.len() > signature.params.len()
            || actual.len()
                < signature
                    .params
                    .iter()
                    .filter(|p| !p.has_default && !p.variadic)
                    .count()
        {
            return false;
        }
        for (arg, param) in actual.iter().zip(&signature.params) {
            if arg.is_spread() || arg.name().is_some() || param.by_ref || param.variadic {
                return false;
            }
            let Some(value) = arg.value() else {
                return false;
            };
            if !simple_value(value.syntax()) {
                return false;
            }
            if let Some(target) = &param.ty {
                let Some(actual) = self.type_of(value.syntax()) else {
                    return false;
                };
                if scalar_compatible(&actual, target) != Some(true)
                    && (actual.is_mixed() || actual != *target)
                {
                    return false;
                }
            }
        }
        true
    }
}
fn statements(node: &PhpSyntaxNode) -> Vec<PhpSyntaxNode> {
    node.children()
        .filter(|n| Stmt::can_cast(n.kind()))
        .collect()
}
fn simple_value(node: &PhpSyntaxNode) -> bool {
    match kind(node) {
        Some(N::Variable | N::Literal) => true,
        Some(N::ArrayExpr) => ast::ArrayExpr::cast(node.clone()).is_some_and(|a| {
            a.items().all(|i| {
                i.key().is_none_or(|e| simple_value(e.syntax()))
                    && i.value().is_some_and(|e| simple_value(e.syntax()))
                    && !i.syntax().text().to_string().contains('&')
                    && !i.syntax().text().to_string().contains("...")
            })
        }),
        Some(N::ConstFetch) => matches!(
            node.text().to_string().trim().to_ascii_lowercase().as_str(),
            "true" | "false" | "null"
        ),
        Some(N::ParenExpr) => node.first_child().is_some_and(|n| simple_value(&n)),
        _ => false,
    }
}
fn simple_condition(node: &PhpSyntaxNode) -> bool {
    if kind(node) == Some(N::ParenExpr) {
        return node.first_child().is_some_and(|n| simple_condition(&n));
    }
    simple_value(node)
        || ast::BinaryExpr::cast(node.clone()).is_some_and(|b| {
            b.op().is_some_and(|op| matches!(op.text(), "===" | "!=="))
                && b.lhs().is_some_and(|e| simple_value(e.syntax()))
                && b.rhs().is_some_and(|e| simple_value(e.syntax()))
        })
}
fn coalesce(node: &PhpSyntaxNode) -> bool {
    ast::BinaryExpr::cast(node.clone())
        .and_then(|b| b.op())
        .is_some_and(|op| op.text() == "??")
}
fn definitely_non_iterable(ty: &PhpType) -> bool {
    match ty {
        PhpType::Union(v) => !v.is_empty() && v.iter().all(definitely_non_iterable),
        PhpType::Null
        | PhpType::Void
        | PhpType::Bool
        | PhpType::True
        | PhpType::False
        | PhpType::Int
        | PhpType::IntLiteral(_)
        | PhpType::IntRange { .. }
        | PhpType::Float
        | PhpType::FloatLiteral(_)
        | PhpType::String
        | PhpType::StringLiteral(_)
        | PhpType::NonEmptyString
        | PhpType::NonFalsyString
        | PhpType::ClassString(_)
        | PhpType::Resource => true,
        _ => false,
    }
}
fn family(t: &PhpType) -> Option<u8> {
    Some(match t.base_type() {
        PhpType::Null => 0,
        PhpType::Bool | PhpType::True | PhpType::False => 1,
        PhpType::Int => 2,
        PhpType::Float => 3,
        PhpType::String | PhpType::ClassString(_) => 4,
        PhpType::Array { .. } | PhpType::Shape(_) | PhpType::Collection(_) => 5,
        PhpType::Resource => 6,
        _ => return None,
    })
}
fn incompatible(a: &PhpType, b: &PhpType, strict: bool) -> bool {
    if let PhpType::Union(items) = a {
        return !items.is_empty() && items.iter().all(|a| incompatible(a, b, strict));
    }
    if let PhpType::Union(items) = b {
        return !items.is_empty() && items.iter().all(|b| incompatible(a, b, strict));
    }
    if strict {
        if let (Some(a), Some(b)) = (family(a), family(b)) {
            if a != b {
                return true;
            }
        }
        scalar_disjoint(a, b) == Some(true)
    } else {
        matches!(
            (family(a), family(b)),
            (Some(5), Some(2..=4)) | (Some(2..=4), Some(5))
        )
    }
}
fn intentional_fallthrough(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    !lower.contains("not fall")
        && [
            "fall through",
            "falls through",
            "fallthrough",
            "fall-through",
            "no break",
        ]
        .iter()
        .any(|s| lower.contains(s))
}
#[cfg(test)]
#[path = "probable_bugs_tests.rs"]
mod tests;

#[path = "probable_bugs_pcre.rs"]
mod pcre;
#[path = "pcre2_ffi.rs"]
mod pcre2_ffi;
impl Cx<'_> {
    fn invalid_preg(&mut self, node: &PhpSyntaxNode) {
        let Some(call) = ast::FuncCall::cast(node.clone()) else {
            return;
        };
        let Some(name) = call.name() else {
            return;
        };
        let candidates = self
            .names(node)
            .resolve_function_or_constant(&name_text(name.syntax()), NameRole::Function);
        let supported = [
            "preg_match",
            "preg_match_all",
            "preg_replace",
            "preg_replace_callback",
            "preg_replace_callback_array",
            "preg_split",
            "preg_grep",
            "preg_filter",
        ];
        let mut builtin = None;
        for candidate in candidates {
            if let Some(function) = self.db.function(&candidate) {
                if supported
                    .iter()
                    .any(|n| function.fqn.eq_ignore_ascii_case(n))
                    && self.db.source().origin(&function.location.path)
                        == Some(rustphp_semantic::php::db::SymbolScope::Runtime)
                {
                    builtin = Some(function.fqn.to_ascii_lowercase());
                }
                break;
            }
            if supported.iter().any(|n| candidate.eq_ignore_ascii_case(n)) {
                builtin = Some(candidate.to_ascii_lowercase());
                break;
            }
        }
        let Some(builtin) = builtin else {
            return;
        };
        let Some(args) = call.args() else {
            return;
        };
        let arguments: Vec<_> = args.args().collect();
        if arguments.iter().any(|a| a.is_spread()) {
            return;
        }
        let argument = arguments
            .iter()
            .find(|a| {
                a.name().is_some_and(|n| {
                    matches!(n.name().as_str(), "pattern" | "pattern_callback_array")
                })
            })
            .or_else(|| arguments.first().filter(|a| a.name().is_none()));
        let Some(value) = argument.and_then(|a| a.value()) else {
            return;
        };
        let mut patterns = Vec::new();
        if let Some(array) = ast::ArrayExpr::cast(value.syntax().clone()) {
            if !matches!(
                builtin.as_str(),
                "preg_replace"
                    | "preg_replace_callback"
                    | "preg_replace_callback_array"
                    | "preg_filter"
            ) {
                return;
            }
            for item in array.items().take(64) {
                if let Some(v) = if builtin == "preg_replace_callback_array" {
                    item.key()
                } else {
                    item.value()
                } {
                    patterns.push(v.syntax().clone());
                }
            }
        } else {
            patterns.push(value.syntax().clone());
        }
        for pattern_node in patterns {
            if self.options.cancelled() {
                return;
            }
            let Some(PhpType::StringLiteral(pattern)) = self.value_type(&pattern_node) else {
                continue;
            };
            // Constant type facts supply decoding for aliases/concatenations;
            // quoted literals additionally use the strict native byte decoder.
            let pattern = match strict_pattern_literal(self.text, &pattern_node) {
                Some(Ok(text)) => text,
                Some(Err(_)) => continue,
                None => pattern,
            };
            if let Some(message) = pcre::invalid(&pattern, self.options.level()) {
                self.problem(INVALID_PREG_PATTERN, pattern_node.text_range(), message);
            }
        }
    }
}
fn strict_pattern_literal(source: &str, node: &PhpSyntaxNode) -> Option<Result<String, String>> {
    let raw = node.text().to_string();
    let trimmed = raw.trim();
    let quote = trimmed.as_bytes().first().copied()?;
    if !matches!(quote, b'\'' | b'"') || trimmed.as_bytes().last() != Some(&quote) {
        return None;
    }
    let start =
        node.text_range().start() + TextSize::from((raw.len() - raw.trim_start().len() + 1) as u32);
    let end = start + TextSize::from((trimmed.len() - 2) as u32);
    let injection = super::injections::PhpInjection {
        literal: node.text_range(),
        content: TextRange::new(start, end),
        language: "regex".into(),
        verbose: false,
        interpolations: Vec::new(),
        kind: if quote == b'\'' {
            super::injections::LiteralKind::Single
        } else {
            super::injections::LiteralKind::Double
        },
        heredoc_indent: 0,
    };
    Some(
        super::injections::decode_runtime(source, &injection).and_then(|f| {
            if f.holes.is_empty() {
                Ok(f.text)
            } else {
                Err("Dynamic pattern".into())
            }
        }),
    )
}

fn mixed_node(node: &PhpSyntaxNode) -> bool {
    if kind(node) == Some(N::TernaryExpr) {
        node.children().any(|n| coalesce(&n))
    } else {
        coalesce(node) && node.children().any(|n| kind(&n) == Some(N::TernaryExpr))
    }
}

fn iteration_can_enter(ty: &PhpType) -> bool {
    match ty {
        PhpType::Union(items) => items.iter().any(iteration_can_enter),
        PhpType::Array { .. } | PhpType::Shape(_) | PhpType::Collection(_) => {
            ty.truthy() != PhpType::Never
        }
        _ => !definitely_non_iterable(ty) && *ty != PhpType::Never,
    }
}

//! Metadata of the native PHP inspections: id, group, default severity and
//! HTML description, as the profile editor and Inspect Code show them, and
//! the "rustphp default" / "Strict" profile presets.

use crate::inspections::infrastructure::Inspection;
use rustphp_core::Severity::{self, Error, Warning, WeakWarning};
use rustphp_settings::inspection_profiles::{Profile, Rule};

macro_rules! php {
    ($id:literal, $name:literal, $group:literal, $severity:expr, $html:literal) => {
        Inspection {
            id: $id,
            name: $name,
            group: $group,
            default_severity: $severity,
            description_html: $html,
            cleanup: false,
            options: &[],
        }
    };
}

pub const UNDEFINED_CLASS: &str = "PhpUndefinedClassInspection";
pub const CLASS_NAME_CASE: &str = "PhpClassNameCaseInspection";
pub const UNDEFINED_FUNCTION: &str = "PhpUndefinedFunctionInspection";
pub const UNDEFINED_CONSTANT: &str = "PhpUndefinedConstantInspection";
pub const UNDEFINED_METHOD: &str = "PhpUndefinedMethodInspection";
pub const UNDEFINED_FIELD: &str = "PhpUndefinedFieldInspection";
pub const UNDEFINED_VARIABLE: &str = "PhpUndefinedVariableInspection";
pub const MULTIPLE_CLASS_DECLARATIONS: &str = "PhpMultipleClassDeclarationsInspection";
pub const ARGUMENT_COUNT: &str = "PhpParamsInspection";
pub const VOID_RESULT_USED: &str = "PhpVoidFunctionResultUsedInspection";
pub const NEVER_RETURNS: &str = "PhpNeverTypedFunctionReturnInspection";
pub const MISSING_RETURN: &str = "PhpMissingReturnStatementInspection";
pub const ABSTRACT_NOT_IMPLEMENTED: &str = "PhpClassMustBeAbstractInspection";
pub const ABSTRACT_INSTANTIATION: &str = "PhpAbstractInstantiationInspection";
pub const FINAL_CLASS_EXTENSION: &str = "PhpFinalClassExtensionInspection";
pub const FINAL_METHOD_OVERRIDE: &str = "PhpFinalMethodOverrideInspection";
pub const VISIBILITY_WEAKENING: &str = "PhpVisibilityWeakeningInspection";
pub const DUPLICATE_MEMBER: &str = "PhpDuplicateMemberInspection";
pub const ENUM_PROPERTY: &str = "PhpEnumPropertyInspection";
pub const PROMOTION_OUTSIDE_CONSTRUCTOR: &str = "PhpPromotionOutsideConstructorInspection";
pub const OVERRIDE_WITHOUT_PARENT: &str = "PhpOverrideWithoutParentInspection";
pub const UNREACHABLE: &str = "PhpUnreachableStatementInspection";
pub const ASSIGNMENT_IN_CONDITION: &str = "PhpAssignmentInConditionInspection";
pub const LOOSE_COMPARISON: &str = "PhpLooseComparisonInspection";
pub const DIVISION_BY_ZERO: &str = "PhpDivisionByZeroInspection";
pub const THIS_IN_STATIC: &str = "PhpThisInStaticContextInspection";
pub const NON_EXHAUSTIVE_MATCH: &str = "PhpNonExhaustiveMatchInspection";
pub const PRINTF_ARGUMENTS: &str = "PhpPrintfArgumentCountInspection";
pub const NEW_RESULT_UNUSED: &str = "PhpNewResultUnusedInspection";
pub const UNUSED_IMPORT: &str = "PhpUnusedAliasInspection";
pub const UNUSED_PRIVATE_METHOD: &str = "PhpUnusedPrivateMethodInspection";
pub const UNUSED_PRIVATE_FIELD: &str = "PhpUnusedPrivateFieldInspection";
pub const UNUSED_PRIVATE_CONSTANT: &str = "PhpUnusedPrivateConstantInspection";
pub const UNUSED_LOCAL: &str = "PhpUnusedLocalVariableInspection";
pub const UNUSED_PARAMETER: &str = "PhpUnusedParameterInspection";
pub const UNUSED_CLOSURE_USE: &str = "PhpUnusedClosureUseInspection";

const UNDEFINED: &str = "PHP|Undefined symbols";
const TYPES: &str = "PHP|Type compatibility";
const OOP: &str = "PHP|Declaration and OOP";
const FLOW: &str = "PHP|Control flow and probable bugs";
const UNUSED: &str = "PHP|Unused code";

pub static PHP_REGISTRY: &[Inspection] = &[
    php!("PhpUndefinedClassInspection", "Undefined class", "PHP|Undefined symbols", Warning,
        "<p>Reports a class, interface, trait or enum name that resolves (through the namespace and <code>use</code> imports) to nothing the project, its Composer packages, the include path or the enabled runtime extensions declare.</p><p><code>Foo::class</code> and attribute names are not reported.</p>"),
    php!("PhpClassNameCaseInspection", "Class name case mismatch", "PHP|Undefined symbols", WeakWarning,
        "<p>Reports a class name written with a different case than its declaration. PHP class names are case-insensitive, but autoloaders on case-sensitive file systems are not.</p>"),
    php!("PhpUndefinedFunctionInspection", "Undefined function", "PHP|Undefined symbols", Warning,
        "<p>Reports a call to a function no file or enabled extension declares. Calls guarded by <code>function_exists()</code> are not reported.</p>"),
    php!("PhpUndefinedConstantInspection", "Undefined constant", "PHP|Undefined symbols", Warning,
        "<p>Reports a constant no <code>const</code>, <code>define()</code> or enabled extension declares. Uses guarded by <code>defined()</code> are not reported.</p>"),
    php!("PhpUndefinedMethodInspection", "Undefined method", "PHP|Undefined symbols", Warning,
        "<p>Reports a method call on a value of a known class type when neither the class, its parents and traits, nor <code>@method</code>/<code>@mixin</code> declare the method and no <code>__call</code>/<code>__callStatic</code> handles it.</p>"),
    php!("PhpUndefinedFieldInspection", "Undefined field", "PHP|Undefined symbols", Warning,
        "<p>Reports reading a property of a value of a known class type that the class hierarchy does not declare (also through <code>@property</code>), when no <code>__get</code> handles it.</p>"),
    php!("PhpUndefinedVariableInspection", "Undefined variable", "PHP|Undefined symbols", Error,
        "<p>Reports a variable that is read in a function but never assigned, passed in, imported with <code>use</code>/<code>global</code>/<code>static</code> or created by reference there. Functions using <code>extract()</code>, <code>$$name</code>, <code>include</code> or <code>get_defined_vars()</code> are skipped.</p>"),
    php!("PhpMultipleClassDeclarationsInspection", "Multiple class declarations", "PHP|Undefined symbols", WeakWarning,
        "<p>Reports a project class whose name another project file declares as well; navigation and analysis may pick either.</p>"),
    php!("PhpParamsInspection", "Invalid argument count", "PHP|Type compatibility", Error,
        "<p>Reports a call that passes fewer arguments than the function, method or constructor requires.</p>"),
    php!("PhpVoidFunctionResultUsedInspection", "'void' function result used", "PHP|Type compatibility", Warning,
        "<p>Reports using the result of a call to a function declared <code>: void</code>; it is always <code>null</code>.</p>"),
    php!("PhpNeverTypedFunctionReturnInspection", "'never' function returns", "PHP|Type compatibility", Error,
        "<p>Reports a <code>return</code> in a function declared <code>: never</code>, which must throw or exit.</p>"),
    php!("PhpMissingReturnStatementInspection", "Missing return statement", "PHP|Control flow and probable bugs", Error,
        "<p>Reports a function with a declared return type (other than <code>void</code>, <code>never</code>, <code>mixed</code> or a nullable type) whose body neither returns a value nor ends by throwing or exiting.</p>"),
    php!("PhpClassMustBeAbstractInspection", "Abstract methods not implemented", "PHP|Declaration and OOP", Error,
        "<p>Reports a concrete class or enum that does not implement an abstract method of a parent class or a method of an interface it implements.</p><p>Quick-fix: make the class abstract.</p>"),
    php!("PhpAbstractInstantiationInspection", "Instantiation of an abstract class or interface", "PHP|Declaration and OOP", Error,
        "<p>Reports <code>new</code> of an abstract class, an interface, a trait or an enum.</p>"),
    php!("PhpFinalClassExtensionInspection", "Final class extended", "PHP|Declaration and OOP", Error,
        "<p>Reports a class extending a <code>final</code> class.</p>"),
    php!("PhpFinalMethodOverrideInspection", "Final method overridden", "PHP|Declaration and OOP", Error,
        "<p>Reports a method overriding a <code>final</code> method of a parent class.</p>"),
    php!("PhpVisibilityWeakeningInspection", "Weaker visibility of an overriding method", "PHP|Declaration and OOP", Error,
        "<p>Reports an overriding method with a more restrictive visibility than the method it overrides (for example <code>protected</code> over <code>public</code>).</p>"),
    php!("PhpDuplicateMemberInspection", "Duplicate member", "PHP|Declaration and OOP", Error,
        "<p>Reports a method, property or constant declared twice in one class.</p>"),
    php!("PhpEnumPropertyInspection", "Property in enum", "PHP|Declaration and OOP", Error,
        "<p>Reports a property declared in an enum; enums may not have properties.</p>"),
    php!("PhpPromotionOutsideConstructorInspection", "Constructor promotion outside a constructor", "PHP|Declaration and OOP", Error,
        "<p>Reports a promoted parameter (with a visibility or <code>readonly</code> modifier) outside <code>__construct</code>.</p>"),
    php!("PhpOverrideWithoutParentInspection", "#[\\Override] without a parent method", "PHP|Declaration and OOP", Error,
        "<p>Reports a method marked <code>#[\\Override]</code> when no parent class, interface or trait declares a method of that name.</p>"),
    php!("PhpUnreachableStatementInspection", "Unreachable statement", "PHP|Control flow and probable bugs", Warning,
        "<p>Reports a statement after <code>return</code>, <code>throw</code>, <code>break</code>, <code>continue</code>, <code>exit</code> or <code>goto</code> in the same block.</p>"),
    php!("PhpAssignmentInConditionInspection", "Assignment in condition", "PHP|Control flow and probable bugs", WeakWarning,
        "<p>Reports <code>if ($a = …)</code>, which is often a mistyped comparison. Off in the \"rustphp default\" preset.</p>"),
    php!("PhpLooseComparisonInspection", "Loose comparison ('==' instead of '===')", "PHP|Control flow and probable bugs", WeakWarning,
        "<p>Reports <code>==</code> and <code>!=</code>, which compare after type juggling. Quick-fix: use <code>===</code>/<code>!==</code>. Off in the \"rustphp default\" preset.</p>"),
    php!("PhpDivisionByZeroInspection", "Division by zero", "PHP|Control flow and probable bugs", Warning,
        "<p>Reports <code>/ 0</code>, <code>% 0</code> and <code>intdiv(…, 0)</code> with a literal zero.</p>"),
    php!("PhpThisInStaticContextInspection", "'$this' in a static context", "PHP|Control flow and probable bugs", Error,
        "<p>Reports <code>$this</code> in a static method or outside a class.</p>"),
    php!("PhpNonExhaustiveMatchInspection", "Non-exhaustive match on an enum", "PHP|Control flow and probable bugs", Warning,
        "<p>Reports a <code>match</code> over an enum value without a <code>default</code> arm that does not list every case. An unmatched value throws <code>UnhandledMatchError</code>. Quick-fix: add the missing arms.</p>"),
    php!("PhpPrintfArgumentCountInspection", "printf()/sprintf() argument count", "PHP|Control flow and probable bugs", Warning,
        "<p>Reports a <code>printf</code>/<code>sprintf</code>/<code>fprintf</code> call whose literal format string needs a different number of arguments than are passed.</p>"),
    php!("PhpNewResultUnusedInspection", "Result of 'new' unused", "PHP|Control flow and probable bugs", WeakWarning,
        "<p>Reports a <code>new</code> expression whose object is discarded.</p>"),
    php!("PhpUnusedAliasInspection", "Unused import", "PHP|Unused code", WeakWarning,
        "<p>Reports a <code>use</code> import whose name the file does not use (code, PHPDoc or attributes). Quick-fix: remove the import.</p>"),
    php!("PhpUnusedPrivateMethodInspection", "Unused private method", "PHP|Unused code", WeakWarning,
        "<p>Reports a private method its class never calls (also not through a string callable).</p>"),
    php!("PhpUnusedPrivateFieldInspection", "Unused private property", "PHP|Unused code", WeakWarning,
        "<p>Reports a private property its class never reads or writes.</p>"),
    php!("PhpUnusedPrivateConstantInspection", "Unused private constant", "PHP|Unused code", WeakWarning,
        "<p>Reports a private class constant its class never uses.</p>"),
    php!("PhpUnusedLocalVariableInspection", "Unused local variable", "PHP|Unused code", WeakWarning,
        "<p>Reports a local variable that is assigned but never read.</p>"),
    php!("PhpUnusedParameterInspection", "Unused parameter", "PHP|Unused code", WeakWarning,
        "<p>Reports a parameter of a function, closure or private method that the body never reads. Methods that may implement a contract (public and protected ones) are not reported.</p>"),
    php!("PhpUnusedClosureUseInspection", "Unused closure 'use' variable", "PHP|Unused code", WeakWarning,
        "<p>Reports a variable imported with <code>use (…)</code> that the closure never reads.</p>"),
];

/// The group names, for profile presets.
pub const GROUPS: [&str; 5] = [UNDEFINED, TYPES, OOP, FLOW, UNUSED];

/// Inspections the "rustphp default" preset disables (noisy on purpose).
const OFF_BY_DEFAULT: &[&str] = &[LOOSE_COMPARISON, ASSIGNMENT_IN_CONDITION];

/// Whether an inspection runs when no profile rule mentions it.
pub fn enabled_by_default(id: &str) -> bool {
    !OFF_BY_DEFAULT.contains(&id)
}

/// "rustphp default": every PHP inspection at its default severity except
/// the opt-in ones. "Strict": everything on; warnings become errors and
/// weak warnings warnings.
pub fn profile_presets() -> Vec<Profile> {
    let default = Profile {
        name: "rustphp default".into(),
        parent: None,
        inspections: OFF_BY_DEFAULT
            .iter()
            .map(|id| {
                (
                    id.to_string(),
                    Rule {
                        enabled: false,
                        ..Default::default()
                    },
                )
            })
            .collect(),
    };
    let strict = Profile {
        name: "Strict".into(),
        parent: None,
        inspections: PHP_REGISTRY
            .iter()
            .map(|entry| {
                let severity = match entry.default_severity {
                    Severity::Warning => Some("Error"),
                    Severity::WeakWarning => Some("Warning"),
                    _ => None,
                };
                (
                    entry.id.to_string(),
                    Rule {
                        severity: severity.map(str::to_owned),
                        ..Default::default()
                    },
                )
            })
            .collect(),
    };
    vec![default, strict]
}

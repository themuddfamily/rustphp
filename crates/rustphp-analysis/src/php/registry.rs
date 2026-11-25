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

pub const METADATA_DIRECTIVE: &str = "rustphpMetaDirectiveInspection";
pub const UNDEFINED_CLASS: &str = "PhpUndefinedClassInspection";
pub const CLASS_NAME_CASE: &str = "PhpClassNameCaseInspection";
pub const UNDEFINED_FUNCTION: &str = "PhpUndefinedFunctionInspection";
pub const UNDEFINED_CONSTANT: &str = "PhpUndefinedConstantInspection";
pub const UNDEFINED_METHOD: &str = "PhpUndefinedMethodInspection";
pub const UNDEFINED_FIELD: &str = "PhpUndefinedFieldInspection";
pub const UNDEFINED_VARIABLE: &str = "PhpUndefinedVariableInspection";
pub const POSSIBLY_UNDEFINED_VARIABLE: &str = "PhpPossiblyUndefinedVariableInspection";
pub const UNDEFINED_GOTO_LABEL: &str = "PhpUndefinedGotoLabelInspection";
pub const UNDEFINED_NAMESPACE: &str = "PhpUndefinedNamespaceInspection";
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
pub const READONLY_PROPERTY: &str = "PhpReadonlyPropertyInspection";
pub const ENUM_CASE: &str = "PhpEnumCaseValueInspection";
pub const PROPERTY_HOOK: &str = "PhpPropertyHookInspection";
pub const ASYMMETRIC_VISIBILITY: &str = "PhpAsymmetricVisibilityInspection";
pub const TRAIT_COLLISION: &str = "PhpTraitMethodCollisionInspection";
pub const CONSTANT_OVERRIDE: &str = "PhpClassConstantOverrideInspection";
pub const ENUM_PROPERTY: &str = "PhpEnumPropertyInspection";
pub const PROMOTION_OUTSIDE_CONSTRUCTOR: &str = "PhpPromotionOutsideConstructorInspection";
pub const OVERRIDE_WITHOUT_PARENT: &str = "PhpOverrideWithoutParentInspection";
pub const UNREACHABLE: &str = "PhpUnreachableStatementInspection";
pub const FOREACH_NON_ITERABLE: &str = "PhpForeachNonIterableInspection";
pub const SWITCH_FALLTHROUGH: &str = "PhpSwitchFallthroughInspection";
pub const INFINITE_RECURSION: &str = "PhpInfiniteRecursionInspection";
pub const LOOP_VARIABLE_OVERWRITE: &str = "PhpLoopVariableOverwriteInspection";
pub const TERNARY_COALESCE_PRECEDENCE: &str = "PhpTernaryCoalescePrecedenceInspection";
pub const INCOMPATIBLE_COMPARISON: &str = "PhpIncompatibleComparisonInspection";
pub const UNUSED_MATCH_RESULT: &str = "PhpUnusedMatchResultInspection";
pub const INVALID_PREG_PATTERN: &str = "PhpPregPatternInspection";
pub const UNEXPECTED_RETURN_VALUE: &str = "PhpUnexpectedReturnValueInspection";
pub const UNEXPECTED_ARGUMENT_VALUE: &str = "PhpUnexpectedArgumentValueInspection";
pub const ASSIGNMENT_IN_CONDITION: &str = "PhpAssignmentInConditionInspection";
pub const LOOSE_COMPARISON: &str = "PhpLooseComparisonInspection";
pub const DIVISION_BY_ZERO: &str = "PhpDivisionByZeroInspection";
pub const THIS_IN_STATIC: &str = "PhpThisInStaticContextInspection";
pub const DYNAMIC_AS_STATIC_CALL: &str = "PhpDynamicAsStaticMethodCallInspection";
pub const STATIC_AS_DYNAMIC_CALL: &str = "PhpStaticAsDynamicMethodCallInspection";
pub const NON_EXHAUSTIVE_MATCH: &str = "PhpNonExhaustiveMatchInspection";
pub const PRINTF_ARGUMENTS: &str = "PhpPrintfArgumentCountInspection";
pub const NEW_RESULT_UNUSED: &str = "PhpNewResultUnusedInspection";
pub const PURE_RESULT_UNUSED: &str = "PhpPureResultUnusedInspection";
pub const IMMUTABLE_PROPERTY_WRITE: &str = "PhpImmutablePropertyWriteInspection";
pub const UNUSED_DECLARATION: &str = "PhpUnusedDeclarationInspection";
pub const UNUSED_IMPORT: &str = "PhpUnusedAliasInspection";
pub const UNUSED_PRIVATE_METHOD: &str = "PhpUnusedPrivateMethodInspection";
pub const UNUSED_PRIVATE_FIELD: &str = "PhpUnusedPrivateFieldInspection";
pub const UNUSED_PRIVATE_CONSTANT: &str = "PhpUnusedPrivateConstantInspection";
pub const UNUSED_LOCAL: &str = "PhpUnusedLocalVariableInspection";
pub const UNUSED_PARAMETER: &str = "PhpUnusedParameterInspection";
pub const UNUSED_CLOSURE_USE: &str = "PhpUnusedClosureUseInspection";

pub const ARGUMENT_TYPE: &str = "PhpArgumentTypeMismatchInspection";
pub const RETURN_TYPE: &str = "PhpIncompatibleReturnTypeInspection";
pub const PROPERTY_TYPE: &str = "PhpFieldAssignmentTypeMismatchInspection";
pub const UNDEFINED_OFFSET: &str = "PhpUndefinedArrayOffsetInspection";
pub const POSSIBLY_UNDEFINED_OFFSET: &str = "PhpPossiblyUndefinedArrayOffsetInspection";
pub const STRING_OFFSET: &str = "PhpIllegalStringOffsetInspection";
pub const ARRAY_KEY_TYPE: &str = "PhpIllegalArrayKeyTypeInspection";
pub const SIGNATURE_MISMATCH: &str = "PhpSignatureMismatchDuringInheritanceInspection";
pub const REDUNDANT_DOC: &str = "PhpRedundantDocCommentInspection";
pub const REDUNDANT_VAR_DOC: &str = "PhpRedundantVariableDocTypeInspection";
pub const REDUNDANT_CAST: &str = "PhpRedundantCastInspection";
pub const REDUNDANT_NULL_COALESCE: &str = "PhpRedundantNullCoalescingInspection";
pub const UNNECESSARY_FQN: &str = "PhpUnnecessaryFullyQualifiedNameInspection";
pub const UNNECESSARY_PARENTHESES: &str = "PhpUnnecessaryParenthesesInspection";
pub const REDUNDANT_ELSE: &str = "PhpRedundantElseInspection";
pub const ISSET_CHAIN: &str = "PhpIssetCanBeMergedInspection";
pub const ARRAY_PUSH_SINGLE: &str = "PhpArrayPushWithOneElementInspection";
pub const COUNT_IN_LOOP: &str = "PhpCountInLoopConditionInspection";
pub const IN_ARRAY_STRICT: &str = "PhpInArrayWithoutStrictInspection";
pub const NESTED_TERNARY: &str = "PhpNestedTernaryInspection";
pub const LANGUAGE_LEVEL: &str = "PhpLanguageLevelInspection";
pub const IMPLICIT_NULLABLE: &str = "PhpImplicitlyNullableParameterInspection";
pub const DOLLAR_BRACE_INTERPOLATION: &str = "PhpDeprecatedStringInterpolationInspection";
pub const DYNAMIC_PROPERTY: &str = "PhpDynamicPropertyInspection";
pub const REMOVED_ELEMENT: &str = "PhpRemovedFunctionInspection";
pub const UNAVAILABLE_ELEMENT: &str = "PhpElementNotAvailableInLanguageLevelInspection";
pub const DEPRECATED_SYNTAX: &str = "PhpDeprecatedSyntaxInspection";
pub const REMOVED_SYNTAX: &str = "PhpRemovedSyntaxInspection";
pub const OPTIONAL_BEFORE_REQUIRED: &str = "PhpOptionalBeforeRequiredParametersInspection";
pub const DEPRECATED: &str = "PhpDeprecationInspection";
pub const INTERNAL_USAGE: &str = "PhpInternalEntityUsedInspection";
pub const MISSING_DOC: &str = "PhpMissingDocCommentInspection";
pub const DOC_SIGNATURE_MISMATCH: &str = "PhpDocSignatureInspection";
pub const DOC_UNRESOLVED_TYPE: &str = "PhpUndefinedClassInPhpDocInspection";
pub const TEMPLATE_VARIANCE: &str = "PhpTemplateVarianceInspection";
pub const DOC_INVALID_TAG: &str = "PhpDocInvalidTagInspection";
pub const UNHANDLED_EXCEPTION: &str = "PhpUnhandledExceptionInspection";
pub const NAMING_CONVENTION: &str = "PhpPsrNamingConventionInspection";
pub const LONG_ARRAY_SYNTAX: &str = "PhpLongArraySyntaxInspection";
pub const MISSING_STRICT_TYPES: &str = "PhpMissingStrictTypesDeclarationInspection";
pub const UNNECESSARY_SEMICOLON: &str = "PhpUnnecessarySemicolonInspection";
pub const CLOSING_TAG: &str = "PhpClosingTagAtEndOfFileInspection";
pub const YODA_CONDITION: &str = "PhpYodaConditionInspection";
pub const MULTIPLE_CLASSES_IN_FILE: &str = "PhpMultipleClassesInFileInspection";
pub const PSR4_MISMATCH: &str = "PhpPsr4MismatchInspection";
/// Quick-fix title prefix; the UI revalidates the move before previewing it.
pub const MOVE_PSR4_FILE_PREFIX: &str = "Move file to ";
pub const COMPOSER_EXTENSION: &str = "PhpComposerExtensionStubsInspection";
pub const COMPOSER_DEV_DEPENDENCY: &str = "PhpComposerDevDependencyUsageInspection";
pub const COMPOSER_UNDECLARED: &str = "PhpComposerUndeclaredDependencyInspection";
pub const COMPOSER_LOCK_SYNC: &str = "ComposerLockOutOfSyncInspection";
pub const COMPOSER_UNUSED: &str = "ComposerUnusedDependencyInspection";
pub const COMPOSER_NOT_INSTALLED: &str = "ComposerPackageNotInstalledInspection";
pub const SECURITY_EVAL: &str = "PhpSecurityEvalInspection";
pub const SECURITY_UNSERIALIZE: &str = "PhpSecurityUnserializeInspection";
pub const SECURITY_SHELL: &str = "PhpSecurityShellInjectionInspection";
pub const SECURITY_EXTRACT: &str = "PhpSecurityExtractInspection";
pub const SECURITY_SQL: &str = "PhpSecuritySqlInjectionInspection";
pub const SECURITY_WEAK_HASH: &str = "PhpSecurityWeakPasswordHashInspection";
pub const SECURITY_RANDOM: &str = "PhpSecurityInsecureRandomInspection";
pub const SECURITY_TLS: &str = "PhpSecurityTlsVerificationInspection";
pub const SECURITY_SECRET: &str = "PhpSecurityHardcodedSecretInspection";

const UNDEFINED: &str = "PHP|Undefined symbols";
const TYPES: &str = "PHP|Type compatibility";
const OOP: &str = "PHP|Declaration and OOP";
const FLOW: &str = "PHP|Control flow and probable bugs";
const UNUSED: &str = "PHP|Unused code";

pub static PHP_REGISTRY: &[Inspection] = &[
    php!("rustphpMetaDirectiveInspection", "Invalid reference-ide metadata directive", "PHP|Metadata", Warning,
        "<p>Reports unsupported directive shapes and argument indexes in <code>.reference-ide.meta.php</code> without executing the file. Only calls in the <code>reference-ide_META</code> namespace are checked.</p>"),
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
        "<p>Reports a variable read before a binding is established in its current function context. Quiet reads and unresolved dynamic symbol-table effects are treated conservatively.</p>"),
    php!("PhpPossiblyUndefinedVariableInspection", "Possibly undefined variable", "PHP|Undefined symbols", Warning,
        "<p>Reports a variable read whose binding is established on only some incoming control-flow paths.</p>"),
    php!("PhpUndefinedNamespaceInspection", "Undefined namespace", "PHP|Undefined symbols", Warning,
        "<p>Reports a namespace reference absent from the indexed declarations and current editor overlays.</p>"),
    php!("PhpUndefinedGotoLabelInspection", "Undefined goto label", "PHP|Undefined symbols", Error,
        "<p>Reports a goto whose case-sensitive target label is absent from the same file and function context.</p>"),
    php!("PhpMultipleClassDeclarationsInspection", "Multiple class declarations", "PHP|Undefined symbols", WeakWarning,
        "<p>Reports a project class whose name another project file declares as well; navigation and analysis may pick either.</p>"),
    php!("PhpParamsInspection", "Invalid argument count", "PHP|Type compatibility", Error,
        "<p>Reports a call that passes fewer arguments than the function, method or constructor requires.</p>"),
    php!("PhpVoidFunctionResultUsedInspection", "'void' function result used", "PHP|Type compatibility", Warning,
        "<p>Reports using the result of a call to a function declared <code>: void</code>; it is always <code>null</code>.</p>"),
    php!("PhpNeverTypedFunctionReturnInspection", "'never' function returns", "PHP|Type compatibility", Error,
        "<p>Reports a <code>return</code> in a function declared <code>: never</code>, which must throw or exit.</p>"),
    php!("PhpForeachNonIterableInspection", "foreach over a non-iterable value", "PHP|Control flow and probable bugs", Warning,
        "<p>Reports foreach over a value whose known runtime alternatives are all non-iterable scalar types.</p>"),
    php!("PhpSwitchFallthroughInspection", "Implicit switch fall-through", "PHP|Control flow and probable bugs", Warning,
        "<p>Reports a nonempty switch case that reaches the next case without a terminating statement or an intentional fall-through comment.</p>"),
    php!("PhpInfiniteRecursionInspection", "Unconditional recursion", "PHP|Control flow and probable bugs", Warning,
        "<p>Reports a callable whose normal execution unconditionally reaches the same statically resolved callable without a base case.</p>"),
    php!("PhpLoopVariableOverwriteInspection", "Loop variable overwritten", "PHP|Control flow and probable bugs", Warning,
        "<p>Reports a nested loop overwriting an outer loop variable that is still in use.</p>"),
    php!("PhpTernaryCoalescePrecedenceInspection", "Ambiguous ternary and null-coalescing precedence", "PHP|Control flow and probable bugs", WeakWarning,
        "<p>Reports mixed ternary and null-coalescing expressions whose unparenthesized grouping is easy to misread.</p>"),
    php!("PhpIncompatibleComparisonInspection", "Comparison of incompatible types", "PHP|Control flow and probable bugs", Warning,
        "<p>Reports comparisons whose reliably known operand types cannot be equal under the operator's PHP comparison rules.</p>"),
    php!("PhpUnusedMatchResultInspection", "Unused match result", "PHP|Control flow and probable bugs", WeakWarning,
        "<p>Reports a discarded match expression whose arms produce values without observable work.</p>"),
    php!("PhpPregPatternInspection", "Invalid regular expression pattern", "PHP|Control flow and probable bugs", Warning,
        "<p>Reports invalid constant preg patterns using PHP delimiter/modifier rules and PCRE2 syntax validation, without matching the pattern.</p>"),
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
    php!("PhpReadonlyPropertyInspection", "Invalid readonly property operation", "PHP|Declaration and OOP rules", Error,
        "<p>Reports writes or declarations that violate native PHP readonly property rules.</p>"),
    php!("PhpEnumCaseValueInspection", "Invalid enum case value", "PHP|Declaration and OOP rules", Error,
        "<p>Reports enum cases inconsistent with their backing type or with another proven case value.</p>"),
    php!("PhpPropertyHookInspection", "Invalid property hook", "PHP|Declaration and OOP rules", Error,
        "<p>Reports property hook declarations or overrides that violate PHP property contracts.</p>"),
    php!("PhpAsymmetricVisibilityInspection", "Invalid asymmetric property visibility", "PHP|Declaration and OOP rules", Error,
        "<p>Reports invalid property setter visibility or writes outside its allowed scope.</p>"),
    php!("PhpTraitMethodCollisionInspection", "Unresolved trait method collision", "PHP|Declaration and OOP rules", Error,
        "<p>Reports concrete trait methods whose composition has no resolving class override or trait adaptation.</p>"),
    php!("PhpClassConstantOverrideInspection", "Invalid class constant override", "PHP|Declaration and OOP rules", Error,
        "<p>Reports overriding constants with incompatible final, visibility or type contracts.</p>"),
    php!("PhpDuplicateMemberInspection", "Duplicate member", "PHP|Declaration and OOP", Error,
        "<p>Reports a method, property or constant declared twice in one class.</p>"),
    php!("PhpEnumPropertyInspection", "Property in enum", "PHP|Declaration and OOP", Error,
        "<p>Reports a property declared in an enum; enums may not have properties.</p>"),
    php!("PhpPromotionOutsideConstructorInspection", "Constructor promotion outside a constructor", "PHP|Declaration and OOP", Error,
        "<p>Reports a promoted parameter (with a visibility or <code>readonly</code> modifier) outside <code>__construct</code>.</p>"),
    php!("PhpOverrideWithoutParentInspection", "#[\\Override] without a parent method", "PHP|Declaration and OOP", Error,
        "<p>Reports a method marked <code>#[\\Override]</code> when no parent class, interface or trait declares a method of that name.</p>"),
    php!("PhpUnreachableStatementInspection", "Unreachable statement", "PHP|Control flow and probable bugs", Warning,
        "<p>Reports a statement after <code>return</code>, <code>throw</code>, <code>break</code>, <code>continue</code>, <code>exit</code>, <code>goto</code>, or a known <code>exitPoint</code>/<code>NoReturn</code> call in the same block.</p>"),
    php!("PhpUnexpectedReturnValueInspection", "Comparison outside expected return values", "PHP|Control flow and probable bugs", WeakWarning,
        "<p>Reports strict comparisons of calls annotated with <code>expectedReturnValues</code> or <code>ExpectedValues</code> against a literal outside the declared set. Only fully literal sets are checked.</p>"),
    php!("PhpUnexpectedArgumentValueInspection", "Argument outside expected values", "PHP|Control flow and probable bugs", WeakWarning,
        "<p>Reports a statically known argument outside <code>expectedArguments</code> or parameter <code>ExpectedValues</code> values, or a flags mask containing unsupported bits. Unresolved constants and expressions are not judged.</p>"),
    php!("PhpAssignmentInConditionInspection", "Assignment in condition", "PHP|Control flow and probable bugs", WeakWarning,
        "<p>Reports <code>if ($a = …)</code>, which is often a mistyped comparison. Off in the \"rustphp default\" preset.</p>"),
    php!("PhpLooseComparisonInspection", "Loose comparison ('==' instead of '===')", "PHP|Control flow and probable bugs", WeakWarning,
        "<p>Reports <code>==</code> and <code>!=</code>, which compare after type juggling. Quick-fix: use <code>===</code>/<code>!==</code>. Off in the \"rustphp default\" preset.</p>"),
    php!("PhpDivisionByZeroInspection", "Division by zero", "PHP|Control flow and probable bugs", Warning,
        "<p>Reports <code>/ 0</code>, <code>% 0</code> and <code>intdiv(…, 0)</code> with a literal zero.</p>"),
    php!("PhpThisInStaticContextInspection", "'$this' in a static context", "PHP|Control flow and probable bugs", Error,
        "<p>Reports <code>$this</code> in a static method or outside a class.</p>"),
    php!("PhpDynamicAsStaticMethodCallInspection", "Non-static method called statically", "PHP|Control flow and probable bugs", Error,
        "<p>Reports <code>X::m()</code> where <code>m</code> is an instance method and no compatible <code>$this</code> is available (a static method, a static closure, outside a class, or an unrelated class). PHP 8 throws an <code>Error</code>; earlier levels report a deprecation (warning). <code>self::</code>/<code>parent::</code>/<code>static::</code> and calls from a subclass's instance methods are ordinary instance calls.</p>"),
    php!("PhpStaticAsDynamicMethodCallInspection", "Static method called via instance", "PHP|Control flow and probable bugs", WeakWarning,
        "<p>Reports <code>$x-&gt;m()</code> where <code>m</code> is a static method; the fix replaces the receiver with <code>Class::</code>. <code>$this-&gt;m()</code> (late static binding, PHPUnit assertions), receivers of unknown type, magic <code>__call</code> classes and first-class callables are not judged.</p>"),
    php!("PhpNonExhaustiveMatchInspection", "Non-exhaustive match on an enum", "PHP|Control flow and probable bugs", Warning,
        "<p>Reports a <code>match</code> over an enum value without a <code>default</code> arm that does not list every case. An unmatched value throws <code>UnhandledMatchError</code>. Quick-fix: add the missing arms.</p>"),
    php!("PhpPrintfArgumentCountInspection", "printf()/sprintf() argument count", "PHP|Control flow and probable bugs", Warning,
        "<p>Reports a <code>printf</code>/<code>sprintf</code>/<code>fprintf</code> call whose literal format string needs a different number of arguments than are passed.</p>"),
    php!("PhpNewResultUnusedInspection", "Result of 'new' unused", "PHP|Control flow and probable bugs", WeakWarning,
        "<p>Reports a <code>new</code> expression whose object is discarded.</p>"),
    php!("PhpPureResultUnusedInspection", "Result of pure call unused", "PHP|Control flow and probable bugs", WeakWarning,
        "<p>Reports a discarded result of a resolved function or method marked with reference-ide <code>#[Pure]</code>.</p>"),
    php!("PhpImmutablePropertyWriteInspection", "Write to immutable property", "PHP|Control flow and probable bugs", Warning,
        "<p>Reports an assignment to a property marked with reference-ide <code>#[Immutable]</code> outside the declaring class's constructor. Explicit write-scope options are not inferred.</p>"),
    php!("PhpUnusedDeclarationInspection", "Unreachable project declaration", "PHP|Unused code", WeakWarning,
        "<p>Reports declarations unreachable from project entry points using a complete immutable workspace snapshot. Controllers, commands, tests, public APIs, explicit entries and configuration references are preserved. Incomplete or dynamic exposure suppresses findings. Opt-in batch inspection; no automatic deletion. Project entry points and exposure rules live in <code>.rustphp/unused-code.json</code>. Public API is preserved by default; closed-world application analysis requires an explicit reviewed exposure contract.</p>"),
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
    php!("PhpArgumentTypeMismatchInspection", "Argument type mismatch", "PHP|Type compatibility", Warning,
        "<p>Reports an argument whose type can never match the declared (native) parameter type, for example an <code>array</code> passed to a <code>string</code> parameter or an object of an unrelated final class. Scalars coerce to each other unless the file declares <code>strict_types=1</code>.</p>"),
    php!("PhpIncompatibleReturnTypeInspection", "Incompatible return type", "PHP|Type compatibility", Warning,
        "<p>Reports a returned value whose type can never match the declared return type, and a value returned from a <code>void</code> function (quick-fix for <code>return null;</code>).</p>"),
    php!("PhpFieldAssignmentTypeMismatchInspection", "Property assignment type mismatch", "PHP|Type compatibility", Warning,
        "<p>Reports assigning a value to a typed property when the value's type can never match the declared property type.</p>"),
    php!("PhpUndefinedArrayOffsetInspection", "Undefined array offset", "PHP|Type compatibility", Warning,
        "<p>Reports reads of keys proven absent from a closed array shape or known list bounds. Quiet existence checks and offset-creating writes are excluded.</p>"),
    php!("PhpPossiblyUndefinedArrayOffsetInspection", "Possibly undefined array offset", "PHP|Type compatibility", WeakWarning,
        "<p>Reports optional shape offsets read without a matching existence guard. Open and unknown arrays are not assumed to have missing keys.</p>"),
    php!("PhpIllegalStringOffsetInspection", "Illegal string offset", "PHP|Type compatibility", Warning,
        "<p>Reports proven illegal string offset keys or operations and reads beyond a known byte length. Negative offsets respect the project's PHP language level.</p>"),
    php!("PhpIllegalArrayKeyTypeInspection", "Illegal array key type", "PHP|Type compatibility", Warning,
        "<p>Reports an array key of an array or object type; PHP keys are integers or strings.</p>"),
    php!("PhpSignatureMismatchDuringInheritanceInspection", "Incompatible signature of an overriding method", "PHP|Type compatibility", Error,
        "<p>Reports a method whose signature is incompatible with the method it overrides or implements: more required parameters, a narrower parameter type (parameters are contravariant), a wider or missing return type (returns are covariant), or a different <code>static</code> modifier.</p>"),
    php!("PhpRedundantDocCommentInspection", "Redundant PHPDoc comment", "PHP|PHPDoc", WeakWarning,
        "<p>Reports declaration tags that repeat native types, preserving descriptions, refinements and other metadata.</p>"),
    php!("PhpRedundantVariableDocTypeInspection", "Redundant @var tag", "PHP|PHPDoc", WeakWarning,
        "<p>Reports inline variable annotations whose type is already inferred after removing inline annotations from the analyzed source.</p>"),
    php!("PhpRedundantCastInspection", "Redundant cast", "PHP|Redundant and code smells", WeakWarning,
        "<p>Reports a cast of a value that already has the target type. Quick-fix: remove the cast.</p>"),
    php!("PhpRedundantNullCoalescingInspection", "Redundant '?? null'", "PHP|Redundant and code smells", WeakWarning,
        "<p>Reports <code>call() ?? null</code>: a call result is never undefined, so <code>?? null</code> changes nothing.</p>"),
    php!("PhpUnnecessaryFullyQualifiedNameInspection", "Unnecessary fully qualified name", "PHP|Redundant and code smells", WeakWarning,
        "<p>Reports a fully qualified class name whose short name already refers to the same class through an import or the current namespace. Quick-fix: use the short name.</p>"),
    php!("PhpUnnecessaryParenthesesInspection", "Unnecessary parentheses", "PHP|Redundant and code smells", WeakWarning,
        "<p>Reports parentheses around a returned value.</p>"),
    php!("PhpRedundantElseInspection", "Redundant 'else'", "PHP|Redundant and code smells", WeakWarning,
        "<p>Reports an <code>else</code> after an <code>if</code> branch that always returns, throws, breaks or continues. Quick-fix: unwrap the <code>else</code> block.</p>"),
    php!("PhpIssetCanBeMergedInspection", "'isset()' calls can be merged", "PHP|Redundant and code smells", WeakWarning,
        "<p>Reports <code>isset($a) &amp;&amp; isset($b)</code>, which is <code>isset($a, $b)</code>.</p>"),
    php!("PhpArrayPushWithOneElementInspection", "'array_push()' with one element", "PHP|Redundant and code smells", WeakWarning,
        "<p>Reports <code>array_push($a, $x);</code>; <code>$a[] = $x;</code> is simpler and avoids a function call.</p>"),
    php!("PhpCountInLoopConditionInspection", "'count()' in a loop condition", "PHP|Redundant and code smells", WeakWarning,
        "<p>Reports <code>count()</code> in a <code>for</code> condition over an array the loop does not change; it is evaluated on every iteration.</p>"),
    php!("PhpInArrayWithoutStrictInspection", "'in_array()' without the strict flag", "PHP|Redundant and code smells", WeakWarning,
        "<p>Reports <code>in_array()</code>/<code>array_search()</code> without <code>true</code> as the third argument (loose comparison). Off in the \"rustphp default\" preset.</p>"),
    php!("PhpNestedTernaryInspection", "Nested ternary without parentheses", "PHP|Redundant and code smells", Error,
        "<p>Reports an unparenthesized ternary nested in the condition or the else branch of another ternary; a fatal error since PHP 8.0.</p>"),
    php!("PhpLanguageLevelInspection", "Feature not available at the language level", "PHP|Language level and deprecations", Error,
        "<p>Reports syntax the project's PHP language level does not support (for example enums before 8.1, <code>match</code> before 8.0, property hooks before 8.4). Quick-fix: switch the project language level.</p>"),
    php!("PhpImplicitlyNullableParameterInspection", "Implicitly nullable parameter", "PHP|Language level and deprecations", Warning,
        "<p>Reports <code>Type $x = null</code> without <code>?</code>; deprecated since PHP 8.4. Quick-fix: make the type explicitly nullable.</p>"),
    php!("PhpDeprecatedStringInterpolationInspection", "'${}' string interpolation", "PHP|Language level and deprecations", Warning,
        "<p>Reports <code>\"${var}\"</code> interpolation, deprecated since PHP 8.2. Quick-fix: use <code>{$var}</code>.</p>"),
    php!("PhpDynamicPropertyInspection", "Dynamic property creation", "PHP|Language level and deprecations", Warning,
        "<p>Reports assigning an undeclared property on an object of a class without <code>__set()</code> or <code>#[AllowDynamicProperties]</code>; deprecated since PHP 8.2.</p>"),
    php!("PhpRemovedFunctionInspection", "Removed function or class", "PHP|Language level and deprecations", Error,
        "<p>Reports a function or class the runtime stubs mark as removed at or before the project's language level (for example <code>each()</code> and <code>create_function()</code> in 8.0).</p>"),
    php!("PhpElementNotAvailableInLanguageLevelInspection", "Function or class not available at the language level", "PHP|Language level and deprecations", Error,
        "<p>Reports a runtime function or class introduced after the project's language level (for example <code>str_contains()</code> before 8.0).</p>"),
    php!("PhpDeprecatedSyntaxInspection", "Syntax deprecated at the language level", "PHP|Language level and deprecations", Warning,
        "<p>Reports syntax deprecated at or before the project's PHP language level: <code>(real)</code> (7.4), <code>continue</code> targeting a <code>switch</code> (7.3), returning by reference from a <code>void</code> function and static trait member access (8.1), <code>'self::method'</code> callables (8.2), <code>get_class()</code> without arguments (8.3), <code>_</code> as a class name (8.4), non-canonical cast names such as <code>(integer)</code> and the backtick operator (8.5). Quick-fixes rewrite to the supported form where that keeps the behaviour.</p>"),
    php!("PhpRemovedSyntaxInspection", "Syntax removed at the language level", "PHP|Language level and deprecations", Error,
        "<p>Reports syntax removed at or before the project's PHP language level, such as the <code>(real)</code> and <code>(unset)</code> casts in 8.0. Quick-fix: the replacement.</p>"),
    php!("PhpOptionalBeforeRequiredParametersInspection", "Optional parameter before a required one", "PHP|Language level and deprecations", Warning,
        "<p>Reports <code>function f($a = 1, $b)</code>: the default is ignored, deprecated since PHP 8.0 (<code>?T $a = null</code> before a required parameter since 8.3). Quick-fix: remove the default value.</p>"),
    php!("PhpDeprecationInspection", "Deprecated element", "PHP|Language level and deprecations", WeakWarning,
        "<p>Reports uses of functions, methods and classes marked <code>@deprecated</code> or <code>#[Deprecated]</code> (for runtime functions: deprecated at the project's language level). Quick-fix: the stubs' replacement, when given.</p>"),
    php!("PhpInternalEntityUsedInspection", "'@internal' element used outside its package", "PHP|Language level and deprecations", Warning,
        "<p>Reports a use of a Composer package's <code>@internal</code> function, method or class outside that package.</p>"),
    php!("PhpMissingDocCommentInspection", "Missing PHPDoc", "PHP|PHPDoc", WeakWarning,
        "<p>Reports a class-like, function or public method without a PHPDoc comment. Quick-fix: generate one. Off in the \"rustphp default\" preset.</p>"),
    php!("PhpDocSignatureInspection", "PHPDoc does not match the signature", "PHP|PHPDoc", Warning,
        "<p>Reports unknown, missing, duplicate or reordered parameter tags and PHPDoc types proven incompatible with native declarations. Analyzer-specific refinements are preserved. Quick-fixes rename an unambiguous parameter or safely synchronize the comment.</p>"),
    php!("PhpUndefinedClassInPhpDocInspection", "Undefined class in PHPDoc", "PHP|PHPDoc", Warning,
        "<p>Reports a class name in a PHPDoc type (<code>@param</code>, <code>@return</code>, <code>@var</code>, <code>@throws</code>, …) that resolves to no class. Template names and pseudo types are not reported.</p>"),
    php!("PhpTemplateVarianceInspection", "Invalid generic template variance", "PHP|PHPDoc", Warning,
        "<p>Reports declared covariant or contravariant templates used in incompatible parameter, return, property, bound or inheritance positions. Nested generic and callable variance is composed, and method templates shadow class templates.</p>"),
    php!("PhpDocInvalidTagInspection", "Invalid PHPDoc tag", "PHP|PHPDoc", WeakWarning,
        "<p>Reports <code>@param</code>, <code>@return</code>, <code>@var</code> or <code>@throws</code> without a type.</p>"),
    php!("PhpUnhandledExceptionInspection", "Unhandled exception", "PHP|PHPDoc", WeakWarning,
        "<p>Reports explicitly constructed checked exceptions and documented checked <code>@throws</code> declarations propagated through up to four local function or non-overridable method calls when neither a surrounding <code>catch</code> nor the caller's <code>@throws</code> covers them. A uniquely indexed, project-owned function or non-overridable method in another file contributes only its documented exception types; traversal stops there. Cycle and work budgets apply; dynamic and unresolved callees are skipped. <code>Error</code>, <code>LogicException</code> and <code>RuntimeException</code> and their subclasses are unchecked by default. Settings &gt; Editor &gt; Inspections &gt; PHP unchecked exceptions replaces this list with fully qualified base classes; an empty list checks every exception. Quick-fix: add <code>@throws</code>.</p>"),
    php!("PhpPsrNamingConventionInspection", "PSR naming conventions", "PHP|Code style", WeakWarning,
        "<p>Reports class names not in StudlyCaps, method names not in camelCase and class constants not in UPPER_CASE (PSR-1). Off in the \"rustphp default\" preset.</p>"),
    php!("PhpLongArraySyntaxInspection", "Traditional 'array()' syntax", "PHP|Code style", WeakWarning,
        "<p>Reports <code>array(…)</code>. Quick-fix: convert to <code>[…]</code>.</p>"),
    php!("PhpMissingStrictTypesDeclarationInspection", "Missing 'declare(strict_types=1)'", "PHP|Code style", WeakWarning,
        "<p>Reports a PHP file without <code>declare(strict_types=1);</code>. Quick-fix: add it. Off in the \"rustphp default\" preset.</p>"),
    php!("PhpUnnecessarySemicolonInspection", "Unnecessary semicolon", "PHP|Code style", WeakWarning,
        "<p>Reports an empty statement (a lone <code>;</code>). Quick-fix: remove it.</p>"),
    php!("PhpClosingTagAtEndOfFileInspection", "Closing tag at the end of the file", "PHP|Code style", WeakWarning,
        "<p>Reports <code>?&gt;</code> at the end of a file containing only PHP; whitespace after it is sent as output. Quick-fix: remove it.</p>"),
    php!("PhpYodaConditionInspection", "Yoda condition", "PHP|Code style", WeakWarning,
        "<p>Reports a comparison with the constant on the left (<code>null === $x</code>). Quick-fix: flip it. Off in the \"rustphp default\" preset.</p>"),
    php!("PhpMultipleClassesInFileInspection", "Several class-likes in one file", "PHP|Code style", WeakWarning,
        "<p>Reports a second class, interface, trait or enum in one file (PSR-1: one per file, needed for autoloading). Off in the \"rustphp default\" preset.</p>"),
    php!("PhpPsr4MismatchInspection", "PSR-4 file name or namespace mismatch", "PHP|Code style", Warning,
        "<p>Reports a class whose name differs from its file name, or whose namespace does not match its directory under a <code>composer.json</code> PSR-4 root. Quick-fixes: rename the class, change the namespace.</p>"),
    php!("PhpComposerExtensionStubsInspection", "Extension not required in composer.json", "PHP|Composer", Warning,
        "<p>Reports a function or class of a PHP extension (not one every build has) whose <code>ext-*</code> package <code>composer.json</code> does not require.</p>"),
    php!("PhpComposerDevDependencyUsageInspection", "'require-dev' package used in production code", "PHP|Composer", Warning,
        "<p>Reports a class of a package listed only in <code>require-dev</code> used outside <code>autoload-dev</code> and test directories.</p>"),
    php!("PhpComposerUndeclaredDependencyInspection", "Undeclared Composer dependency", "PHP|Composer", WeakWarning,
        "<p>Reports a class of an installed package that <code>composer.json</code> does not require (it is only a dependency of another package).</p>"),
    php!("ComposerLockOutOfSyncInspection", "composer.lock out of date", "PHP|Composer", Warning,
        "<p>Reports a package <code>composer.json</code> requires that <code>composer.lock</code> does not contain. Quick-fix: run <code>composer update</code> for it.</p>"),
    php!("ComposerUnusedDependencyInspection", "Composer dependency without static usages", "PHP|Composer", WeakWarning,
        "<p>Opt-in project-wide analysis reports direct dependencies with no statically found usages in a complete PHP/configuration snapshot. Dynamic and framework usage may still require the package. No automatic removal is offered; incomplete or canceled inventories produce no findings.</p>"),
    php!("ComposerPackageNotInstalledInspection", "Composer package not installed", "PHP|Composer", Warning,
        "<p>Reports a locked package missing from <code>vendor/</code>. Quick-fix: run <code>composer install</code>.</p>"),
    php!("PhpSecurityEvalInspection", "'eval()' / 'assert()' with code strings", "PHP|Security", Warning,
        "<p>Reports <code>eval()</code> of a non-literal and <code>assert()</code> with a string, which run code.</p>"),
    php!("PhpSecurityUnserializeInspection", "'unserialize()' without 'allowed_classes'", "PHP|Security", Warning,
        "<p>Reports <code>unserialize()</code> without the <code>allowed_classes</code> option; untrusted data can instantiate arbitrary objects. Quick-fix: pass <code>['allowed_classes' =&gt; false]</code>.</p>"),
    php!("PhpSecurityShellInjectionInspection", "Shell command built from variables", "PHP|Security", Warning,
        "<p>Reports <code>exec()</code>, <code>system()</code>, backticks and similar with a command interpolating or concatenating variables not escaped with <code>escapeshellarg()</code>.</p>"),
    php!("PhpSecurityExtractInspection", "'extract()' of request data", "PHP|Security", Warning,
        "<p>Reports <code>extract($_GET)</code> (and other superglobals), which lets the client overwrite variables.</p>"),
    php!("PhpSecuritySqlInjectionInspection", "SQL built from request data", "PHP|Security", Warning,
        "<p>Reports an SQL statement string concatenating or interpolating <code>$_GET</code>, <code>$_POST</code>, <code>$_REQUEST</code> or <code>$_COOKIE</code> directly.</p>"),
    php!("PhpSecurityWeakPasswordHashInspection", "'md5()'/'sha1()' for passwords", "PHP|Security", Warning,
        "<p>Reports <code>md5()</code>, <code>sha1()</code> or <code>crc32()</code> of a password; use <code>password_hash()</code>.</p>"),
    php!("PhpSecurityInsecureRandomInspection", "Predictable randomness for secrets", "PHP|Security", Warning,
        "<p>Reports <code>rand()</code>, <code>mt_rand()</code>, <code>uniqid()</code> and similar used for tokens, salts, nonces or passwords; use <code>random_bytes()</code>/<code>random_int()</code>.</p>"),
    php!("PhpSecurityTlsVerificationInspection", "TLS verification disabled", "PHP|Security", Warning,
        "<p>Reports <code>CURLOPT_SSL_VERIFYPEER</code>/<code>VERIFYHOST</code> set to false, Guzzle's <code>'verify' =&gt; false</code> and stream contexts with <code>verify_peer</code> off.</p>"),
    php!("PhpSecurityHardcodedSecretInspection", "Hardcoded secret", "PHP|Security", WeakWarning,
        "<p>Reports a string literal assigned to a variable, property, constant or array key named like a secret (<code>password</code>, <code>api_key</code>, <code>token</code>, …).</p>"),
];

/// The group names, for profile presets.
pub const GROUPS: [&str; 11] = [
    UNDEFINED,
    TYPES,
    OOP,
    FLOW,
    UNUSED,
    "PHP|Redundant and code smells",
    "PHP|Language level and deprecations",
    "PHP|PHPDoc",
    "PHP|Code style",
    "PHP|Composer",
    "PHP|Security",
];

/// Inspections the "rustphp default" preset disables (noisy on purpose).
const OFF_BY_DEFAULT: &[&str] = &[
    COMPOSER_UNUSED,
    UNUSED_DECLARATION,
    LOOSE_COMPARISON,
    ASSIGNMENT_IN_CONDITION,
    IN_ARRAY_STRICT,
    MISSING_DOC,
    NAMING_CONVENTION,
    MISSING_STRICT_TYPES,
    YODA_CONDITION,
    MULTIPLE_CLASSES_IN_FILE,
];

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

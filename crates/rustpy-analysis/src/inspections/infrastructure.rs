//! Inspection metadata and policy shared by editor, batch runner and reports.
use super::{Problem, QuickFix};
use rustpy_core::{Severity, TextRange};
use rustpy_settings::inspection_profiles::{HighlightingLevel, Profile, Profiles};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
#[derive(Clone, Debug)]
pub struct Inspection {
    pub id: &'static str,
    pub name: &'static str,
    pub group: &'static str,
    pub default_severity: Severity,
    pub description_html: &'static str,
    pub cleanup: bool,
    pub options: &'static [&'static str],
}
pub static REGISTRY: &[Inspection] = &[
    Inspection{id:"PyNestedDefinition",name:"Nested definition can be static",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Reports nested definitions without enclosing function dependencies.</p>",cleanup:false,options:&[]},
    Inspection { id:"PyStyleBackend",name:"Full PEP 8 backend",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Reports a configured full style backend that could not run.</p>",cleanup:false,options:&[] },
    Inspection { id:"PyDocstringStyle",name:"Docstring style and section format",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Checks quote style and misspelled structured documentation headings.</p>",cleanup:false,options:&["single_quoted_docstrings"] },
    Inspection { id:"PyDocstringType",name:"Docstring type differs from annotation",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Compares captured canonical documented types against annotations, preserving aliases and declaration identity.</p>",cleanup:false,options:&[] },
    Inspection { id:"PySourceStyle",name:"Source file style",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Configurable encoding/shebang, string quotes, del parentheses and trailing commas.</p>",cleanup:false,options:&["mandatory_encoding", "missing_shebang", "quote_style", "trailing_comma"] },
    Inspection { id:"PyNonAscii",name:"Non-ASCII identifier or comment",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Optional source-text convention for identifiers and comments.</p>",cleanup:false,options:&["non_ascii_identifiers", "non_ascii_comments"] },
    Inspection { id:"PyFunctionMetrics",name:"Function complexity limits",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Optional function arguments, branches, returns, statements and local-variable limits.</p>",cleanup:false,options:&["max_arguments", "max_branches", "max_returns", "max_statements", "max_locals"] },
    Inspection { id:"PyDuplicatedCode",name:"Duplicated project code",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Finds non-overlapping exact token fragments across project sources and unsaved buffers within a bounded scan.</p>",cleanup:false,options:&["duplicate_code", "duplicate_min_lines", "duplicate_min_tokens"] },
    Inspection { id:"PyRedundantDictDefault",name:"Redundant dict.get None default",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Reports the redundant default on an actual builtin dictionary.</p>",cleanup:false,options:&[] },
    Inspection { id:"PyDictKeysIteration",name:"Dictionary keys iteration",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Reports explicit keys() when iteration can use the dictionary itself.</p>",cleanup:false,options:&[] },
    Inspection { id:"PyDeprecatedHasKey",name:"Obsolete dictionary has_key",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Suggests membership for the obsolete has_key method.</p>",cleanup:false,options:&[] },
    Inspection { id:"PyUnnecessaryPass",name:"Unnecessary pass",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Reports pass when the suite contains other statements.</p>",cleanup:false,options:&[] },
    Inspection { id:"PyNoElseReturn",name:"Unnecessary else after return",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Reports else after a terminating branch.</p>",cleanup:false,options:&[] },
    Inspection { id:"PyRedundantIf",name:"Identical conditional branches",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Reports redundant conditionals with identical branch bodies.</p>",cleanup:false,options:&[] },
    Inspection { id:"PySimplifyBoolean",name:"Simplifiable boolean return",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Offers the existing guarded boolean-return rewrite.</p>",cleanup:false,options:&[] },
    Inspection { id:"PyEnumerate",name:"Use enumerate",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Suggests enumerate for range(len(sequence)) index loops.</p>",cleanup:false,options:&[] },
    Inspection { id:"PyLoopToComprehension",name:"Loop can be simplified",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Offers existing guarded comprehension, any, all and sum transformations.</p>",cleanup:false,options:&[] },
    Inspection { id:"PyUnnecessaryLambda",name:"Unnecessary forwarding lambda",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Reports lambdas which only forward their arguments.</p>",cleanup:false,options:&[] },
    Inspection { id:"PyDeprecatedRaise",name:"Deprecated raise syntax",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Reports old comma exception syntax.</p>",cleanup:false,options:&[] },
    Inspection { id:"PyPrintRedirect",name:"Python 2 print redirection",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Reports print >> use and suggests print(file=...).</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E101",name:"PEP 8 E101",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E101 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E111",name:"PEP 8 E111",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E111 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E112",name:"PEP 8 E112",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E112 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E113",name:"PEP 8 E113",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E113 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E114",name:"PEP 8 E114",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E114 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E115",name:"PEP 8 E115",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E115 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E116",name:"PEP 8 E116",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E116 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E121",name:"PEP 8 E121",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E121 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E122",name:"PEP 8 E122",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E122 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E123",name:"PEP 8 E123",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E123 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E124",name:"PEP 8 E124",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E124 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E125",name:"PEP 8 E125",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E125 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E126",name:"PEP 8 E126",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E126 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E127",name:"PEP 8 E127",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E127 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E128",name:"PEP 8 E128",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E128 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E129",name:"PEP 8 E129",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E129 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E131",name:"PEP 8 E131",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E131 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E133",name:"PEP 8 E133",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E133 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E201",name:"PEP 8 E201",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E201 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E202",name:"PEP 8 E202",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E202 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E203",name:"PEP 8 E203",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E203 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E204",name:"PEP 8 E204",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E204 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E211",name:"PEP 8 E211",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E211 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E221",name:"PEP 8 E221",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E221 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E222",name:"PEP 8 E222",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E222 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E223",name:"PEP 8 E223",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E223 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E224",name:"PEP 8 E224",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E224 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E226",name:"PEP 8 E226",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E226 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E227",name:"PEP 8 E227",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E227 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E228",name:"PEP 8 E228",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E228 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E241",name:"PEP 8 E241",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E241 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E242",name:"PEP 8 E242",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E242 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E251",name:"PEP 8 E251",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E251 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E252",name:"PEP 8 E252",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E252 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E262",name:"PEP 8 E262",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E262 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E265",name:"PEP 8 E265",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E265 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E266",name:"PEP 8 E266",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E266 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E271",name:"PEP 8 E271",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E271 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E272",name:"PEP 8 E272",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E272 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E273",name:"PEP 8 E273",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E273 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E274",name:"PEP 8 E274",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E274 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E275",name:"PEP 8 E275",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E275 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E301",name:"PEP 8 E301",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E301 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E304",name:"PEP 8 E304",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E304 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E305",name:"PEP 8 E305",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E305 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E306",name:"PEP 8 E306",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E306 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E402",name:"PEP 8 E402",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E402 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E502",name:"PEP 8 E502",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E502 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E701",name:"PEP 8 E701",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E701 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E702",name:"PEP 8 E702",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E702 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E703",name:"PEP 8 E703",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E703 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E704",name:"PEP 8 E704",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E704 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E713",name:"PEP 8 E713",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E713 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E714",name:"PEP 8 E714",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E714 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E721",name:"PEP 8 E721",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E721 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E722",name:"PEP 8 E722",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E722 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E731",name:"PEP 8 E731",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E731 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E741",name:"PEP 8 E741",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E741 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E742",name:"PEP 8 E742",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E742 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E743",name:"PEP 8 E743",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E743 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E901",name:"PEP 8 E901",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E901 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:E902",name:"PEP 8 E902",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle E902 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:W191",name:"PEP 8 W191",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle W191 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:W391",name:"PEP 8 W391",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle W391 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:W503",name:"PEP 8 W503",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle W503 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:W504",name:"PEP 8 W504",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle W504 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:W505",name:"PEP 8 W505",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle W505 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },
    Inspection { id:"PEP8:W605",name:"PEP 8 W605",group:"Python",default_severity:Severity::WeakWarning,description_html:"<p>Complete pycodestyle W605 check with profile severity, scope and suppression support.</p>",cleanup:false,options:&[] },

    Inspection {
        id: "NamespacePackage",
        name: "Incompatible implicit namespace package",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Checks actual source or explicitly selected project language/tool metadata. Dynamic and unavailable authorities are not guessed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "NonAsciiPath",
        name: "Non-ASCII path compatibility",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Checks actual source or explicitly selected project language/tool metadata. Dynamic and unavailable authorities are not guessed.</p>",
        cleanup: false,
        options: &["warn_non_ascii_paths"],
    },
    Inspection {
        id: "HtmlSyntax",
        name: "HTML structure",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Checks actual source or explicitly selected project language/tool metadata. Dynamic and unavailable authorities are not guessed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "CssSyntax",
        name: "CSS structure",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Checks actual source or explicitly selected project language/tool metadata. Dynamic and unavailable authorities are not guessed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "HttpClient",
        name: "HTTP request configuration",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Checks actual source or explicitly selected project language/tool metadata. Dynamic and unavailable authorities are not guessed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "RstInspection",
        name: "reStructuredText references",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Checks actual source or explicitly selected project language/tool metadata. Dynamic and unavailable authorities are not guessed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "ShellSyntax",
        name: "Shell syntax",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Checks actual source or explicitly selected project language/tool metadata. Dynamic and unavailable authorities are not guessed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "JavaScriptSyntax",
        name: "JavaScript syntax",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Checks actual source or explicitly selected project language/tool metadata. Dynamic and unavailable authorities are not guessed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "SqlDialect",
        name: "SQL dialect syntax",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Checks actual source or explicitly selected project language/tool metadata. Dynamic and unavailable authorities are not guessed.</p>",
        cleanup: false,
        options: &["dialect"],
    },
    Inspection {
        id: "PyDjangoMigration",
        name: "PyDjangoMigration",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Checks the selected trusted project's captured Django catalogue. No diagnostic is inferred from a failed or unavailable framework probe.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyDjangoSetting",
        name: "PyDjangoSetting",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Checks the selected trusted project's captured Django catalogue. No diagnostic is inferred from a failed or unavailable framework probe.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyDjangoUrl",
        name: "PyDjangoUrl",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Checks the selected trusted project's captured Django catalogue. No diagnostic is inferred from a failed or unavailable framework probe.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "DjangoTemplate",
        name: "DjangoTemplate",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Checks the selected trusted project's captured Django catalogue. No diagnostic is inferred from a failed or unavailable framework probe.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PytestUnknownFixture",
        name: "Unknown pytest fixture",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Checks captured pytest fixture and decorator contracts. Unknown plugin inventories remain conservative.</p>",
        cleanup: false,
        options: &["check_unknown_fixtures", "known_fixtures"],
    },
    Inspection {
        id: "PytestUnknownMark",
        name: "Unknown pytest mark",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Checks captured pytest fixture and decorator contracts. Unknown plugin inventories remain conservative.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PytestParametrize",
        name: "Invalid pytest parametrization",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Checks captured pytest fixture and decorator contracts. Unknown plugin inventories remain conservative.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PytestYieldFixture",
        name: "Invalid yield fixture",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Checks captured pytest fixture and decorator contracts. Unknown plugin inventories remain conservative.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PytestUnusedFixture",
        name: "Unused private fixture",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Checks captured pytest fixture and decorator contracts. Unknown plugin inventories remain conservative.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "Copyright",
        name: "Copyright",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports copyright problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "Dockerfile",
        name: "Dockerfile",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports dockerfile problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "EditorConfig",
        name: "Editor Config",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports editor config problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "EnvFile",
        name: "Env File",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports env file problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "GitIgnorePattern",
        name: "Git Ignore Pattern",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports git ignore pattern problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &["check_unused_patterns"],
    },
    Inspection {
        id: "JsonSchema",
        name: "Json Schema",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports json schema problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "Markdown",
        name: "Markdown",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports markdown problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyDjangoModel",
        name: "Py Django Model",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports py django model problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyFastApiDependency",
        name: "Py Fast Api Dependency",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports py fast api dependency problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyInterpreter",
        name: "Py Interpreter",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports py interpreter problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyPackageRequirements",
        name: "Py Package Requirements",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports py package requirements problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &["require_requirements_file", "active_extras"],
    },
    Inspection {
        id: "PyProjectSchema",
        name: "Py Project Schema",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports py project schema problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyPydantic",
        name: "Py Pydantic",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports py pydantic problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyRequirementSpecifier",
        name: "Py Requirement Specifier",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports py requirement specifier problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyRoute",
        name: "Py Route",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports py route problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySetupSchema",
        name: "Py Setup Schema",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports py setup schema problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySqlAlchemyModel",
        name: "Py Sql Alchemy Model",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports py sql alchemy model problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyUnittestDeprecatedAlias",
        name: "Py Unittest Deprecated Alias",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports py unittest deprecated alias problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyUnlistedDependency",
        name: "Py Unlisted Dependency",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports py unlisted dependency problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyVulnerablePackage",
        name: "Py Vulnerable Package",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports py vulnerable package problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "TodoComment",
        name: "Todo Comment",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports todo comment problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "TomlSchema",
        name: "Toml Schema",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports toml schema problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "YamlSchema",
        name: "Yaml Schema",
        group: "Frameworks and tools",
        default_severity: Severity::Warning,
        description_html: "<p>Reports yaml schema problems using captured framework/project metadata. Unknown dynamic state is retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySecurityAssert",
        name: "Security: Assert",
        group: "Security",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports potentially unsafe assert behavior. Canonical call identities and known configuration are checked; dynamic receivers are not guessed. Configure severity, file scopes or suppression using the inspection profile.</p>",
        cleanup: false,
        options: &["warn_assertions"],
    },
    Inspection {
        id: "PySecurityAutoescape",
        name: "Security: Autoescape",
        group: "Security",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports potentially unsafe autoescape behavior. Canonical call identities and known configuration are checked; dynamic receivers are not guessed. Configure severity, file scopes or suppression using the inspection profile.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySecurityBindAll",
        name: "Security: Bind All",
        group: "Security",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports potentially unsafe bind all behavior. Canonical call identities and known configuration are checked; dynamic receivers are not guessed. Configure severity, file scopes or suppression using the inspection profile.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySecurityDjango",
        name: "Security: Django",
        group: "Security",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports potentially unsafe django behavior. Canonical call identities and known configuration are checked; dynamic receivers are not guessed. Configure severity, file scopes or suppression using the inspection profile.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySecurityInput",
        name: "Security: Input",
        group: "Security",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports potentially unsafe input behavior. Canonical call identities and known configuration are checked; dynamic receivers are not guessed. Configure severity, file scopes or suppression using the inspection profile.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySecurityRandom",
        name: "Security: Random",
        group: "Security",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports potentially unsafe random behavior. Canonical call identities and known configuration are checked; dynamic receivers are not guessed. Configure severity, file scopes or suppression using the inspection profile.</p>",
        cleanup: false,
        options: &["warn_all_uses"],
    },
    Inspection {
        id: "PySecuritySqlInjection",
        name: "Security: Sql Injection",
        group: "Security",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports potentially unsafe sql injection behavior. Canonical call identities and known configuration are checked; dynamic receivers are not guessed. Configure severity, file scopes or suppression using the inspection profile.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySecurityTarExtraction",
        name: "Security: Tar Extraction",
        group: "Security",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports potentially unsafe tar extraction behavior. Canonical call identities and known configuration are checked; dynamic receivers are not guessed. Configure severity, file scopes or suppression using the inspection profile.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySecurityTls",
        name: "Security: Tls",
        group: "Security",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports potentially unsafe tls behavior. Canonical call identities and known configuration are checked; dynamic receivers are not guessed. Configure severity, file scopes or suppression using the inspection profile.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySecurityWeakHash",
        name: "Security: Weak Hash",
        group: "Security",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports potentially unsafe weak hash behavior. Canonical call identities and known configuration are checked; dynamic receivers are not guessed. Configure severity, file scopes or suppression using the inspection profile.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyAugmentedAssignment",
        name: "Augmented Assignment",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports augmented assignment problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyCollectionLiteral",
        name: "Collection Literal",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports collection literal problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyComparisonWithCallable",
        name: "Comparison With Callable",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports comparison with callable problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyDataclass",
        name: "Dataclass",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports dataclass problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyDivisionByZero",
        name: "Division By Zero",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports division by zero problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyDunderSignature",
        name: "Dunder Signature",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports dunder signature problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyEnum",
        name: "Enum",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports enum problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyException",
        name: "Exception",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports exception problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyFinallyTransfer",
        name: "Finally Transfer",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports finally transfer problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyHashDefinition",
        name: "Hash Definition",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports hash definition problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyIncompatibleOverride",
        name: "Incompatible Override",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports incompatible override problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyInitCall",
        name: "Init Call",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports init call problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyModernTypeHint",
        name: "Modern Type Hint",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports modern type hint problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyMutableDefaultCall",
        name: "Mutable Default Call",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports mutable default call problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyNamedTuple",
        name: "Named Tuple",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports named tuple problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyOldStyleClass",
        name: "Old Style Class",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports old style class problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyOverloads",
        name: "Overloads",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports overloads problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyProperty",
        name: "Property",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports property problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyRedundantBoolean",
        name: "Redundant Boolean",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports redundant boolean problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyRedundantUnion",
        name: "Redundant Union",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports redundant union problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySlotsConflict",
        name: "Slots Conflict",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports slots conflict problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyStringFormat",
        name: "String Format",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports string format problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyTrailingCommaTuple",
        name: "Trailing Comma Tuple",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports trailing comma tuple problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyTupleAssignmentBalance",
        name: "Tuple Assignment Balance",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports tuple assignment balance problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyTypeComparison",
        name: "Type Comparison",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports type comparison problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyTypeHints",
        name: "Type Hints",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports type hints problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyTypeVarMisuse",
        name: "Type Var Misuse",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports type var misuse problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyTypedDict",
        name: "Typed Dict",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports typed dict problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyUnreachableExcept",
        name: "Unreachable Except",
        group: "Type checking",
        default_severity: Severity::Warning,
        description_html: "<p>Reports unreachable except problems using declared types and supported Python protocols. Unknown or dynamic contracts are retained conservatively.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyUnusedParameter",
        name: "Unused parameter",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports unused parameters, excluding receiver, placeholder, decorated, abstract and override signatures.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyUnusedLocalDefinition",
        name: "Unused local definition",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports local functions and classes that are never referenced.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyGlobalUsedBeforeAssignment",
        name: "Global name used before definition",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Reports eagerly evaluated module references before their global definition.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyImportShadowed",
        name: "Imported name overwritten before use",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports assignments that replace an imported name before its value is used.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyLoopOrWithVariableAssignment",
        name: "Acquired variable overwritten before use",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports loop or context-manager targets overwritten before the acquired value is used.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySuperArguments",
        name: "Invalid super arguments",
        group: "Python",
        default_severity: Severity::Error,
        description_html: "<p>Checks the argument count and nominal class/receiver relationship of builtin super().</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySelfOutsideMethod",
        name: "Self used outside a method",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Reports unresolved self references outside a declared method receiver.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyInvalidAll",
        name: "Invalid export list",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Reports __all__ values that are not lists or tuples of strings.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyDuplicateImport",
        name: "Redundant import",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports repeated imports of the same binding and offers safe removal.</p>",
        cleanup: true,
        options: &[],
    },
    Inspection {
        id: "PyLocalImport",
        name: "Local import",
        group: "Python",
        default_severity: Severity::Info,
        description_html: "<p>Identifies imports inside functions or classes so intentional lazy loading remains visible.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyImportSelf",
        name: "Module imports itself",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Reports imports that resolve to their containing module.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyCyclicImport",
        name: "Cyclic import dependency",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports proven import cycles that may expose a partially initialized module.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyWildcardImport",
        name: "Wildcard import",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports wildcard imports and offers removal when no imported binding is used.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyUnsortedImports",
        name: "Import order",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports imports that differ from configured grouping and sorting, with an optimize-imports fix.</p>",
        cleanup: true,
        options: &[],
    },
    Inspection {
        id: "PyUnnecessarySemicolon",
        name: "Unnecessary semicolon",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports statement-separating or trailing semicolons and safely removes trailing separators.</p>",
        cleanup: true,
        options: &[],
    },
    Inspection {
        id: "PyUnnecessaryBackslash",
        name: "Unnecessary continuation backslash",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports redundant explicit continuations inside brackets, with a removal fix.</p>",
        cleanup: true,
        options: &[],
    },
    Inspection {
        id: "PyRelativeImport",
        name: "Relative import outside its package",
        group: "Python",
        default_severity: Severity::Error,
        description_html: "<p>Reports relative imports in non-package modules or imports that ascend beyond the enclosing package.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyClassCell",
        name: "Unavailable implicit class context",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Reports references to an unavailable __class__ cell and zero-argument super() calls without a class method receiver.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "StructuralSearchInspection",
        name: "Structural search inspection",
        group: "Structural search",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Reports matches of saved structural templates enabled as inspections. Templates may supply a replacement quick fix.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "Grammar",
        name: "Grammar",
        group: "Proofreading",
        default_severity: Severity::Typo,
        description_html: "<p>Grammar inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PEP8:E225",
        name: "PEP8 E225",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>PEP8 E225 inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PEP8:E231",
        name: "PEP8 E231",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>PEP8 E231 inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PEP8:E261",
        name: "PEP8 E261",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>PEP8 E261 inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PEP8:E302",
        name: "PEP8 E302",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>PEP8 E302 inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PEP8:E303",
        name: "PEP8 E303",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>PEP8 E303 inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PEP8:E401",
        name: "PEP8 E401",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>PEP8 E401 inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PEP8:E501",
        name: "PEP8 E501",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>PEP8 E501 inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &["max_line_length"],
    },
    Inspection {
        id: "PEP8:E711",
        name: "PEP8 E711",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>PEP8 E711 inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: true,
        options: &[],
    },
    Inspection {
        id: "PEP8:E712",
        name: "PEP8 E712",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>PEP8 E712 inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: true,
        options: &[],
    },
    Inspection {
        id: "PEP8:W291",
        name: "PEP8 W291",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>PEP8 W291 inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: true,
        options: &[],
    },
    Inspection {
        id: "PEP8:W292",
        name: "PEP8 W292",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>PEP8 W292 inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PEP8:W293",
        name: "PEP8 W293",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>PEP8 W293 inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: true,
        options: &[],
    },
    Inspection {
        id: "PyAbstractClass",
        name: "Abstract Class",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Abstract Class inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyArgumentList",
        name: "Incorrect call arguments",
        group: "Python",
        default_severity: Severity::Error,
        description_html: "<p>Incorrect call arguments inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyAssertTuple",
        name: "Assert Tuple",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Assert Tuple inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: true,
        options: &[],
    },
    Inspection {
        id: "PyAsyncCall",
        name: "Async Call",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Async Call inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyAttributeOutsideInit",
        name: "Attribute Outside Init",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Attribute Outside Init inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyAwaitOutsideAsync",
        name: "Await Outside Async",
        group: "Python",
        default_severity: Severity::Error,
        description_html: "<p>Await Outside Async inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyBroadException",
        name: "Unclear exception clauses",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Unclear exception clauses inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: true,
        options: &[],
    },
    Inspection {
        id: "PyChainedComparisons",
        name: "Chained Comparisons",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Chained Comparisons inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: true,
        options: &[],
    },
    Inspection {
        id: "PyCompatibility",
        name: "Code is incompatible with specific Python versions",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Code is incompatible with specific Python versions inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyComprehensionInCollectionCall",
        name: "Comprehension In Collection Call",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Comprehension In Collection Call inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: true,
        options: &[],
    },
    Inspection {
        id: "PyDefaultArgument",
        name: "The default argument is mutable",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>The default argument is mutable inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyDeprecation",
        name: "Deprecation",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Deprecation inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyDictDuplicateKeys",
        name: "Dict Duplicate Keys",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Dict Duplicate Keys inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyDocstring",
        name: "Incorrect docstring",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Incorrect docstring inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyFromFutureImport",
        name: "From Future Import",
        group: "Python",
        default_severity: Severity::Error,
        description_html: "<p>From Future Import inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyFunctionInCondition",
        name: "Function In Condition",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Function In Condition inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyGlobalAtModuleLevel",
        name: "Global At Module Level",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Global At Module Level inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyGlobalUndefined",
        name: "Global Undefined",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Global Undefined inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyIncorrectDocstring",
        name: "Incorrect Docstring",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Incorrect Docstring inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyIsLiteral",
        name: "Is Literal",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Is Literal inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: true,
        options: &[],
    },
    Inspection {
        id: "PyLenZeroCheck",
        name: "Len Zero Check",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Len Zero Check inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: true,
        options: &[],
    },
    Inspection {
        id: "PyLoopControlOutsideLoop",
        name: "Loop Control Outside Loop",
        group: "Python",
        default_severity: Severity::Error,
        description_html: "<p>Loop Control Outside Loop inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyMethodMayBeStatic",
        name: "Method is not declared static",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Method is not declared static inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyMethodParameters",
        name: "Methods having troublesome first parameters",
        group: "Python",
        default_severity: Severity::Error,
        description_html: "<p>Methods having troublesome first parameters inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyMissingConstructor",
        name: "Missed call to '__init__' of the super class",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Missed call to '__init__' of the super class inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyMissingOrEmptyDocstring",
        name: "Missing or empty docstring",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Missing or empty docstring inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &["doc_modules", "doc_classes", "doc_functions", "doc_methods", "doc_private"],
    },
    Inspection {
        id: "PyNegatedIn",
        name: "Negated In",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Negated In inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: true,
        options: &[],
    },
    Inspection {
        id: "PyNonlocalDeclaration",
        name: "Nonlocal Declaration",
        group: "Python",
        default_severity: Severity::Error,
        description_html: "<p>Nonlocal Declaration inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyParameterList",
        name: "Incorrect parameter list",
        group: "Python",
        default_severity: Severity::Error,
        description_html: "<p>Incorrect parameter list inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyPep8",
        name: "PEP 8 coding style violation",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>PEP 8 coding style violation inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &["max_line_length", "ignoredErrors", "backend"],
    },
    Inspection {
        id: "PyPep8Naming",
        name: "PEP 8 naming convention violation",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>PEP 8 naming convention violation inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &["ignoredNames", "ignoredPatterns", "ignore_overrides", "check_constants"],
    },
    Inspection {
        id: "PyProtectedMember",
        name: "Protected Member",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Protected Member inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyRaiseNotImplemented",
        name: "Raise Not Implemented",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Raise Not Implemented inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: true,
        options: &[],
    },
    Inspection {
        id: "PyRedeclaration",
        name: "Redeclared names without usages",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Redeclared names without usages inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyRedundantParentheses",
        name: "Redundant Parentheses",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Redundant Parentheses inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: true,
        options: &[],
    },
    Inspection {
        id: "PyRegex",
        name: "Regular expression errors",
        group: "RegExp",
        default_severity: Severity::Error,
        description_html: "<p>Regular expression errors inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyReturnFromInit",
        name: "Return From Init",
        group: "Python",
        default_severity: Severity::Error,
        description_html: "<p>Return From Init inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyReturnOutsideFunction",
        name: "Return Outside Function",
        group: "Python",
        default_severity: Severity::Error,
        description_html: "<p>Return Outside Function inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySecurity",
        name: "Security",
        group: "Security",
        default_severity: Severity::Warning,
        description_html: "<p>Security inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySecurityEval",
        name: "Use of eval or exec",
        group: "Python Security",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Use of eval or exec inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySecurityHardcodedSecret",
        name: "Hardcoded secret",
        group: "Python Security",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Hardcoded secret inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySecurityOsSystem",
        name: "Use of os.system",
        group: "Python Security",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Use of os.system inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySecurityShellInjection",
        name: "Shell command injection",
        group: "Python Security",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Shell command injection inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySecurityTempfile",
        name: "Insecure temporary file",
        group: "Python Security",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Insecure temporary file inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySecurityUnsafeDeserialization",
        name: "Unsafe deserialization",
        group: "Python Security",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Unsafe deserialization inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySetDuplicateItems",
        name: "Set Duplicate Items",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Set Duplicate Items inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyShadowingBuiltins",
        name: "Shadowing built-in names",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Shadowing built-in names inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyShadowingNames",
        name: "Shadowing Names",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Shadowing Names inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyStatementEffect",
        name: "Statement has no effect",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Statement has no effect inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PySyntaxError",
        name: "Syntax errors",
        group: "Syntax",
        default_severity: Severity::Error,
        description_html: "<p>Syntax errors inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyTypeChecker",
        name: "Incorrect type",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Incorrect type inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyUnboundLocalVariable",
        name: "Unbound Local Variable",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Unbound Local Variable inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyUnreachableCode",
        name: "Unreachable code",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Unreachable code inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyUnresolvedReferences",
        name: "Unresolved references",
        group: "Python",
        default_severity: Severity::Error,
        description_html: "<p>Unresolved references inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyUnusedImports",
        name: "Unused import",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>Unused import inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: true,
        options: &[],
    },
    Inspection {
        id: "PyUnusedLocal",
        name: "Unused local symbols",
        group: "Python",
        default_severity: Severity::WeakWarning,
        description_html: "<p>Unused local symbols inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyYAML",
        name: "YAML",
        group: "Python",
        default_severity: Severity::Warning,
        description_html: "<p>YAML inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "PyYieldOutsideFunction",
        name: "Yield Outside Function",
        group: "Python",
        default_severity: Severity::Error,
        description_html: "<p>Yield Outside Function inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "SpellCheckingInspection",
        name: "Typo",
        group: "Proofreading",
        default_severity: Severity::Typo,
        description_html: "<p>Typo inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
    Inspection {
        id: "syntax",
        name: "Syntax errors",
        group: "Syntax",
        default_severity: Severity::Error,
        description_html: "<p>Syntax errors inspection.</p><p>Configure its severity and included or excluded file scopes in the inspection profile. Suppression comments are supported. Syntax errors cannot be suppressed.</p>",
        cleanup: false,
        options: &[],
    },
];
pub fn inspection(id: &str) -> Option<&'static Inspection> {
    REGISTRY.iter().find(|entry| entry.id == id)
}
pub fn canonical_id(code: &str) -> &str {
    if code == "syntax" {
        "PySyntaxError"
    } else if code.starts_with("PEP8:") {
        "PyPep8"
    } else {
        code
    }
}
pub fn matches_inspection(selected: &str, code: &str) -> bool {
    selected == "*"
        || selected == code
        || (selected == "PyPep8" && code.starts_with("PEP8:"))
        || (selected == "PySyntaxError" && code == "syntax")
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Policy {
    pub profile: Profile,
    pub severities: Profiles,
    pub root: PathBuf,
    pub batch: bool,
}
impl Policy {
    pub fn from_settings(
        settings: &Profiles,
        root: Option<&Path>,
        batch: bool,
    ) -> Result<Self, String> {
        Ok(Self {
            profile: settings.resolved(root)?,
            severities: settings.clone(),
            root: root.unwrap_or(Path::new("")).into(),
            batch,
        })
    }
    pub fn level(&self, path: &Path) -> HighlightingLevel {
        if self.batch {
            HighlightingLevel::All
        } else {
            self.severities.level(path)
        }
    }
    pub fn rule(&self, code: &str) -> Option<&rustpy_settings::inspection_profiles::Rule> {
        self.profile
            .inspections
            .get(code)
            .or_else(|| self.profile.inspections.get(canonical_id(code)))
    }
    pub fn enabled(&self, path: &Path, code: &str) -> bool {
        let relative = path
            .strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        self.rule(code)
            .is_none_or(|rule| rule.enabled && rule.matches(&relative))
    }
    pub fn apply(&self, path: &Path, problems: &mut Vec<Problem>) {
        let level = self.level(path);
        let relative = path
            .strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        problems.retain_mut(|problem| {
            let code = problem.diagnostic.code.as_str();
            if level == HighlightingLevel::None {
                return false;
            }
            if matches!(code, "syntax" | "PySyntaxError") {
                return true;
            }
            if level == HighlightingLevel::Syntax {
                return false;
            }
            if let Some(rule) = self.rule(code) {
                if !rule.enabled || !rule.matches(&relative) {
                    return false;
                }
                if let Some(severity) = rule
                    .severity
                    .as_deref()
                    .and_then(|name| self.severities.severity(name))
                {
                    problem.diagnostic.severity = severity;
                }
            }
            true
        });
    }
    pub fn severity_name(&self, code: &str) -> Option<String> {
        let name = self.rule(code)?.severity.as_ref()?;
        self.severities.severity(name).map(|_| name.clone())
    }
    pub fn line_length(&self, fallback: usize) -> usize {
        self.rule("PEP8:E501")
            .and_then(|rule| rule.options.get("max_line_length"))
            .and_then(|value| value.parse().ok())
            .filter(|length| (20..=10000).contains(length))
            .unwrap_or(fallback)
    }
}
/// Only identical fixes selected by the user are repeated; overlapping edits
/// are omitted, including two insertions at the same offset.
pub fn batch_edits(
    problems: &[Problem],
    inspection_id: Option<&str>,
    title: Option<&str>,
    cleanup_only: bool,
) -> Vec<(TextRange, String)> {
    let mut edits: Vec<(TextRange, String)> = Vec::new();
    for problem in problems {
        if inspection_id.is_some_and(|id| !matches_inspection(id, problem.diagnostic.code.as_str()))
        {
            continue;
        }
        if cleanup_only && !inspection(&problem.diagnostic.code).is_some_and(|entry| entry.cleanup)
        {
            continue;
        }
        let fix = match title {
            Some(title) => problem
                .fixes
                .iter()
                .find(|fix| fix.title == title && !fix.is_suppression()),
            None => problem.primary_fix(),
        };
        let Some(QuickFix {
            edits: candidate, ..
        }) = fix
        else {
            continue;
        };
        if candidate.iter().any(|(range, _)| {
            edits.iter().any(|(prior, _)| {
                prior.start() == range.start()
                    || prior
                        .intersect(*range)
                        .is_some_and(|overlap| !overlap.is_empty())
            })
        }) {
            continue;
        }
        edits.extend(candidate.iter().cloned());
    }
    edits
}
#[derive(Clone, Debug)]
pub struct Finding {
    pub path: PathBuf,
    pub line: usize,
    pub column: usize,
    pub diagnostic: rustpy_core::Diagnostic,
    pub severity_name: Option<String>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GroupBy {
    #[default]
    Directory,
    Inspection,
    Severity,
}
impl Finding {
    pub fn group(&self, group: GroupBy) -> String {
        match group {
            GroupBy::Directory => self
                .path
                .parent()
                .unwrap_or(Path::new(""))
                .display()
                .to_string(),
            GroupBy::Inspection => self.diagnostic.code.to_string(),
            GroupBy::Severity => self
                .severity_name
                .clone()
                .unwrap_or_else(|| self.diagnostic.severity.label().into()),
        }
    }
}
fn xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
fn uri_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"/:._-~".contains(&byte) {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}
pub fn export(findings: &[Finding], format: &str, profile: &str) -> Result<String, String> {
    match format {
        "XML" => {
            let mut out = format!("<inspections profile=\"{}\">\n", xml(profile));
            for finding in findings {
                out.push_str(&format!("<problem file=\"{}\" line=\"{}\" column=\"{}\" inspection=\"{}\" severity=\"{}\">{}</problem>\n",xml(&finding.path.display().to_string()),finding.line+1,finding.column+1,xml(&finding.diagnostic.code),xml(finding.severity_name.as_deref().unwrap_or(finding.diagnostic.severity.label())),xml(&finding.diagnostic.message)));
            }
            out.push_str("</inspections>\n");
            Ok(out)
        }
        "HTML" => {
            let mut out = format!(
                "<!doctype html><html><meta charset=\"utf-8\"><title>Inspection results</title><h1>{}</h1><table><tr><th>File</th><th>Position</th><th>Inspection</th><th>Severity</th><th>Message</th></tr>",
                xml(profile)
            );
            for f in findings {
                out.push_str(&format!(
                    "<tr><td>{}</td><td>{}:{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                    xml(&f.path.display().to_string()),
                    f.line + 1,
                    f.column + 1,
                    xml(&f.diagnostic.code),
                    xml(f
                        .severity_name
                        .as_deref()
                        .unwrap_or(f.diagnostic.severity.label())),
                    xml(&f.diagnostic.message)
                ));
            }
            out.push_str("</table></html>");
            Ok(out)
        }
        "SARIF" => {
            let rules: BTreeMap<_, _> = findings
                .iter()
                .map(|finding| {
                    (
                        finding.diagnostic.code.to_string(),
                        inspection(&finding.diagnostic.code)
                            .map(|entry| entry.name)
                            .unwrap_or("Inspection"),
                    )
                })
                .collect();
            let results:Vec<_>=findings.iter().map(|f|serde_json::json!({"ruleId":f.diagnostic.code.to_string(),"level":match f.diagnostic.severity{Severity::Error=>"error",Severity::Warning=>"warning",_=>"note"},"message":{"text":f.diagnostic.message},"properties":{"severity":f.severity_name.as_deref().unwrap_or(f.diagnostic.severity.label())},"locations":[{"physicalLocation":{"artifactLocation":{"uri":uri_path(&f.path)},"region":{"startLine":f.line+1,"startColumn":f.column+1}}}]})).collect();
            serde_json::to_string_pretty(&serde_json::json!({"$schema":"https://json.schemastore.org/sarif-2.1.0.json","version":"2.1.0","runs":[{"tool":{"driver":{"name":"RustPy","rules":rules.into_iter().map(|(id,name)|serde_json::json!({"id":id,"name":name})).collect::<Vec<_>>()}},"results":results}]})).map_err(|error|error.to_string())
        }
        _ => Err("Choose HTML, XML or SARIF".into()),
    }
}

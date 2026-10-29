//! Version-aware magic-method declaration contracts.
//! Primary references: php.net/manual/en/language.oop5.magic.php and
//! wiki.php.net/rfc/{return_types,magic-methods-signature} (__clone pre-8).
pub(super) struct MagicSignature {
    pub(super) name: &'static str,
    pub(super) tail: String,
    pub(super) is_static: bool,
    pub(super) soft_deprecated: bool,
}
pub(super) fn magic_signatures(version: (u8, u8)) -> Vec<MagicSignature> {
    let string = if version >= (7, 0) { "string " } else { "" };
    let mixed = if version >= (8, 0) { "mixed " } else { "" };
    let returns = |ty: &str, since: (u8, u8)| {
        if version >= since {
            format!(": {ty}")
        } else {
            String::new()
        }
    };
    let mut methods = Vec::new();
    let mut add = |name, params: String, ret: &str, since, is_static| {
        methods.push(MagicSignature {
            name,
            tail: format!("({params}){}", returns(ret, since)),
            is_static,
            soft_deprecated: version >= (8, 5) && matches!(name, "__sleep" | "__wakeup"),
        });
    };
    add("__construct", String::new(), "", (255, 255), false);
    add("__destruct", String::new(), "", (255, 255), false);
    add(
        "__call",
        format!("{string}$name, array $arguments"),
        "mixed",
        (8, 0),
        false,
    );
    add(
        "__callStatic",
        format!("{string}$name, array $arguments"),
        "mixed",
        (8, 0),
        true,
    );
    add("__get", format!("{string}$name"), "mixed", (8, 0), false);
    add(
        "__set",
        format!("{string}$name, {mixed}$value"),
        "void",
        (7, 1),
        false,
    );
    add("__isset", format!("{string}$name"), "bool", (7, 0), false);
    add("__unset", format!("{string}$name"), "void", (7, 1), false);
    add("__sleep", String::new(), "array", (7, 0), false);
    add("__wakeup", String::new(), "void", (7, 1), false);
    if version >= (7, 4) {
        add("__serialize", String::new(), "array", (7, 4), false);
        add("__unserialize", "array $data".into(), "void", (7, 4), false);
    }
    add("__toString", String::new(), "string", (7, 0), false);
    add("__invoke", String::new(), "", (255, 255), false);
    add(
        "__set_state",
        "array $properties".into(),
        "object",
        (7, 2),
        true,
    );
    add("__clone", String::new(), "void", (8, 0), false);
    add("__debugInfo", String::new(), "?array", (7, 1), false);
    methods
}

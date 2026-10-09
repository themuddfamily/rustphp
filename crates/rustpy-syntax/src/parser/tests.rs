use super::{parse, sexp};

fn check(src: &str, expected: &str) {
    let p = parse(src);
    let got = sexp(&p.syntax_node());
    assert_eq!(got, expected, "\nsource: {src:?}\nerrors: {:?}", p.errors());
    assert!(p.ok(), "unexpected errors for {src:?}: {:?}", p.errors());
}

fn errors(src: &str) -> Vec<String> {
    parse(src).errors().iter().map(|e| e.message.clone()).collect()
}

#[test]
fn roundtrip_preserves_text() {
    for src in ["x = 1\n", "if a:\n    b\n", "def f(a, *, b=1, **kw) -> int:\n    '''doc'''\n    return a\n", "f'{x!r:>{w}}' 'y'\n", "class C(Base, metaclass=M):\n  pass\n", "a = (1,\n  2)  # c\n\n", "   \n", "x = \"unterminated\n", ")", "def f(\n", "match x:\n  case [1, *r]:\n    pass\n"] {
        let p = std::panic::catch_unwind(|| parse(src)).unwrap_or_else(|_| panic!("parser panicked on {src:?}"));
        assert_eq!(p.syntax_node().text().to_string(), src, "roundtrip for {src:?}");
    }
}

#[test]
fn simple_statements() {
    check("x = 1\n", "(MODULE (ASSIGN_STMT (NAME_EXPR x) = (LITERAL_EXPR 1)))");
    check("a = b = c\n", "(MODULE (ASSIGN_STMT (NAME_EXPR a) = (NAME_EXPR b) = (NAME_EXPR c)))");
    check("x: int = 1\n", "(MODULE (ANN_ASSIGN_STMT (NAME_EXPR x) : (ANNOTATION (NAME_EXPR int)) = (LITERAL_EXPR 1)))");
    check("x += 1; y\n", "(MODULE (AUG_ASSIGN_STMT (NAME_EXPR x) += (LITERAL_EXPR 1)) ; (EXPR_STMT (NAME_EXPR y)))");
    check("pass\nbreak\ncontinue\n", "(MODULE (PASS_STMT pass) (BREAK_STMT break) (CONTINUE_STMT continue))");
    check("return\n", "(MODULE (RETURN_STMT return))");
    check("return a, b\n", "(MODULE (RETURN_STMT return (TUPLE_EXPR (NAME_EXPR a) , (NAME_EXPR b))))");
    check("raise E from e\n", "(MODULE (RAISE_STMT raise (NAME_EXPR E) from (NAME_EXPR e)))");
    check("global a, b\n", "(MODULE (GLOBAL_STMT global a , b))");
    check("del x[0], y\n", "(MODULE (DEL_STMT del (TUPLE_EXPR (SUBSCRIPT_EXPR (NAME_EXPR x) [ (LITERAL_EXPR 0) ]) , (NAME_EXPR y))))");
    check("assert x, 'm'\n", "(MODULE (ASSERT_STMT assert (NAME_EXPR x) , (STRING_EXPR 'm')))");
    check("x = yield\n", "(MODULE (ASSIGN_STMT (NAME_EXPR x) = (YIELD_EXPR yield)))");
    check("type Alias[T] = list[T]\n", "(MODULE (TYPE_ALIAS_STMT type Alias (TYPE_PARAM_LIST [ (TYPE_PARAM T) ]) = (SUBSCRIPT_EXPR (NAME_EXPR list) [ (NAME_EXPR T) ])))");
    check("type = 3\n", "(MODULE (ASSIGN_STMT (NAME_EXPR type) = (LITERAL_EXPR 3)))");
}

#[test]
fn imports() {
    check("import a.b as c, d\n", "(MODULE (IMPORT_STMT import (IMPORT_ALIAS (DOTTED_NAME a . b) as c) , (IMPORT_ALIAS (DOTTED_NAME d))))");
    check("from . import x\n", "(MODULE (IMPORT_FROM_STMT from (RELATIVE_LEVEL .) import (IMPORT_ALIAS x)))");
    check("from ..pkg.mod import (a as b,\n c)\n", "(MODULE (IMPORT_FROM_STMT from (RELATIVE_LEVEL . .) (DOTTED_NAME pkg . mod) import ( (IMPORT_ALIAS a as b) , (IMPORT_ALIAS c) )))");
    check("from m import *\n", "(MODULE (IMPORT_FROM_STMT from (DOTTED_NAME m) import *))");
}

#[test]
fn definitions() {
    check(
        "@dec\n@a.b(1)\nasync def f(a, b: int = 2, /, c=3, *args: int, d, **kw) -> None:\n    pass\n",
        "(MODULE (FUNC_DEF (DECORATORS (DECORATOR @ (NAME_EXPR dec)) (DECORATOR @ (CALL_EXPR (ATTRIBUTE_EXPR (NAME_EXPR a) . b) (ARG_LIST ( (ARG (LITERAL_EXPR 1)) ))))) async def f (PARAM_LIST ( (PARAM a) , (PARAM b : (ANNOTATION (NAME_EXPR int)) = (DEFAULT_VALUE (LITERAL_EXPR 2))) , (SLASH_SEPARATOR /) , (PARAM c = (DEFAULT_VALUE (LITERAL_EXPR 3))) , (STAR_PARAM * args : (ANNOTATION (NAME_EXPR int))) , (PARAM d) , (STAR_STAR_PARAM ** kw) )) -> (RETURN_ANNOTATION (LITERAL_EXPR None)) : (BLOCK (PASS_STMT pass))))",
    );
    check("def g[T: int, *Ts, **P](x): return x\n", "(MODULE (FUNC_DEF def g (TYPE_PARAM_LIST [ (TYPE_PARAM T : (ANNOTATION (NAME_EXPR int))) , (TYPE_VAR_TUPLE_PARAM * Ts) , (PARAM_SPEC_PARAM ** P) ]) (PARAM_LIST ( (PARAM x) )) : (BLOCK (RETURN_STMT return (NAME_EXPR x)))))");
    check("class C(B, metaclass=M):\n    x = 1\n", "(MODULE (CLASS_DEF class C (ARG_LIST ( (ARG (NAME_EXPR B)) , (KEYWORD_ARG metaclass = (NAME_EXPR M)) )) : (BLOCK (ASSIGN_STMT (NAME_EXPR x) = (LITERAL_EXPR 1)))))");
    check("lambda a, *b, c=1: a\n", "(MODULE (EXPR_STMT (LAMBDA_EXPR lambda (PARAM_LIST (PARAM a) , (STAR_PARAM * b) , (PARAM c = (DEFAULT_VALUE (LITERAL_EXPR 1)))) : (NAME_EXPR a))))");
}

#[test]
fn compound_statements() {
    check("if a:\n  b\nelif c:\n  d\nelse:\n  e\n", "(MODULE (IF_STMT if (NAME_EXPR a) : (BLOCK (EXPR_STMT (NAME_EXPR b))) (ELIF_CLAUSE elif (NAME_EXPR c) : (BLOCK (EXPR_STMT (NAME_EXPR d)))) (ELSE_CLAUSE else : (BLOCK (EXPR_STMT (NAME_EXPR e))))))");
    check("while x: pass\nelse: pass\n", "(MODULE (WHILE_STMT while (NAME_EXPR x) : (BLOCK (PASS_STMT pass)) (ELSE_CLAUSE else : (BLOCK (PASS_STMT pass)))))");
    check("for i, j in x, y: pass\n", "(MODULE (FOR_STMT for (TUPLE_EXPR (NAME_EXPR i) , (NAME_EXPR j)) in (TUPLE_EXPR (NAME_EXPR x) , (NAME_EXPR y)) : (BLOCK (PASS_STMT pass))))");
    check("try:\n  a\nexcept* E as e:\n  b\nexcept:\n  c\nelse:\n  d\nfinally:\n  e\n", "(MODULE (TRY_STMT try : (BLOCK (EXPR_STMT (NAME_EXPR a))) (EXCEPT_CLAUSE except * (NAME_EXPR E) as e : (BLOCK (EXPR_STMT (NAME_EXPR b)))) (EXCEPT_CLAUSE except : (BLOCK (EXPR_STMT (NAME_EXPR c)))) (ELSE_CLAUSE else : (BLOCK (EXPR_STMT (NAME_EXPR d)))) (FINALLY_CLAUSE finally : (BLOCK (EXPR_STMT (NAME_EXPR e))))))");
    check("with open(f) as a, b: pass\n", "(MODULE (WITH_STMT with (WITH_ITEM (CALL_EXPR (NAME_EXPR open) (ARG_LIST ( (ARG (NAME_EXPR f)) ))) as (NAME_EXPR a)) , (WITH_ITEM (NAME_EXPR b)) : (BLOCK (PASS_STMT pass))))");
    check("with (a as b, c):\n  pass\n", "(MODULE (WITH_STMT with ( (WITH_ITEM (NAME_EXPR a) as (NAME_EXPR b)) , (WITH_ITEM (NAME_EXPR c)) ) : (BLOCK (PASS_STMT pass))))");
    check("with (a, b):\n  pass\n", "(MODULE (WITH_STMT with ( (WITH_ITEM (NAME_EXPR a)) , (WITH_ITEM (NAME_EXPR b)) ) : (BLOCK (PASS_STMT pass))))");
    check("async with a: pass\n", "(MODULE (WITH_STMT async with (WITH_ITEM (NAME_EXPR a)) : (BLOCK (PASS_STMT pass))))");
}

#[test]
fn expressions_precedence() {
    check("a + b * c ** -d\n", "(MODULE (EXPR_STMT (BINARY_EXPR (NAME_EXPR a) + (BINARY_EXPR (NAME_EXPR b) * (BINARY_EXPR (NAME_EXPR c) ** (UNARY_EXPR - (NAME_EXPR d)))))))");
    check("a < b <= c is not d not in e\n", "(MODULE (EXPR_STMT (COMPARE_EXPR (NAME_EXPR a) (COMPARE_OP <) (NAME_EXPR b) (COMPARE_OP <=) (NAME_EXPR c) (COMPARE_OP is not) (NAME_EXPR d) (COMPARE_OP not in) (NAME_EXPR e))))");
    check("not a or b and c\n", "(MODULE (EXPR_STMT (BOOL_OP_EXPR (NOT_EXPR not (NAME_EXPR a)) or (BOOL_OP_EXPR (NAME_EXPR b) and (NAME_EXPR c)))))");
    check("x if c else y if d else z\n", "(MODULE (EXPR_STMT (CONDITIONAL_EXPR (NAME_EXPR x) if (NAME_EXPR c) else (CONDITIONAL_EXPR (NAME_EXPR y) if (NAME_EXPR d) else (NAME_EXPR z)))))");
    check("a | b ^ c & d << e\n", "(MODULE (EXPR_STMT (BINARY_EXPR (NAME_EXPR a) | (BINARY_EXPR (NAME_EXPR b) ^ (BINARY_EXPR (NAME_EXPR c) & (BINARY_EXPR (NAME_EXPR d) << (NAME_EXPR e)))))))");
    check("await f()\n", "(MODULE (EXPR_STMT (AWAIT_EXPR await (CALL_EXPR (NAME_EXPR f) (ARG_LIST ( ))))))");
    check("(y := f(x))\n", "(MODULE (EXPR_STMT (PAREN_EXPR ( (NAMED_EXPR (NAME_EXPR y) := (CALL_EXPR (NAME_EXPR f) (ARG_LIST ( (ARG (NAME_EXPR x)) )))) ))))");
    check("a.b.c[1:2, ::3][x]\n", "(MODULE (EXPR_STMT (SUBSCRIPT_EXPR (SUBSCRIPT_EXPR (ATTRIBUTE_EXPR (ATTRIBUTE_EXPR (NAME_EXPR a) . b) . c) [ (SLICE_LIST (SLICE_EXPR (LITERAL_EXPR 1) : (LITERAL_EXPR 2)) , (SLICE_EXPR : : (LITERAL_EXPR 3))) ]) [ (NAME_EXPR x) ])))");
    check("f(a, *b, k=1, **c)\n", "(MODULE (EXPR_STMT (CALL_EXPR (NAME_EXPR f) (ARG_LIST ( (ARG (NAME_EXPR a)) , (STAR_ARG * (NAME_EXPR b)) , (KEYWORD_ARG k = (LITERAL_EXPR 1)) , (STAR_STAR_ARG ** (NAME_EXPR c)) )))))");
    check("f(x for x in y if x)\n", "(MODULE (EXPR_STMT (CALL_EXPR (NAME_EXPR f) (ARG_LIST ( (GENERATOR_EXPR (NAME_EXPR x) (COMP_FOR for (NAME_EXPR x) in (NAME_EXPR y)) (COMP_IF if (NAME_EXPR x))) )))))");
}

#[test]
fn displays_and_comprehensions() {
    check("[]\n", "(MODULE (EXPR_STMT (LIST_EXPR [ ])))");
    check("[1, *a,]\n", "(MODULE (EXPR_STMT (LIST_EXPR [ (LITERAL_EXPR 1) , (STAR_EXPR * (NAME_EXPR a)) , ])))");
    check("[x async for x in y]\n", "(MODULE (EXPR_STMT (LIST_COMP [ (NAME_EXPR x) (COMP_FOR async for (NAME_EXPR x) in (NAME_EXPR y)) ])))");
    check("{}\n", "(MODULE (EXPR_STMT (DICT_EXPR { })))");
    check("{**a, **b, 1: 2}\n", "(MODULE (EXPR_STMT (DICT_EXPR { (DICT_UNPACK ** (NAME_EXPR a)) , (DICT_UNPACK ** (NAME_EXPR b)) , (DICT_ITEM (LITERAL_EXPR 1) : (LITERAL_EXPR 2)) })))");
    check("{1: 2, **d}\n", "(MODULE (EXPR_STMT (DICT_EXPR { (DICT_ITEM (LITERAL_EXPR 1) : (LITERAL_EXPR 2)) , (DICT_UNPACK ** (NAME_EXPR d)) })))");
    check("{k: v for k, v in d}\n", "(MODULE (EXPR_STMT (DICT_COMP { (DICT_ITEM (NAME_EXPR k) : (NAME_EXPR v)) (COMP_FOR for (TUPLE_EXPR (NAME_EXPR k) , (NAME_EXPR v)) in (NAME_EXPR d)) })))");
    check("{1, 2}\n", "(MODULE (EXPR_STMT (SET_EXPR { (LITERAL_EXPR 1) , (LITERAL_EXPR 2) })))");
    check("{x for x in y}\n", "(MODULE (EXPR_STMT (SET_COMP { (NAME_EXPR x) (COMP_FOR for (NAME_EXPR x) in (NAME_EXPR y)) })))");
    check("()\n", "(MODULE (EXPR_STMT (TUPLE_EXPR ( ))))");
    check("(1,)\n", "(MODULE (EXPR_STMT (TUPLE_EXPR ( (LITERAL_EXPR 1) , ))))");
    check("(1)\n", "(MODULE (EXPR_STMT (PAREN_EXPR ( (LITERAL_EXPR 1) ))))");
    check("(x for x in y)\n", "(MODULE (EXPR_STMT (GENERATOR_EXPR ( (NAME_EXPR x) (COMP_FOR for (NAME_EXPR x) in (NAME_EXPR y)) ))))");
}

#[test]
fn strings_and_fstrings() {
    check("'a' \"b\"\n", "(MODULE (EXPR_STMT (CONCAT_STRING_EXPR (STRING_EXPR 'a') (STRING_EXPR \"b\"))))");
    check("f'a{x!r:>{w}}b'\n", "(MODULE (EXPR_STMT (FSTRING_EXPR f' a (FSTRING_REPLACEMENT { (NAME_EXPR x) (FSTRING_CONVERSION ! r) (FSTRING_FORMAT_SPEC : > (FSTRING_REPLACEMENT { (NAME_EXPR w) })) }) b ')))");
    check("f'{x=}'\n", "(MODULE (EXPR_STMT (FSTRING_EXPR f' (FSTRING_REPLACEMENT { (NAME_EXPR x) = }) ')))");
    check("f'{a, b}'\n", "(MODULE (EXPR_STMT (FSTRING_EXPR f' (FSTRING_REPLACEMENT { (TUPLE_EXPR (NAME_EXPR a) , (NAME_EXPR b)) }) ')))");
}

#[test]
fn match_statement() {
    check(
        "match p:\n  case [1, *rest] | (2, 3):\n    pass\n  case {'k': v, **r}:\n    pass\n  case Point(x=0, y) as pt if pt:\n    pass\n  case -1 | 2+3j | None | a.b:\n    pass\n  case _:\n    pass\n",
        "(MODULE (MATCH_STMT match (NAME_EXPR p) : (CASE_CLAUSE case (MATCH_OR_PATTERN (MATCH_SEQUENCE_PATTERN [ (MATCH_VALUE_PATTERN 1) , (MATCH_STAR_PATTERN * rest) ]) | (MATCH_SEQUENCE_PATTERN ( (MATCH_VALUE_PATTERN 2) , (MATCH_VALUE_PATTERN 3) ))) : (BLOCK (PASS_STMT pass))) (CASE_CLAUSE case (MATCH_MAPPING_PATTERN { (MATCH_MAPPING_ITEM (STRING_EXPR 'k') : (MATCH_CAPTURE_PATTERN v)) , (MATCH_MAPPING_REST ** r) }) : (BLOCK (PASS_STMT pass))) (CASE_CLAUSE case (MATCH_AS_PATTERN (MATCH_CLASS_PATTERN Point ( (MATCH_KEYWORD_PATTERN x = (MATCH_VALUE_PATTERN 0)) , (MATCH_CLASS_ARG (MATCH_CAPTURE_PATTERN y)) )) as pt) (GUARD if (NAME_EXPR pt)) : (BLOCK (PASS_STMT pass))) (CASE_CLAUSE case (MATCH_OR_PATTERN (MATCH_VALUE_PATTERN - 1) | (MATCH_VALUE_PATTERN 2 + 3j) | (MATCH_SINGLETON_PATTERN None) | (MATCH_VALUE_PATTERN a . b)) : (BLOCK (PASS_STMT pass))) (CASE_CLAUSE case (MATCH_WILDCARD_PATTERN _) : (BLOCK (PASS_STMT pass)))))",
    );
    check("match = 1\nmatch(x)\nmatch.y\n", "(MODULE (ASSIGN_STMT (NAME_EXPR match) = (LITERAL_EXPR 1)) (EXPR_STMT (CALL_EXPR (NAME_EXPR match) (ARG_LIST ( (ARG (NAME_EXPR x)) )))) (EXPR_STMT (ATTRIBUTE_EXPR (NAME_EXPR match) . y)))");
    check("match x, y:\n  case a, b:\n    pass\n", "(MODULE (MATCH_STMT match (TUPLE_EXPR (NAME_EXPR x) , (NAME_EXPR y)) : (CASE_CLAUSE case (MATCH_SEQUENCE_PATTERN (MATCH_CAPTURE_PATTERN a) , (MATCH_CAPTURE_PATTERN b)) : (BLOCK (PASS_STMT pass)))))");
}

#[test]
fn error_recovery() {
    let e = errors("def f(:\n  pass\n");
    assert!(e.contains(&"expected parameter".to_string()), "{e:?}");
    assert!(e.contains(&"'(' was never closed".to_string()), "{e:?}");
    let e = errors("if x\n  y\n");
    assert!(e.iter().any(|m| m.contains("expected ':'")), "{e:?}");
    let e = errors("x = (1, 2\ny = 3\n");
    assert!(!e.is_empty());
    let p = parse("def f():\npass\n");
    assert!(p.errors().iter().any(|e| e.message.contains("indented block")));
    // Subsequent statements still parse after an error.
    let p = parse("x = = 1\ny = 2\n");
    assert!(!p.ok());
    assert!(sexp(&p.syntax_node()).contains("(ASSIGN_STMT (NAME_EXPR y) = (LITERAL_EXPR 2))"));
    // Never panics on garbage.
    for src in ["(((", "def", "class :", "@\n", "if if if", "x[", "f(a=", "'''", "match x:\n  case", "lambda", "a.", "yield from", "for in x: pass", "try:\n pass\n", "\t\t", "}"] {
        let _ = parse(src);
    }
}

#[test]
fn unexpected_indent_inside_a_block_is_recovered() {
    // A block's statement loop used to spin on the INDENT until the parser's
    // step limit panicked; it now recovers like the module-level loop.
    for src in ["if a:\n    x\n        y\n", "def f():\n    x = 1\n        y = 2\n            z = 3\n    w = 4\nv = 5\n"] {
        let p = std::panic::catch_unwind(|| parse(src)).unwrap_or_else(|_| panic!("parser panicked on {src:?}"));
        assert_eq!(p.syntax_node().text().to_string(), src);
        assert_eq!(p.errors().iter().filter(|e| e.message == "unexpected indent").count(), 1, "{:?}", p.errors());
    }
    let src = "def f():\n    x = 1\n        y = 2\n    z = 3\n";
    let tree = sexp(&parse(src).syntax_node());
    assert!(tree.contains("(ERROR y = 2) (ASSIGN_STMT (NAME_EXPR z) = (LITERAL_EXPR 3))"), "{tree}");
}

#[test]
fn decorated_class_and_nested_blocks() {
    let src = "class A:\n    @property\n    def x(self):\n        if self:\n            return 1\n        return 2\n\n    y = 3\n";
    let p = parse(src);
    assert!(p.ok(), "{:?}", p.errors());
    assert_eq!(p.syntax_node().text().to_string(), src);
    let s = sexp(&p.syntax_node());
    assert!(s.starts_with("(MODULE (CLASS_DEF class A : (BLOCK (FUNC_DEF (DECORATORS (DECORATOR @ (NAME_EXPR property))) def x"));
    assert!(s.ends_with("(ASSIGN_STMT (NAME_EXPR y) = (LITERAL_EXPR 3)))))"));
}

/// Parses the local CPython standard library (if present) as a smoke corpus.
#[test]
fn parses_stdlib_without_panics() {
    let dirs = ["/usr/lib/python3.12", "/usr/lib/python3.13", "/usr/lib/python3.11"];
    let Some(dir) = dirs.iter().find(|d| std::path::Path::new(d).is_dir()) else { return };
    let mut files = Vec::new();
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if p.is_dir() {
                    if !matches!(name, "test" | "tests" | "lib2to3" | "__pycache__" | "site-packages" | "idlelib" | "badsyntax") {
                        walk(&p, out);
                    }
                } else if p.extension().and_then(|e| e.to_str()) == Some("py") && !name.starts_with("bad") {
                    out.push(p);
                }
            }
        }
    }
    walk(std::path::Path::new(dir), &mut files);
    let mut with_errors = Vec::new();
    for f in &files {
        let Ok(bytes) = std::fs::read(f) else { continue };
        let Ok(src) = String::from_utf8(bytes) else { continue };
        let p = parse(&src);
        assert_eq!(p.syntax_node().text().to_string(), src, "roundtrip {}", f.display());
        if !p.ok() {
            with_errors.push(format!("{}: {}", f.display(), p.errors()[0].message));
        }
    }
    eprintln!("stdlib corpus: {} files, {} with errors", files.len(), with_errors.len());
    for e in with_errors.iter().take(60) {
        eprintln!("  {e}");
    }
    let ratio = with_errors.len() as f64 / files.len().max(1) as f64;
    assert!(ratio < 0.01, "{} of {} stdlib files had parse errors:\n{}", with_errors.len(), files.len(), with_errors.iter().take(40).cloned().collect::<Vec<_>>().join("\n"));
}


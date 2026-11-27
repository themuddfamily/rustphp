use super::*;

fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (rel, text) in files {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

fn real(root: &Path, rel: &str) -> PathBuf {
    root.join(rel).canonicalize_plain().unwrap()
}

fn target(root: &Path, importer: &str, source: &str, needle: &str) -> Option<PathBuf> {
    let at = source.find(needle).unwrap() + 1;
    js_alias_target(root, &root.join(importer), source, at)
}

const LARAVEL_VITE: &str = "import { defineConfig } from 'vite';\nimport laravel from 'laravel-vite-plugin';\nexport default defineConfig({ plugins: [laravel({ input: ['resources/js/app.ts'] })] });\n";

#[test]
fn laravel_vite_plugin_implies_at_resources_js() {
    let dir = project(&[
        ("vite.config.ts", LARAVEL_VITE),
        ("resources/js/app.ts", ""),
        ("resources/js/components/Foo.vue", "<template/>"),
        ("resources/js/stores/index.ts", "export {}"),
    ]);
    let root = dir.path();
    let aliases = js_aliases(root);
    assert_eq!(aliases.len(), 1);
    assert_eq!(aliases[0].find, "@");
    assert_eq!(aliases[0].origin, "laravel-vite-plugin");
    let src = "import Foo from '@/components/Foo.vue';\nimport store from '@/stores';\n";
    assert_eq!(
        target(root, "resources/js/app.ts", src, "@/components"),
        Some(real(root, "resources/js/components/Foo.vue"))
    );
    // Directory imports resolve to their index file.
    assert_eq!(
        target(root, "resources/js/app.ts", src, "@/stores"),
        Some(real(root, "resources/js/stores/index.ts"))
    );
}

#[test]
fn vite_resolve_alias_forms_are_evaluated_statically() {
    let config = r#"
import { fileURLToPath, URL } from 'node:url';
import path from 'path';
export default defineConfig({
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./resources/js', import.meta.url)),
      "~": path.resolve(__dirname, "resources", "ts"),
      components: path.join(__dirname, './resources/js/components'),
      '@images': '/resources/images',
      vue: 'vue/dist/vue.esm-bundler.js',
      ziggy: path.resolve('vendor/tightenco/ziggy'),
    },
  },
});
"#;
    let dir = project(&[
        ("vite.config.js", config),
        ("resources/js/app.js", ""),
        ("resources/js/components/Nav.vue", ""),
        ("resources/ts/util.ts", ""),
        ("resources/images/logo.svg", "<svg/>"),
        ("vendor/tightenco/ziggy/index.js", ""),
    ]);
    let root = dir.path();
    let finds: Vec<String> = js_aliases(root).into_iter().map(|a| a.find).collect();
    assert_eq!(finds, ["@", "~", "components", "@images", "ziggy"]);
    let src = "import Nav from 'components/Nav.vue';\nimport { u } from '~/util';\nimport logo from '@images/logo.svg?url';\nimport { createApp } from 'vue';\nimport { route } from 'ziggy';\n";
    assert_eq!(
        target(root, "resources/js/app.js", src, "components/"),
        Some(real(root, "resources/js/components/Nav.vue"))
    );
    assert_eq!(
        target(root, "resources/js/app.js", src, "~/util"),
        Some(real(root, "resources/ts/util.ts"))
    );
    // Vite query suffixes (`?url`, `?raw`) do not change the file.
    assert_eq!(
        target(root, "resources/js/app.js", src, "@images"),
        Some(real(root, "resources/images/logo.svg"))
    );
    // Package replacements are not project aliases.
    assert_eq!(target(root, "resources/js/app.js", src, "'vue'"), None);
    assert_eq!(
        target(root, "resources/js/app.js", src, "'ziggy'"),
        Some(real(root, "vendor/tightenco/ziggy/index.js"))
    );
}

#[test]
fn vite_array_aliases_and_mix_alias_calls() {
    let dir = project(&[
        (
            "vite.config.mjs",
            "export default { resolve: { alias: [ { find: '@', replacement: '/resources/js' }, { find: /^~(.*)$/, replacement: '$1' } ] } }",
        ),
        ("resources/js/lib/a.js", ""),
    ]);
    let root = dir.path();
    assert_eq!(
        target(
            root,
            "resources/js/app.js",
            "import a from '@/lib/a';",
            "@/lib"
        ),
        Some(real(root, "resources/js/lib/a.js"))
    );
    let mix = project(&[
        (
            "webpack.mix.js",
            "mix.js('resources/js/app.js', 'public/js').vue().alias({ '@': 'resources/js', '@shared': path.resolve(__dirname, 'resources/shared') });",
        ),
        ("resources/js/app.js", ""),
        ("resources/shared/Button.vue", ""),
    ]);
    let root = mix.path();
    // `mix.alias()` values are project-relative paths.
    let finds: Vec<String> = js_aliases(root).into_iter().map(|a| a.find).collect();
    assert!(finds.contains(&"@shared".to_string()), "{finds:?}");
    assert_eq!(
        target(
            root,
            "resources/js/app.js",
            "import B from '@shared/Button.vue';",
            "@shared"
        ),
        Some(real(root, "resources/shared/Button.vue"))
    );
}

#[test]
fn tsconfig_paths_with_comments_extends_and_multiple_targets() {
    let dir = project(&[
        (
            "tsconfig.base.json",
            "{\n  // shared\n  \"compilerOptions\": {\n    \"baseUrl\": \"./resources\",\n    \"paths\": {\n      \"@/*\": [\"js/*\", \"generated/*\"],\n      \"#config\": [\"js/config.ts\"], /* exact */\n    },\n  },\n}\n",
        ),
        ("tsconfig.json", "{ \"extends\": \"./tsconfig.base\", \"include\": [\"resources/**/*\"], }"),
        ("resources/js/app.ts", ""),
        ("resources/js/config.ts", ""),
        ("resources/generated/routes.ts", ""),
    ]);
    let root = dir.path();
    let src = "import routes from '@/routes';\nimport config from '#config';\n";
    // The second `paths` entry is tried when the first has no file.
    assert_eq!(
        target(root, "resources/js/app.ts", src, "@/routes"),
        Some(real(root, "resources/generated/routes.ts"))
    );
    assert_eq!(
        target(root, "resources/js/app.ts", src, "#config"),
        Some(real(root, "resources/js/config.ts"))
    );
    // TypeScript ESM `.js` specifiers name the `.ts` source.
    assert_eq!(
        target(
            root,
            "resources/js/app.ts",
            "import c from '@/config.js';",
            "@/config"
        ),
        Some(real(root, "resources/js/config.ts"))
    );
}

#[test]
fn conflicting_or_dynamic_declarations_drop_only_that_alias() {
    let dir = project(&[
        (
            "vite.config.js",
            "export default { resolve: { alias: { '@': '/resources/js', '~': process.env.ROOT } } }",
        ),
        ("jsconfig.json", r#"{"compilerOptions":{"paths":{"@/*":["assets/js/*"],"$lib/*":["resources/lib/*"]}}}"#),
        ("resources/js/a.js", ""),
        ("assets/js/a.js", ""),
        ("resources/lib/b.js", ""),
    ]);
    let root = dir.path();
    let finds: Vec<String> = js_aliases(root).into_iter().map(|a| a.find).collect();
    assert_eq!(finds, ["$lib"]);
    assert_eq!(
        target(root, "resources/js/a.js", "import a from '@/a';", "@/a"),
        None
    );
    assert_eq!(
        target(root, "resources/js/a.js", "import b from '$lib/b';", "$lib"),
        Some(real(root, "resources/lib/b.js"))
    );
    // Malformed JSON hides every alias rather than guessing.
    std::fs::write(root.join("jsconfig.json"), "{ \"compilerOptions\": ").unwrap();
    assert!(js_aliases(root).is_empty());
}

#[test]
fn import_specifier_forms() {
    let multi = "import {\n  a,\n  b,\n} from '@/lib/x';\n";
    assert_eq!(
        js_import_specifier_at(multi, multi.find("@/lib").unwrap() + 1).map(|(s, _)| s),
        Some("@/lib/x")
    );
    for (src, ok) in [
        ("import x from '@/a';", true),
        ("import '@/a';", true),
        ("export * from '@/a';", true),
        ("export { x } from '@/a';", true),
        ("const x = await import('@/a');", true),
        ("const x = require('@/a');", true),
        ("const x = '@/a';", false),
        ("// import x from y; '@/a'", false),
        ("console.log('import x from', '@/a');", false),
    ] {
        let at = src.find("@/a").unwrap() + 1;
        assert_eq!(js_import_specifier_at(src, at).is_some(), ok, "{src}");
    }
}

#[test]
fn unresolved_alias_imports_are_reported_once_with_their_range() {
    let dir = project(&[
        ("vite.config.js", LARAVEL_VITE),
        ("resources/js/components/Foo.vue", ""),
        ("resources/js/app.js", ""),
    ]);
    let root = dir.path();
    let src = "import Foo from '@/components/Foo.vue';\nimport Bar from '@/components/Bar.vue';\nimport { ref } from 'vue';\nimport x from './local';\nconst s = '@/components/Nope.vue';\n";
    let problems = js_import_problems(root, &root.join("resources/js/app.js"), src);
    assert_eq!(problems.len(), 1, "{problems:?}");
    let start = src.find("@/components/Bar").unwrap();
    assert_eq!(usize::from(problems[0].range.start()), start);
    assert_eq!(
        usize::from(problems[0].range.end()),
        start + "@/components/Bar.vue".len()
    );
    assert!(
        problems[0].message.contains("resources/js"),
        "{}",
        problems[0].message
    );
    // Outside the project, or for non-script files, nothing is inspected.
    let outside = tempfile::tempdir().unwrap();
    assert!(js_import_problems(root, &outside.path().join("a.js"), src).is_empty());
    assert!(js_import_problems(root, &root.join("resources/css/app.css"), src).is_empty());
    // A Vue SFC script block is inspected too.
    let vue = "<script setup>\nimport Bar from '@/components/Bar.vue';\n</script>\n<template><Bar/></template>\n";
    assert_eq!(
        js_import_problems(root, &root.join("resources/js/App.vue"), vue).len(),
        1
    );
}

#[test]
fn strip_jsonc_keeps_strings() {
    let text = "{ \"a\": \"http://x/*y*/\", // c\n \"b\": [1, 2,], }";
    let value: serde_json::Value = serde_json::from_str(&strip_jsonc(text)).unwrap();
    assert_eq!(value["a"], "http://x/*y*/");
    assert_eq!(value["b"], serde_json::json!([1, 2]));
}

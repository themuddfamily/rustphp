//! Framework/tool consumers through public analysis and document APIs.
//! Test execution is intentionally deferred to the central final feature gate.
use rustpy_analysis::inspections::{
    self, InspectionOptions, Problem,
    framework_tools::{Inputs, documents},
};
use rustpy_semantic::db::Analysis;
use std::{path::Path, sync::Arc};
fn inspect(source: &str, inputs: Inputs) -> Vec<Problem> {
    let db = Analysis::for_project(Path::new("/framework-inspections"));
    let id = db.set_file_text(Path::new("/framework-inspections/test_m.py"), source);
    inspections::inspect(
        &db,
        &db.file(id).unwrap(),
        &InspectionOptions {
            framework: Arc::new(inputs),
            ..Default::default()
        },
    )
}
fn count(problems: &[Problem], code: &str) -> usize {
    problems
        .iter()
        .filter(|p| p.diagnostic.code == code)
        .count()
}
#[test]
fn interpreter_state_is_explicit_and_missing_inventory_is_not_empty_inventory() {
    let p = inspect("pass\n", Inputs::default());
    assert_eq!(count(&p, "PyInterpreter"), 0);
    let p = inspect(
        "pass\n",
        Inputs {
            interpreter_checked: true,
            ..Default::default()
        },
    );
    assert_eq!(count(&p, "PyInterpreter"), 1, "{p:?}");
    let p = inspect(
        "pass\n",
        Inputs {
            interpreter_checked: true,
            interpreter: Some("/missing/python".into()),
            ..Default::default()
        },
    );
    assert!(
        p.iter()
            .any(|p| p.diagnostic.message.contains("Invalid Python")),
        "{p:?}"
    );
}
#[test]
fn pytest_fixture_mark_parametrize_and_yield_obligations_have_alias_authority() {
    let p = inspect(
        "import pytest as pt\n@pt.fixture\ndef resource():\n yield 1\n yield 2\n@pt.mark.unknown\n@pt.mark.parametrize('a,b',[(1,)])\ndef test_values(a,b,missing,resource):pass\n",
        Inputs {
            fixtures_complete: true,
            ..Default::default()
        },
    );
    for code in [
        "PytestUnknownMark",
        "PytestParametrize",
        "PytestUnknownFixture",
        "PytestYieldFixture",
    ] {
        assert!(count(&p, code) > 0, "{code}: {p:?}");
    }
    let p = inspect(
        "import pytest as pt\n@pt.fixture\ndef resource():yield 1\n@pt.mark.custom\n@pt.mark.parametrize('a,b',[(1,2)])\ndef test_values(a,b,resource,tmp_path,plugin_value):pass\n",
        Inputs {
            fixtures_complete: true,
            plugin_fixtures: vec!["plugin_value".into()],
            registered_marks: vec!["custom".into()],
            ..Default::default()
        },
    );
    for code in [
        "PytestUnknownMark",
        "PytestParametrize",
        "PytestUnknownFixture",
        "PytestYieldFixture",
    ] {
        assert_eq!(count(&p, code), 0, "{code}: {p:?}");
    }
}
#[test]
fn pytest_dynamic_plugins_and_fake_decorators_are_conservative() {
    let p = inspect("def test_value(plugin_fixture):pass\n", Inputs::default());
    assert_eq!(count(&p, "PytestUnknownFixture"), 0);
    let p = inspect(
        "class Fake:\n def fixture(self,f):return f\npytest=Fake()\n@pytest.fixture\ndef resource():\n yield 1\n yield 2\n",
        Inputs::default(),
    );
    assert_eq!(count(&p, "PytestYieldFixture"), 0, "{p:?}");
    let p = inspect(
        "import pytest\n@pytest.fixture\ndef resource():\n if flag:yield 1\n else:yield 2\n",
        Inputs::default(),
    );
    assert_eq!(count(&p, "PytestYieldFixture"), 0, "{p:?}");
}
#[test]
fn unittest_deprecated_alias_fix_requires_real_testcase_ancestry() {
    let p = inspect(
        "import unittest\nclass Example(unittest.TestCase):\n def test_value(self):self.assertEquals(1,1)\nclass Fake:\n def assertEquals(self,a,b):pass\nFake().assertEquals(1,1)\n",
        Inputs::default(),
    );
    assert_eq!(count(&p, "PyUnittestDeprecatedAlias"), 1, "{p:?}");
    assert!(p.iter().any(|p| {
        p.diagnostic.code == "PyUnittestDeprecatedAlias"
            && p.fixes
                .iter()
                .any(|f| f.edits.iter().any(|(_, v)| v == "assertEqual"))
    }));
}
#[test]
fn requirement_versions_packages_and_install_fix_use_shared_pep508_parser() {
    let inputs = Inputs {
        installed: Some(vec![("requests".into(), "1.0".into())]),
        ..Default::default()
    };
    let p = documents::inspect_with_inputs(
        "requests>=2\nmissing-package==1.0\ninvalid>=banana\n",
        Path::new("requirements.txt"),
        &inputs,
    );
    assert_eq!(count(&p, "PyPackageRequirements"), 2, "{p:?}");
    assert!(count(&p, "PyRequirementSpecifier") > 0, "{p:?}");
    assert!(
        p.iter()
            .flat_map(|p| &p.fixes)
            .any(|f| inspections::install_package_target(&f.title) == Some("requests>=2"))
    );
    let p = documents::inspect_with_inputs(
        "requests>=2\n",
        Path::new("requirements.txt"),
        &Inputs::default(),
    );
    assert_eq!(count(&p, "PyPackageRequirements"), 0);
}
#[test]
fn package_context_and_advisories_are_project_and_version_bound() {
    let temp = tempdir::TempDir::new("framework-tool-project").unwrap();
    std::fs::write(temp.path().join("requirements.txt"), "requests>=2\n").unwrap();
    let p = inspect(
        "import requests\nimport yaml\n",
        Inputs {
            root: Some(temp.path().into()),
            installed: Some(vec![("requests".into(), "1.0".into())]),
            vulnerabilities: vec![
                ("requests".into(), "1.0".into(), "OSV-TEST".into()),
                ("requests".into(), "2.0".into(), "STALE".into()),
            ],
            ..Default::default()
        },
    );
    assert_eq!(count(&p, "PyPackageRequirements"), 1, "{p:?}");
    assert_eq!(count(&p, "PyUnlistedDependency"), 1, "{p:?}");
    assert_eq!(count(&p, "PyVulnerablePackage"), 1, "{p:?}");
}
#[test]
fn pyproject_schema_and_setup_requirements_reject_invalid_shapes() {
    let p = documents::inspect(
        "[project]\nname=42\nversion='1.0'\ndependencies=['requests>=banana']\n[build-system]\nrequires='setuptools'\n",
        Path::new("pyproject.toml"),
    );
    assert!(count(&p, "PyProjectSchema") >= 2, "{p:?}");
    assert_eq!(count(&p, "PyRequirementSpecifier"), 1, "{p:?}");
    let p = documents::inspect(
        "[project]\nname='sample'\nversion='1.0'\ndependencies=['requests>=2']\n[build-system]\nrequires=['setuptools>=64']\n",
        Path::new("pyproject.toml"),
    );
    assert!(p.is_empty(), "{p:?}");
    let p = inspect(
        "from setuptools import setup\nsetup(name=42,install_requires=['requests>=banana'])\n",
        Inputs::default(),
    );
    assert_eq!(count(&p, "PySetupSchema"), 1, "{p:?}");
    assert_eq!(count(&p, "PyRequirementSpecifier"), 1, "{p:?}");
}
#[test]
fn json_schema_validates_required_type_enum_and_local_refs() {
    let schema = serde_json::json!({"type":"object","required":["name"],"properties":{"name":{"type":"string"},"mode":{"$ref":"#/$defs/mode"}},"additionalProperties":false,"$defs":{"mode":{"enum":["safe","fast"]}}});
    let p = documents::inspect_json_schema(r#"{"name":1,"mode":"bad","extra":true}"#, &schema);
    assert_eq!(count(&p, "JsonSchema"), 3, "{p:?}");
    assert!(documents::inspect_json_schema(r#"{"name":"ok","mode":"safe"}"#, &schema).is_empty());
}
#[test]
fn github_actions_schema_uses_yaml_tree_not_comment_substrings() {
    let p = documents::inspect(
        "on: push\njobs:\n  test:\n    steps:\n      - run: echo ok\n        uses: actions/checkout@v4\n",
        Path::new(".github/workflows/test.yml"),
    );
    assert_eq!(count(&p, "YamlSchema"), 2, "{p:?}");
    let p = documents::inspect(
        "on: push\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n      - run: echo ok\n",
        Path::new(".github/workflows/test.yml"),
    );
    assert!(p.is_empty(), "{p:?}");
}
#[test]
fn docker_env_ignore_and_editorconfig_checks_have_safe_fixes() {
    let p = documents::inspect(
        "FROM ubuntu\nFROM ubuntu:24.04 AS base\nFROM base\n",
        Path::new("Dockerfile"),
    );
    assert_eq!(count(&p, "Dockerfile"), 1, "{p:?}");
    let p = documents::inspect("TOKEN=value\nTOKEN=other\n", Path::new(".env"));
    assert_eq!(count(&p, "EnvFile"), 1);
    assert_eq!(p[0].fixes[0].edits[0].1, "");
    let p = documents::inspect("target/\ntarget/\n", Path::new(".gitignore"));
    assert_eq!(count(&p, "GitIgnorePattern"), 1);
    let p = documents::inspect(
        "root=true\n[*]\nindent_style=other\nend_of_line=crlf\n",
        Path::new(".editorconfig"),
    );
    assert_eq!(count(&p, "EditorConfig"), 1, "{p:?}");
}
#[test]
fn markdown_links_headers_and_todo_are_document_consumers() {
    let p = documents::inspect(
        "# Start\n### Jump\n[missing](missing-file.md)\n<!-- TODO finish -->\n",
        Path::new("/framework-inspections/README.md"),
    );
    assert_eq!(count(&p, "Markdown"), 2, "{p:?}");
    assert_eq!(count(&p, "TodoComment"), 1);
    let p = inspect("# FIXME implement\nvalue=1\n", Inputs::default());
    assert_eq!(count(&p, "TodoComment"), 1, "{p:?}");
}
#[test]
fn framework_constructors_are_canonical_and_dynamic_calls_are_not_guessed() {
    let p = inspect(
        "from fastapi import Depends\nfrom pydantic import Field\nfrom django.db.models import ForeignKey,CharField\nfrom sqlalchemy.orm import relationship\ndef make_dependency()->int:return 1\nDepends(make_dependency())\nField(1,default_factory=list)\nForeignKey('User')\nCharField(max_length=-1)\nrelationship(42)\n",
        Inputs::default(),
    );
    for code in [
        "PyFastApiDependency",
        "PyPydantic",
        "PyDjangoModel",
        "PySqlAlchemyModel",
    ] {
        assert!(count(&p, code) > 0, "{code}: {p:?}");
    }
    let p = inspect(
        "def Depends(value):return value\nDepends(make_dependency())\n",
        Inputs::default(),
    );
    assert_eq!(count(&p, "PyFastApiDependency"), 0, "{p:?}");
}
#[test]
fn django_template_catalog_respects_load_scopes_filters_and_url_names() {
    let inputs = Inputs {
        django_complete: true,
        template_tags: vec!["load".into(), "url".into()],
        template_filters: vec!["lower".into()],
        url_names: vec!["home".into()],
        template_libraries: vec![("custom".into(), vec!["greet".into()], vec!["pretty".into()])],
        ..Default::default()
    };
    let p = documents::inspect_with_inputs(
        "{% greet %}{{ value|pretty }}{% url 'missing' %}",
        Path::new("templates/page.html"),
        &inputs,
    );
    assert_eq!(count(&p, "DjangoTemplate"), 3, "{p:?}");
    let p = documents::inspect_with_inputs(
        "{% load custom %}{% greet %}{{ value|pretty|lower }}{% url 'home' %}{{ 'text|fake' }}",
        Path::new("templates/page.html"),
        &inputs,
    );
    assert_eq!(count(&p, "DjangoTemplate"), 0, "{p:?}");
    assert!(
        documents::inspect_with_inputs(
            "{% unknown_tag %}",
            Path::new("templates/page.html"),
            &Inputs::default()
        )
        .is_empty()
    );
}
#[test]
fn copyright_uses_the_existing_header_planner_and_supplies_a_real_edit() {
    let p = inspect(
        "value=1\n",
        Inputs {
            copyright_template: Some("Copyright (c) $today.year Example".into()),
            copyright_year: "2026".into(),
            ..Default::default()
        },
    );
    assert_eq!(count(&p, "Copyright"), 1, "{p:?}");
    assert!(
        p.iter()
            .filter(|p| p.diagnostic.code == "Copyright")
            .flat_map(|p| &p.fixes)
            .any(|f| f
                .edits
                .iter()
                .any(|(_, text)| text.contains("2026 Example")))
    );
}

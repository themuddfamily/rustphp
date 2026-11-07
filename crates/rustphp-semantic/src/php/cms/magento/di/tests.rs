//! Schema-shaped source fixtures from Adobe's documented DI/plugin contract;
//! no fixture requires Magento/PHP execution.
use super::*;
fn snapshot(files: &[(&str, &str)]) -> Snapshot {
    let root = Path::new("/project");
    let sources = files
        .iter()
        .map(|(p, t)| (root.join(p), Arc::<str>::from(*t)))
        .collect();
    build(
        root,
        Snapshot {
            sources,
            ..Snapshot::default()
        },
    )
}
const A: &str = "<config><module name='Vendor_A'/></config>";
const B:&str="<config><module name='Vendor_B'><sequence><module name='Vendor_A'/></sequence></module></config>";
const ENABLED: &str = "<?php return ['modules'=>['Vendor_A'=>1,'Vendor_B'=>1]];";
#[test]
fn disabled_override_keeps_type_and_exact_original_attribute_ranges() {
    let a="<config><type name='App\\Subject'><plugin name='audit' type='App\\Audit' sortOrder='7'/></type></config>";
    let b =
        "<config><type name='App\\Subject'><plugin name='audit' disabled='true'/></type></config>";
    let s = snapshot(&[
        ("app/etc/config.php", ENABLED),
        ("app/code/Vendor/A/etc/module.xml", A),
        ("vendor/vendor/b/etc/module.xml", B),
        ("app/code/Vendor/A/etc/di.xml", a),
        ("vendor/vendor/b/etc/di.xml", b),
    ]);
    assert!(!s.incomplete, "{:?}", s.errors);
    let r = &s.relations[0];
    assert_eq!(r.implementation, "App\\Audit");
    assert!(r.certain);
    assert_eq!(r.module.as_deref(), Some("Vendor_B"));
    assert!(matches!(
        r.kind,
        Kind::Plugin {
            disabled: true,
            sort_order: Some(7),
            ..
        }
    ));
    assert_eq!(r.declarations.len(), 2);
    for site in &r.declarations {
        assert_eq!(&s.sources[&site.path][site.range.clone()], "audit")
    }
    let site = r.implementation_site.as_ref().unwrap();
    assert_eq!(&s.sources[&site.path][site.range.clone()], "App\\Audit");
    assert_eq!(s.for_class("App\\Audit", &[]).len(), 1);
}
#[test]
fn global_area_overrides_never_leak_between_areas() {
    let s=snapshot(&[("app/etc/config.php",ENABLED),("app/code/Vendor/A/etc/module.xml",A),("vendor/vendor/b/etc/module.xml",B),("app/code/Vendor/A/etc/di.xml","<config><preference for='App\\Api' type='App\\Global'/><type name='App\\Subject'><plugin name='p' type='App\\Plugin'/></type></config>"),("vendor/vendor/b/etc/frontend/di.xml","<config><preference for='App\\Api' type='App\\Front'/><type name='App\\Subject'><plugin name='p' disabled='true'/></type></config>"),("vendor/vendor/b/etc/adminhtml/di.xml","<config><type name='App\\Subject'><plugin name='p' sortOrder='99'/></type></config>")]);
    let find = |area: &str, subject: &str| {
        s.relations
            .iter()
            .find(|r| r.area == area && r.subject == subject)
            .unwrap()
    };
    assert_eq!(find("frontend", "App\\Api").implementation, "App\\Front");
    assert_eq!(find("adminhtml", "App\\Api").implementation, "App\\Global");
    assert!(matches!(
        find("frontend", "App\\Subject").kind,
        Kind::Plugin { disabled: true, .. }
    ));
    assert!(matches!(
        find("adminhtml", "App\\Subject").kind,
        Kind::Plugin {
            disabled: false,
            sort_order: Some(99),
            ..
        }
    ));
}
#[test]
fn deployment_order_and_disabled_modules_are_authoritative_static_evidence() {
    let config =
        "<?php return array('modules'=>array('Vendor_B'=>1,'Vendor_A'=>1,'Vendor_Off'=>0));";
    let s = snapshot(&[
        ("app/etc/config.php", config),
        ("app/code/Vendor/A/etc/module.xml", A),
        ("app/code/Vendor/B/etc/module.xml", B),
        (
            "app/code/Vendor/Off/etc/module.xml",
            "<config><module name='Vendor_Off'/></config>",
        ),
        (
            "app/code/Vendor/A/etc/di.xml",
            "<config><preference for='App\\Api' type='App\\Last'/></config>",
        ),
        (
            "app/code/Vendor/B/etc/di.xml",
            "<config><preference for='App\\Api' type='App\\First'/></config>",
        ),
        (
            "app/code/Vendor/Off/etc/di.xml",
            "<config><preference for='App\\Api' type='App\\Disabled'/></config>",
        ),
    ]);
    assert_eq!(s.relations.len(), 1);
    assert_eq!(s.relations[0].implementation, "App\\Last");
    assert!(s.relations[0].certain);
}
#[test]
fn dynamic_deployment_is_not_executed_or_claimed_active() {
    let s=snapshot(&[("app/etc/config.php","<?php return require 'modules.php';"),("etc/module.xml",A),("etc/di.xml","<config><type name='App\\Subject'><plugin name='p' type='App\\Plugin'/></type></config>")]);
    assert_eq!(s.relations.len(), 1);
    assert!(!s.relations[0].certain);
    assert!(!s.errors.is_empty());
    assert!(deployment("<?php side_effect(); return ['modules'=>['A'=>1]];").is_none());
    assert!(deployment("<?php return ['modules'=>['A'=>1,'A'=>0]];").is_none());
}
#[test]
fn virtual_plugin_types_resolve_to_real_class_without_fabricated_range() {
    let s=snapshot(&[("app/etc/config.php","<?php return ['modules'=>['Vendor_A'=>1]];"),("etc/module.xml",A),("etc/di.xml","<config><virtualType name='VirtualPlugin' type='App\\Actual'/><type name='App\\Subject'><plugin name='p' type='VirtualPlugin'/><arguments><argument name='label' xsi:type='string'><![CDATA[hello <world>]]></argument></arguments></type></config>")]);
    let r = &s.relations[0];
    assert_eq!(r.implementation, "App\\Actual");
    let site = r.implementation_site.as_ref().unwrap();
    assert_eq!(&s.sources[&site.path][site.range.clone()], "App\\Actual");
    assert!(r.certain);
}
#[test]
fn malformed_xml_is_transactional_and_dtd_is_not_loaded() {
    assert!(xml::parse("<!DOCTYPE config SYSTEM 'file:///secret'><config/>").is_err());
    assert!(xml::parse("<config><preference for='A' type='B'/><type></config>").is_err());
    assert!(xml::parse("<config><type name='A' name='B'/></config>").is_err());
    let s = snapshot(&[
        ("etc/module.xml", A),
        (
            "etc/di.xml",
            "<config><preference for='A' type='B'/><type></config>",
        ),
    ]);
    assert!(s.relations.is_empty());
    assert!(s.incomplete);
}
#[test]
fn original_baselines_refuse_stale_xml_and_module_metadata() {
    let s = snapshot(&[
        ("etc/module.xml", A),
        (
            "etc/di.xml",
            "<config><preference for='A' type='B'/></config>",
        ),
    ]);
    assert!(s.is_current(|p| s.sources.get(p).map(|s| s.to_string())));
    assert!(!s.is_current(|p| if p.ends_with("module.xml") {
        Some("<config/>".into())
    } else {
        s.sources.get(p).map(|s| s.to_string())
    }));
}
#[test]
fn capture_reads_unsaved_xml_and_new_module_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("etc")).unwrap();
    std::fs::write(root.join("etc/module.xml"), A).unwrap();
    std::fs::write(root.join("etc/di.xml"), "<config/>").unwrap();
    let xml = "<config><preference for='App\\Api' type='App\\Unsaved'/></config>";
    let s = capture(root, &[(root.join("etc/di.xml"), xml.into())]);
    assert_eq!(s.relations[0].implementation, "App\\Unsaved");
    let site = s.relations[0].implementation_site.as_ref().unwrap();
    assert_eq!(&s.sources[&site.path][site.range.clone()], "App\\Unsaved");
}
#[test]
fn canceled_capture_returns_no_partial_markers() {
    let s = capture_with_cancel(Path::new("/project"), &[], || true);
    assert!(s.incomplete);
    assert!(s.relations.is_empty());
}
#[test]
fn xml_arguments_bom_entities_comments_and_plain_text_do_not_hide_di_records() {
    let s=snapshot(&[("etc/module.xml",A),("etc/di.xml","\u{feff}<?xml version='1.0'?><config><!-- <preference for='Fake' type='Fake'/> --><preference for='App&#92;Api' type='App\\Real'/><type name='App\\Api'><arguments><argument name='message' xsi:type='string'>ordinary text &amp; data</argument></arguments></type></config>")]);
    assert_eq!(s.relations.len(), 1);
    assert_eq!(s.relations[0].subject, "App\\Api");
    let site = &s.relations[0].subject_site;
    assert_eq!(&s.sources[&site.path][site.range.clone()], "App&#92;Api");
}
/// Shaped like Magento_Catalog's etc/di.xml: XML prolog, schema location,
/// comments, preferences, plugins with sortOrder and a virtual type.
#[test]
fn magento_catalog_shaped_di_xml_yields_preference_and_plugin_markers() {
    let di = r#"<?xml version="1.0"?>
<!--
/**
 * Copyright © Magento, Inc. All rights reserved.
 * See COPYING.txt for license details.
 */
-->
<config xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="urn:magento:framework:ObjectManager/etc/config.xsd">
    <preference for="Acme\Catalog\Api\ProductRepositoryInterface" type="Acme\Catalog\Model\ProductRepository" />
    <type name="Acme\Catalog\Model\Product">
        <plugin name="acme_catalog_product_price" type="Acme\Catalog\Plugin\ProductPricePlugin" sortOrder="10" />
        <arguments>
            <argument name="data" xsi:type="array">
                <item name="cache" xsi:type="boolean">true</item>
            </argument>
        </arguments>
    </type>
    <virtualType name="Acme\Catalog\Model\VirtualLogger" type="Monolog\Logger">
        <arguments>
            <argument name="name" xsi:type="string">acme</argument>
        </arguments>
    </virtualType>
</config>
"#;
    let s = snapshot(&[
        (
            "app/etc/config.php",
            "<?php\nreturn [\n    'modules' => [\n        'Acme_Catalog' => 1,\n    ],\n];\n",
        ),
        (
            "app/code/Acme/Catalog/etc/module.xml",
            r#"<?xml version="1.0"?>
<config xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="urn:magento:framework:Module/etc/module.xsd">
    <module name="Acme_Catalog">
        <sequence><module name="Magento_Catalog"/></sequence>
    </module>
</config>
"#,
        ),
        ("app/code/Acme/Catalog/etc/di.xml", di),
    ]);
    assert!(s.errors.is_empty(), "{:?}", s.errors);
    let preference = s
        .for_class("Acme\\Catalog\\Api\\ProductRepositoryInterface", &[])
        .into_iter()
        .find(|r| r.kind == Kind::Preference)
        .expect("preference on the interface");
    assert_eq!(
        preference.implementation,
        "Acme\\Catalog\\Model\\ProductRepository"
    );
    assert_eq!(preference.module.as_deref(), Some("Acme_Catalog"));
    let plugin = s
        .for_class("Acme\\Catalog\\Model\\Product", &[])
        .into_iter()
        .find(|r| matches!(r.kind, Kind::Plugin { .. }))
        .expect("plugin on the subject class");
    assert_eq!(
        plugin.implementation,
        "Acme\\Catalog\\Plugin\\ProductPricePlugin"
    );
    assert!(matches!(
        plugin.kind,
        Kind::Plugin {
            disabled: false,
            sort_order: Some(10),
            ..
        }
    ));
    let site = plugin.implementation_site.as_ref().unwrap();
    assert_eq!(
        &s.sources[&site.path][site.range.clone()],
        "Acme\\Catalog\\Plugin\\ProductPricePlugin"
    );
    // The plugin class itself sees the relation it implements.
    assert!(!s
        .for_class("Acme\\Catalog\\Plugin\\ProductPricePlugin", &[])
        .is_empty());
}
/// A captured app/code project lists each declaration once.
#[test]
fn captured_app_code_module_lists_each_plugin_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let write = |path: &str, text: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "composer.json",
        r#"{"require":{"magento/framework":"103.0.*"},"autoload":{"psr-4":{"Acme\\Catalog\\":"app/code/Acme/Catalog/"}}}"#,
    );
    write(
        "app/etc/config.php",
        "<?php\nreturn ['modules' => ['Acme_Catalog' => 1]];\n",
    );
    write(
        "app/code/Acme/Catalog/etc/module.xml",
        "<?xml version=\"1.0\"?>\n<config><module name=\"Acme_Catalog\"/></config>\n",
    );
    write(
        "app/code/Acme/Catalog/etc/di.xml",
        "<?xml version=\"1.0\"?>\n<config>\n    <type name=\"Acme\\Catalog\\Model\\Product\">\n        <plugin name=\"acme_catalog_product_price\" type=\"Acme\\Catalog\\Plugin\\ProductPricePlugin\" sortOrder=\"10\" />\n    </type>\n</config>\n",
    );
    let s = capture(root, &[]);
    let found = s.for_class("Acme\\Catalog\\Model\\Product", &[]);
    assert_eq!(found.len(), 1, "{found:#?}");
}

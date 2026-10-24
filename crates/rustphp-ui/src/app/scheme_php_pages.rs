//! Settings › Editor › Color Scheme › PHP / PHPDoc / Blade / Twig (roadmap
//! §2.3): rustphp-like demo text rendered with the scheme being edited and
//! the page's attribute list, editing through the shared attribute editor.

use rustphp_highlight::{php_attribute_page, HighlightTag, PhpSchemePage, PHP_ATTRIBUTE_KEYS};

use super::IdeApp;

/// Which language page is shown.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum LanguagePage {
    Php,
    PhpDoc,
    Blade,
    Twig,
}

/// Demo text of the PHP page: every PHP attribute appears at least once.
pub(super) const PHP_DEMO: &str = r#"<html>
<?php
declare(strict_types=1);

namespace App\Service;

use App\Contracts\Shape;

#[Attribute(Attribute::TARGET_CLASS)]
final class Circle extends Figure implements Shape
{
    public const float PI = 3.14159;
    private static int $count = 0;

    public function __construct(private readonly float $radius = 1.0) {}

    public function area(): float
    {
        $this->log("Area of {$this->name}: \t$radius\u{1F600}", level: 2);
        $result = self::PI * $this->radius ** 2 . '';
        $$dynamic = $_GET['r'] ?? __DIR__;
        $text = <<<EOT
            Radius: $this->radius
            EOT;
        $out = `ls -la`;
        static::$count++;
        parent::reset();
        return round((float) $result, 2) ?: \max(0, PHP_INT_MAX); // done
    }
}
?>
</html>
"#;

/// Demo text of the PHPDoc page.
pub(super) const PHPDOC_DEMO: &str = r#"<?php
/**
 * Calculates the shipping price.
 *
 * @param array<string, int> $items Item quantities by SKU
 * @param ?Address $address Delivery address
 * @return float The price
 * @throws \InvalidArgumentException
 * @deprecated Use {@see PriceCalculator} instead
 */
function shipping(array $items, ?Address $address): float {}
"#;

const BLADE_DEMO: &str = r#"@extends('layouts.app')

@section('content')
    <h1>{{ $title }}</h1>
    @foreach ($users as $user)
        <p>{!! $user->name !!}</p>
    @endforeach
    {{-- comment --}}
@endsection
"#;

const TWIG_DEMO: &str = r#"{% extends "base.html.twig" %}

{% block body %}
    <h1>{{ page.title|upper }}</h1>
    {% for user in users if user.active %}
        <li>{{ user.name ~ ' (' ~ loop.index ~ ')' }}</li>
        {% if user is defined and loop.index > 1 %}<a href="{{ path('home') }}">…</a>{% endif %}
    {% endfor %}
    {# comment #}
{% endblock %}
"#;

impl LanguagePage {
    fn title(self) -> &'static str {
        match self {
            LanguagePage::Php => "PHP",
            LanguagePage::PhpDoc => "PHPDoc",
            LanguagePage::Blade => "Blade",
            LanguagePage::Twig => "Twig",
        }
    }

    fn demo(self) -> &'static str {
        match self {
            LanguagePage::Php => PHP_DEMO,
            LanguagePage::PhpDoc => PHPDOC_DEMO,
            LanguagePage::Blade => BLADE_DEMO,
            LanguagePage::Twig => TWIG_DEMO,
        }
    }

    fn spans(self) -> Vec<rustphp_highlight::Span> {
        match self {
            LanguagePage::Php | LanguagePage::PhpDoc => {
                rustphp_highlight::highlight_php(self.demo())
            }
            LanguagePage::Twig => rustphp_highlight::highlight_twig(self.demo()),
            LanguagePage::Blade => rustphp_highlight::highlight_blade(self.demo()),
        }
    }

    /// The attributes listed on the page.
    pub(super) fn attributes(self) -> Vec<HighlightTag> {
        let page = match self {
            LanguagePage::Php => PhpSchemePage::Php,
            LanguagePage::PhpDoc => PhpSchemePage::PhpDoc,
            LanguagePage::Blade => PhpSchemePage::Blade,
            LanguagePage::Twig => PhpSchemePage::Twig,
        };
        PHP_ATTRIBUTE_KEYS
            .iter()
            .map(|(_, tag, _)| *tag)
            .filter(|tag| php_attribute_page(*tag) == Some(page))
            .collect()
    }
}

impl IdeApp {
    pub(super) fn page_scheme_language(&mut self, ui: &mut egui::Ui, page: LanguagePage) {
        let theme = self.theme.clone();
        ui.heading(page.title());
        ui.label(
            egui::RichText::new(format!(
                "Scheme: {} (choose the scheme on the Color Scheme page)",
                self.scheme.name
            ))
            .color(theme.text_dim)
            .small(),
        );
        if matches!(page, LanguagePage::Blade | LanguagePage::Twig) {
            ui.label(
                egui::RichText::new(format!(
                    "{} files are highlighted by a TextMate grammar when one is installed; \
                     these attributes are the shared language defaults the preview uses.",
                    page.title()
                ))
                .color(theme.text_dim)
                .small(),
            );
        }
        ui.separator();
        self.scheme_preview_of(ui, page.demo(), page.spans());
        ui.separator();
        let tags = page.attributes();
        if self
            .settings_ui
            .scheme_tag
            .is_some_and(|tag| !tags.contains(&tag))
        {
            self.settings_ui.scheme_tag = None;
        }
        ui.columns(2, |cols| {
            egui::ScrollArea::vertical()
                .id_salt(("scheme_language_tags", page.title()))
                .max_height(320.0)
                .show(&mut cols[0], |ui| {
                    for tag in &tags {
                        let style = self.scheme.style(*tag);
                        let color = style.fg.map(crate::theme::rgb).unwrap_or(theme.text);
                        let mut text =
                            egui::RichText::new(super::settings_ui::tag_label(*tag)).color(color);
                        if style.bold {
                            text = text.strong();
                        }
                        if style.italic {
                            text = text.italics();
                        }
                        if ui
                            .selectable_label(self.settings_ui.scheme_tag == Some(*tag), text)
                            .clicked()
                        {
                            self.settings_ui.scheme_tag = Some(*tag);
                        }
                    }
                });
            self.scheme_tag_editor(&mut cols[1]);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn php_demo_shows_every_php_attribute() {
        let used: Vec<HighlightTag> = rustphp_highlight::highlight_php(PHP_DEMO)
            .into_iter()
            .map(|s| s.tag)
            .collect();
        let missing: Vec<_> = LanguagePage::Php
            .attributes()
            .into_iter()
            // A demo with a stray control character would be confusing.
            .filter(|tag| *tag != HighlightTag::PhpBadCharacter && !used.contains(tag))
            .collect();
        assert!(missing.is_empty(), "missing from the PHP demo: {missing:?}");
        let used: Vec<HighlightTag> = rustphp_highlight::highlight_php(PHPDOC_DEMO)
            .into_iter()
            .map(|s| s.tag)
            .collect();
        for tag in LanguagePage::PhpDoc.attributes() {
            assert!(used.contains(&tag), "{tag:?} missing from the PHPDoc demo");
        }
    }

    #[test]
    fn pages_list_disjoint_php_attributes() {
        let php = LanguagePage::Php.attributes();
        let doc = LanguagePage::PhpDoc.attributes();
        let blade = LanguagePage::Blade.attributes();
        let twig = LanguagePage::Twig.attributes();
        assert_eq!(
            php.len() + doc.len() + blade.len() + twig.len(),
            PHP_ATTRIBUTE_KEYS.len()
        );
        assert!(php.iter().all(|t| !doc.contains(t)));
        // The template demos show every attribute of their page.
        for page in [LanguagePage::Blade, LanguagePage::Twig] {
            let used: Vec<HighlightTag> = page.spans().into_iter().map(|s| s.tag).collect();
            for tag in page.attributes() {
                assert!(
                    used.contains(&tag),
                    "{tag:?} missing from the {} demo",
                    page.title()
                );
            }
        }
    }
}

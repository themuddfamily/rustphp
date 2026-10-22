use rustphp_highlight::{ColorScheme, HighlightTag as T, Rgb, TextStyle};
#[test]
fn scheme_inheritance_preserves_custom_effects_and_refuses_cycles() {
    let mut scheme = ColorScheme::darcula();
    let mut style = TextStyle::fg(0x123456);
    style.wave = true;
    style.strikeout = true;
    style.border = true;
    style.effect_color = Some(Rgb::hex(0x654321));
    scheme.styles.insert(T::String, style);
    assert!(scheme.inherit_style(T::Bytes, T::String));
    assert_eq!(scheme.style(T::Bytes), style);
    assert!(!scheme.inherit_style(T::String, T::Bytes));
    scheme.reset_style(T::Bytes);
    assert_ne!(scheme.style(T::Bytes), style);
}
#[test]
fn named_presets_and_context_overrides_are_distinct_and_stable() {
    for name in [
        "Monokai",
        "Twilight",
        "Rider Dark",
        "WarmNeon",
        "Solarized Dark",
        "Solarized Light",
    ] {
        let mut scheme = ColorScheme::by_name(name).unwrap();
        assert_eq!(scheme.name, name);
        let fallback = scheme.editor.foreground;
        assert_eq!(scheme.context_color("console.stderr", fallback), fallback);
        scheme
            .context_colors
            .insert("console.stderr".into(), Rgb::hex(0x123456));
        assert_eq!(
            scheme.context_color("console.stderr", fallback),
            Rgb::hex(0x123456)
        );
    }
    assert_ne!(
        ColorScheme::by_name("Monokai").unwrap().editor.background,
        ColorScheme::darcula().editor.background
    );
}

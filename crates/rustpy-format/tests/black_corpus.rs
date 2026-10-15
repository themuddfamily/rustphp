#[path = "support/black_corpus.rs"]
mod corpus;
#[test]
fn pinned_black_corpus_has_complete_verified_inventory() {
    let manifest = corpus::verified_manifest().expect("licensed pinned upstream corpus");
    assert_eq!(manifest.files.len(), 197);
}
#[test]
fn upstream_fixture_protocol_preserves_already_formatted_and_flags() {
    let (flags, input, output) = corpus::fixture("# flags: --skip-string-normalization\nx = 'a'\n");
    assert_eq!(flags, ["--skip-string-normalization"]);
    assert_eq!(input, "x = 'a'\n");
    assert_eq!(output, input);
    let (_, input, output) = corpus::fixture("x=1\n# output\nx = 1\n");
    assert_eq!(input, "x=1\n");
    assert_eq!(output, "x = 1\n");
}
#[test]
fn pinned_black_assessment_preserves_comments_and_stability() {
    let report = corpus::assess().expect("complete offline assessment");
    assert_eq!(report.cases.len(), report.total);
    assert_eq!(
        report.total, 197,
        "every real pinned case remains in the denominator"
    );
    assert_eq!(
        report.exact
            + report.different
            + report.refused
            + report.unsupported
            + report.unstable
            + report.comments_changed,
        report.total,
        "a refusal or unsupported mode is not an exact conformance match"
    );
    assert_eq!(
        report.unstable,
        0,
        "{}",
        serde_json::to_string_pretty(&report).unwrap()
    );
    assert_eq!(
        report.comments_changed,
        0,
        "{}",
        serde_json::to_string_pretty(&report).unwrap()
    );
    // Best-effort exactness is reported, never fabricated by dropping refusals
    // or unsupported preview/range/target-version modes from the denominator.
}

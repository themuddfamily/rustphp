use criterion::{black_box, criterion_group, criterion_main, BenchmarkId, Criterion};
use rustphp_format::php::format_php;
use rustphp_settings::php_style::PhpStyle;
fn pipeline(c: &mut Criterion) {
    let mut group = c.benchmark_group("native_php_editor_pipeline");
    let style = PhpStyle::default();
    // Bounded source sizes; this is not the deferred million-line workload.
    for count in [10usize, 100, 1000] {
        let mut source = String::from("<?php\n");
        for n in 0..count {
            source.push_str(&format!(
                "function compute_{n}(int $value):int{{return $value+1;}}\n"
            ));
        }
        group.bench_with_input(BenchmarkId::new("lexer", count), &source, |b, s| {
            b.iter(|| rustphp_syntax::php::tokenize(black_box(s)))
        });
        group.bench_with_input(BenchmarkId::new("parser", count), &source, |b, s| {
            b.iter(|| rustphp_syntax::php::parse(black_box(s)))
        });
        group.bench_with_input(BenchmarkId::new("formatter", count), &source, |b, s| {
            b.iter(|| format_php(black_box(s), &style))
        });
    }
    group.finish();
}
#[cfg(feature = "python")]
fn inherited_python(c: &mut Criterion) {
    let mut group = c.benchmark_group("explicit_python_editor_pipeline");
    for count in [10usize, 100, 1000] {
        let source = "def compute(value: int) -> int:\n    return value + 1\n\n".repeat(count);
        group.bench_with_input(BenchmarkId::new("lexer", count), &source, |b, s| {
            b.iter(|| rustphp_syntax::lexer::tokenize(black_box(s)))
        });
        group.bench_with_input(BenchmarkId::new("parser", count), &source, |b, s| {
            b.iter(|| rustphp_syntax::parse(black_box(s)))
        });
        group.bench_with_input(BenchmarkId::new("formatter", count), &source, |b, s| {
            b.iter(|| {
                rustphp_format::format_source(
                    black_box(s),
                    &rustphp_format::FormatOptions::default(),
                )
            })
        });
    }
    group.finish();
}
#[cfg(feature = "python")]
criterion_group!(benches, pipeline, inherited_python);
#[cfg(not(feature = "python"))]
criterion_group!(benches, pipeline);
criterion_main!(benches);

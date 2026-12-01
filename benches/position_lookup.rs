use std::{hint::black_box, ops::Range, time::Duration};

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use klause::{Document, SpanRef, all_spans};

#[allow(dead_code)]
#[path = "bible_workload/fixture.rs"]
mod fixture;

fn lookup(c: &mut Criterion) {
    let rows = fixture::Rows::new();
    let doc = rows.build();
    let word = SpanRef::new("words", (fixture::WORDS / 2) as u64);
    let start = doc.ranges(&word).unwrap()[0].start;
    let character_end = start
        + doc.text()[start as usize..]
            .chars()
            .next()
            .unwrap()
            .len_utf8() as u32;
    let range_end = start
        + doc.text()[start as usize..]
            .char_indices()
            .nth(64)
            .unwrap()
            .0 as u32;
    let mut group = c.benchmark_group("position_lookup");
    group.sample_size(10);
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(3));

    for (name, range) in [
        ("character", start..character_end),
        ("range_64_chars", start..range_end),
    ] {
        let passage = doc.get_passage(range.clone()).unwrap();
        for layer in [
            "books",
            "chapters",
            "verses",
            "words",
            "morph",
            "structure",
            "xrefs",
        ] {
            assert!(passage.spans_in(layer).next().is_some(), "{name}: {layer}");
        }
        let spans = query(&doc, range.clone());
        assert_eq!(spans.len(), passage.spans().count());
        println!("{name}: {range:?}, {} spans", spans.len());

        group.bench_function(format!("{name}/passage_cold"), |b| {
            b.iter_batched_ref(
                || rows.build(),
                |doc| {
                    drop(black_box(
                        doc.get_passage(black_box(range.clone())).unwrap(),
                    ))
                },
                BatchSize::PerIteration,
            );
        });
        group.bench_function(format!("{name}/passage_warm"), |b| {
            b.iter(|| black_box(doc.get_passage(black_box(range.clone())).unwrap()));
        });
        group.bench_function(format!("{name}/query_cold"), |b| {
            b.iter_batched_ref(
                || rows.build(),
                |doc| drop(black_box(query(doc, black_box(range.clone())))),
                BatchSize::PerIteration,
            );
        });
        group.bench_function(format!("{name}/query_warm"), |b| {
            b.iter(|| black_box(query(&doc, black_box(range.clone()))));
        });
    }
    group.finish();
}

fn query(doc: &Document, range: Range<u32>) -> Vec<klause::Span> {
    doc.find().within(range).get_spans(all_spans()).unwrap()
}

criterion_group!(benches, lookup);
criterion_main!(benches);

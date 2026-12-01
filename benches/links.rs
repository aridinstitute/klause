//! Timing for links and corpus result visitors. Memory is measured separately
//! by the `link_memory` benchmark.
#![allow(clippy::result_large_err, clippy::single_range_in_vec_init)]

use std::{hint::black_box, time::Duration};

use criterion::{
    BatchSize, BenchmarkGroup, Criterion, Throughput, criterion_group, criterion_main,
    measurement::WallTime,
};
use klause::{Corpus, CorpusError, Document, LinkId};

#[path = "links/fixture.rs"]
mod fixture;
use fixture::*;

fn configure<'a>(c: &'a mut Criterion, name: &str) -> BenchmarkGroup<'a, WallTime> {
    let mut group = c.benchmark_group(name);
    group.sample_size(10);
    group.warm_up_time(Duration::from_secs(1));
    group.measurement_time(Duration::from_secs(3));
    group
}

fn english_with_xref_set() -> Document {
    let mut doc = translation("en", "word");
    doc.add_link_set("xrefs").unwrap();
    doc
}

/// Adding prepared links to empty sets; excludes building documents and link inputs.
fn build(c: &mut Criterion) {
    let mut group = configure(c, "links_build");
    group.throughput(Throughput::Elements(GROUPS));
    for (name, ids) in [("alignment_int", Ids::Int), ("alignment_str", Ids::Str)] {
        group.bench_function(name, |b| {
            b.iter_batched(
                || (translations(), alignments(ids).collect::<Vec<_>>()),
                |(mut corpus, links)| {
                    add_alignments(&mut corpus, links);
                    corpus
                },
                BatchSize::PerIteration,
            )
        });
    }
    group.throughput(Throughput::Elements(XREFS));
    group.bench_function("local_xrefs", |b| {
        b.iter_batched(
            || (english_with_xref_set(), xrefs().collect::<Vec<_>>()),
            |(mut doc, links)| {
                for link in links {
                    doc.add_link("xrefs", link).unwrap();
                }
                doc
            },
            BatchSize::PerIteration,
        )
    });
    group.finish();
}

fn lookup(c: &mut Criterion) {
    let mut ints = aligned(Ids::Int);
    add_fanout(&mut ints);
    let strs = aligned(Ids::Str);
    let (en, he) = (word("en", MID_WORD), word("he", MID_WORD));
    let he_first = word("he", 1);

    let from_int = || ints.link_set("alignment").unwrap().links_from(&en).count();
    let to_int = || ints.link_set("alignment").unwrap().links_to(&he).count();
    let from_str = || strs.link_set("alignment").unwrap().links_from(&en).count();
    let by_str_id = || {
        strs.link_set("alignment")
            .unwrap()
            .link(&LinkId::from("a395100"))
            .is_some()
    };
    let fanout_to = || ints.link_set("fanout").unwrap().links_to(&he_first).count();
    assert_eq!(from_int(), 1);
    assert_eq!(to_int(), 1);
    assert_eq!(from_str(), 1);
    assert!(by_str_id());
    assert_eq!(fanout_to() as u64, FANOUT);

    let mut group = configure(c, "links_lookup");
    group.bench_function("from_int", |b| b.iter(|| black_box(from_int())));
    group.bench_function("to_int", |b| b.iter(|| black_box(to_int())));
    group.bench_function("from_str", |b| b.iter(|| black_box(from_str())));
    group.bench_function("by_str_id", |b| b.iter(|| black_box(by_str_id())));
    group.throughput(Throughput::Elements(FANOUT));
    group.bench_function("fanout_to", |b| b.iter(|| black_box(fanout_to())));
    group.finish();
}

fn verse_forward(corpus: &Corpus) -> usize {
    corpus
        .find()
        .in_documents(["en"])
        .in_span("verses", verse_id(MID_VERSE).as_str())
        .follow_links("alignment")
        .count_spans("words")
        .unwrap()
}

fn traversal(c: &mut Criterion) {
    let mut corpus = aligned(Ids::Int);
    add_fanout(&mut corpus);
    let mut english = translation("en", "word");
    add_xrefs(&mut english, xrefs());
    let he_first = corpus
        .document("he")
        .unwrap()
        .ranges(&klause::span_id("words", 1_u64))
        .unwrap()[0]
        .clone();
    let mid_verse = verse_id(MID_VERSE);

    let verse_back = || {
        corpus
            .find()
            .in_documents(["he"])
            .in_span("verses", mid_verse.as_str())
            .follow_links_back("alignment")
            .count_spans("words")
            .unwrap()
    };
    let bible_forward = || {
        corpus
            .find()
            .in_documents(["en"])
            .follow_links("alignment")
            .count_spans("words")
            .unwrap()
    };
    let wide_back = || {
        corpus
            .find()
            .in_documents(["he"])
            .within(he_first.clone())
            .follow_links_back("wide")
            .count_spans("words")
            .unwrap()
    };
    let local_xrefs_back = || {
        english
            .find()
            .in_span("verses", mid_verse.as_str())
            .follow_links_back("xrefs")
            .get_spans("verses")
            .unwrap()
    };
    assert!(verse_forward(&corpus) >= WORDS_PER_VERSE as usize);
    assert!(verse_back() >= WORDS_PER_VERSE as usize);
    assert_eq!(bible_forward() as u64, WORDS);
    assert_eq!(wide_back() as u64, FANOUT);
    assert!(!local_xrefs_back().is_empty());

    let mut group = configure(c, "links_traversal");
    group.bench_function("verse_forward", |b| {
        b.iter(|| black_box(verse_forward(&corpus)))
    });
    group.bench_function("verse_back", |b| b.iter(|| black_box(verse_back())));
    group.bench_function("local_xrefs_back", |b| {
        b.iter(|| black_box(local_xrefs_back()))
    });
    group.throughput(Throughput::Elements(FANOUT));
    group.bench_function("wide_back", |b| b.iter(|| black_box(wide_back())));
    group.throughput(Throughput::Elements(GROUPS));
    group.bench_function("bible_forward", |b| b.iter(|| black_box(bible_forward())));
    group.finish();

    // A fresh corpus per iteration includes lazy position and link indexes,
    // but not building the documents or links.
    let mut group = configure(c, "links_traversal");
    group.bench_function("verse_forward_cold", |b| {
        b.iter_batched_ref(
            || aligned(Ids::Int),
            |corpus| black_box(verse_forward(corpus)),
            BatchSize::PerIteration,
        )
    });
    group.finish();
}

/// Collecting every result versus visiting each one, on the 66-document corpus.
fn corpus_results(c: &mut Criterion) {
    let corpus = word_corpus(CORPUS_DOCUMENTS);
    let words = CORPUS_DOCUMENTS * CORPUS_WORDS;
    let phrases = CORPUS_DOCUMENTS * CORPUS_WORDS / 8;

    let spans_collected = || corpus.find().get_spans("words").unwrap().len();
    let spans_visited = || {
        let mut n = 0;
        corpus
            .find()
            .visit_spans("words", |span| {
                black_box(&span);
                n += 1;
                Ok::<_, CorpusError>(())
            })
            .unwrap();
        n
    };
    let passages = || {
        corpus
            .find()
            .with_text("walk road road")
            .with_layers(["words"])
    };
    let passages_collected = || passages().get_passages().unwrap().len();
    let passages_visited = || {
        let mut n = 0;
        passages()
            .visit_passages(|_, passage| {
                black_box(&passage);
                n += 1;
                Ok::<_, CorpusError>(())
            })
            .unwrap();
        n
    };
    let selections_collected = || {
        corpus
            .find()
            .with_text("walk")
            .get_selection()
            .unwrap()
            .len()
    };
    let selections_visited = || {
        let mut n = 0;
        corpus
            .find()
            .with_text("walk")
            .visit_selections(|_, selection| {
                black_box(&selection);
                n += 1;
                Ok::<_, CorpusError>(())
            })
            .unwrap();
        n
    };
    assert_eq!(spans_collected(), words);
    assert_eq!(spans_visited(), words);
    assert_eq!(passages_collected(), phrases);
    assert_eq!(passages_visited(), phrases);
    assert_eq!(selections_collected(), CORPUS_DOCUMENTS);
    assert_eq!(selections_visited(), CORPUS_DOCUMENTS);

    let mut group = configure(c, "corpus_results");
    group.throughput(Throughput::Elements(words as u64));
    group.bench_function("spans_collected", |b| {
        b.iter(|| black_box(spans_collected()))
    });
    group.bench_function("spans_visited", |b| b.iter(|| black_box(spans_visited())));
    group.throughput(Throughput::Elements(phrases as u64));
    group.bench_function("passages_collected", |b| {
        b.iter(|| black_box(passages_collected()))
    });
    group.bench_function("passages_visited", |b| {
        b.iter(|| black_box(passages_visited()))
    });
    group.throughput(Throughput::Elements(CORPUS_DOCUMENTS as u64));
    group.bench_function("selections_collected", |b| {
        b.iter(|| black_box(selections_collected()))
    });
    group.bench_function("selections_visited", |b| {
        b.iter(|| black_box(selections_visited()))
    });
    group.finish();
}

criterion_group!(benches, build, lookup, traversal, corpus_results);
criterion_main!(benches);

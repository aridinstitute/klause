# Klause

[![CI](https://github.com/aridinstitute/klause/actions/workflows/ci.yml/badge.svg)](https://github.com/aridinstitute/klause/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/klause.svg)](https://crates.io/crates/klause)
[![Docs.rs](https://docs.rs/klause/badge.svg)](https://docs.rs/klause)
[![License](https://img.shields.io/badge/license-MIT-blue.svg)](#license)

Klause is a Rust library for storing, reading, and querying annotated text.
Use a `Document` for one text or a `Corpus` to search and aggregate across several.
Klause keeps text and stored annotations in memory; file and database I/O belong to your application.

## Definitions

- **Document** — An ID, metadata, append-only UTF-8 text, and named annotation layers. Positions are document-local byte offsets into NFC-normalized text.
- **Corpus** — Documents with unique IDs. Queries can search documents independently, aggregate results, or follow links between them.
- **Span** — An annotation with an ID, attributes, and a target: text ranges (including points), another span, or a run between two spans.
- **Link** — A relationship, stored in a named set, between groups of stored spans. It does not change their text ranges.
- **Layer** — A named group of spans. A stored layer owns its spans; a source layer reads them live from application storage.
- **Value** — A scalar: null, bool, integer, float, or string. An attribute key can hold multiple values.
- **Selection** — A sorted set of text ranges that can be unioned, intersected, and subtracted.
- **Passage** — A range of text and the spans that touch it in the included layers.
- **Query** — A builder that narrows or expands hits and returns selections, passages, spans, or counts.

## Installation

Run `cargo add klause`, or add it to `Cargo.toml`:

```toml
[dependencies]
klause = "0.3.0"
```

Set `default-features = false` to build Klause with `alloc` and without `std`.

## Usage

```rust
use klause::{Document, spans_in};

fn main() -> Result<(), klause::Error> {
    let mut doc = Document::new("greeting").with_layer("words");
    doc.push("Hello, ")?;
    doc.push_span("words", "world", |span| span.with_attr("pos", "noun"))?;
    doc.push("!")?;

    let passage = doc
        .find()
        .within(spans_in("words").with_attr("pos", "noun"))
        .get_passage()?;
    assert_eq!(passage.text(), "world");
    Ok(())
}
```

Use `get_passage` to render text with its annotations, `get_spans` to
retrieve matching annotations, or `count_spans` and `count_values` to aggregate.
Passages own their annotation data and can outlive the document borrow. To load
application-managed annotations on demand, add a source layer with
`Layer::source` and implement `SpanSource`.

### Anchoring an annotation to stable IDs

If the words in a document have stable IDs, store the IDs of the first and last
word instead of storing byte offsets:

```rust
use klause::{Span, span_id};

let highlight = Span::between(span_id("words", 3_u64), span_id("words", 5_u64))
    .with_attr("color", "yellow");
```

The span covers both endpoints and all text between them. The endpoints must
be in the same layer, in text order, and must not overlap.

### Freezing a base document

Freeze the stored layers after import if they won't be edited. Clones share
the frozen base, and edits to an overlay leave that base untouched:

```rust
let base = doc.freeze_layers();
let mut editable = base.clone().with_layer("highlights");
editable.add_span("highlights", highlight)?;
let snapshot = editable.clone();
```

Readers can share a snapshot across threads. Later edits don't change the
snapshot's stored spans, but source layers still read live application data.

### Querying multiple documents

```rust
use klause::{Corpus, Document, Value};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut corpus = Corpus::new();
    for (id, text) in [("fr", "Café"), ("en", "cafe")] {
        let mut doc = Document::new(id).with_layer("words");
        doc.push_span("words", text, |span| span.with_attr("pos", "noun"))?;
        corpus.add_document(doc)?;
    }

    let counts = corpus.find().with_text_folded("cafe").count_values("words", "pos")?;
    assert_eq!(counts, [(Value::from("noun"), 2)]);
    Ok(())
}
```

Use `in_documents` to select IDs or `filter_documents` to select by metadata or
layer availability. A required layer missing from a selected document is an
error that names the document. Results retain their document IDs; text matches,
offsets, and span targets never cross document boundaries.

Use `visit_selections`, `visit_passages`, or `visit_spans` when you don't want
to retain all results. They call a fallible callback in document order and
materialize results for at most one document at a time. Link traversal also
holds the ranges reached by the current hop.

### Linking spans

Use a document-owned link set for local cross-references, even without a
corpus. Use a corpus-owned link set and `CorpusSpanRef` for relationships such
as word alignments between translations. A link can connect groups of spans in
either direction, with optional IDs and attributes. Links reference stored span
IDs, not offsets; deleting an endpoint retains the link for inspection through
`missing_endpoints`.

Use `links_from` and `links_to` for indexed lookup, or `follow_links` and
`follow_links_back` in a query. Each hop replaces the current hits with the
opposite endpoints' ranges. On a corpus query, filters before a hop select
origins; filters after it restrict destinations.

Run `cargo run --example links` for both [cross-references and translation
alignment](examples/links.rs). See also the [quickstart](examples/quickstart.rs),
[corpus example](examples/corpus.rs), and [design](DESIGN.md). Run
`cargo doc --no-deps --open` for the API reference.

## Tests and benchmarks

```sh
cargo test
cargo check --no-default-features
cargo bench --bench bible_workload
cargo bench --bench bible_workload -- --rss
cargo bench --bench bible_workload -- --overlay-rss
```

The [benchmark notes](benches/README.md) cover the full synthetic Bible workload,
including cold and warm queries, folded search, and resident memory. The
[corpus and link benchmarks](benches/README.md#links-and-corpus-result-visitors)
measure queries, traversal, and result memory across documents.

CI checks formatting and Clippy on Rust 1.88, runs tests on stable and 1.88 with
and without default features, and smoke-tests every Criterion benchmark on pull
requests and pushes to `main`. Smoke tests run the workloads without measuring
them. For actual timings, run **Actions → Benchmarks → Run workflow** and
download the Criterion data and log from the run. Timings from shared runners
are not a merge or release gate.
### Real Bible fixture

The 66-book [Berean Standard Bible USJ fixture](tests/fixtures/bsb_usj/) is used
by both the integration test and the Criterion benchmark:

```sh
cargo test --test bsb_usj -- --nocapture
cargo bench --bench bsb_usj
```

The test-only loader builds one `Document` with book, chapter, verse, word,
structure, and footnote layers. It indexes verse text, leaving editorial headings
and footnote bodies out of the searchable text. The benchmark measures loading
and conversion, word and verse filters, and folded phrase search separately
from verse materialization.

The Berean Standard Bible text is [dedicated to the public domain](https://berean.bible/terms.htm).

## Minimum supported Rust version (MSRV)

Klause requires Rust 1.88 or newer.

## Releasing

1. Bump the version in `Cargo.toml` and commit the updated `Cargo.lock` (run
   `cargo check` after editing the manifest).
2. Merge to `main`. Once CI passes, it checks crates.io for that exact version.
   If it's new, CI publishes it and creates a GitHub Release with generated
   notes and a `v<version>` tag pointing to the tested commit. Already-published
   versions (including 0.1.0) are skipped. Let CI create the tag.

**One-time setup:** In GitHub, create an environment named `crates-io` and set
its deployment branch policy to allow only `main`. In
[crates.io Trusted Publishing](https://crates.io/docs/trusted-publishing), add a
GitHub publisher for `klause` with owner `aridinstitute`, repository
`klause`, workflow filename `ci.yml`, and environment `crates-io`. No
registry secret is needed. If crates.io publishing succeeds but GitHub Release
creation fails, use **Re-run failed jobs** on that run to retry just the release
step.

## Contributing

Bug reports and feature requests are welcome in [GitHub Issues](https://github.com/aridinstitute/klause/issues).

## License

This project is licensed under the [MIT License](LICENSE).

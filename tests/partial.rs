use core::ops::Range;
use klause::{
    Corpus, Distance, Document, Error, Layer, Link, SourceError, Span, SpanSource, all_spans,
    span_id, spans_in,
};

#[test]
fn partial_and_with_starting_offset_track_offsets_and_lengths() {
    let default_doc = Document::new("GEN 1");
    assert_eq!(default_doc.starting_offset(), 0);
    assert_eq!(default_doc.end_offset(), 0);

    let mut doc = Document::partial("JHN 1", 1500);
    assert_eq!(doc.starting_offset(), 1500);
    assert_eq!(doc.len(), 0);
    assert_eq!(doc.end_offset(), 1500);
    assert!(doc.is_empty());

    let first = doc.push("In the beginning").unwrap();
    assert_eq!(first, 1500..1516);
    assert_eq!(doc.len(), 16);
    assert_eq!(doc.end_offset(), 1516);
    assert_eq!(doc.slice(1507..1516), "beginning");

    let second = doc.push(" was the Word").unwrap();
    assert_eq!(second, 1516..1529);
    assert_eq!(doc.len(), 29);
    assert_eq!(doc.end_offset(), 1529);

    let builder_doc = Document::new("JHN 1")
        .with_layer("highlights")
        .with_starting_offset(1500);
    assert_eq!(builder_doc.starting_offset(), 1500);
}

#[test]
#[should_panic(expected = "cannot set starting_offset after text has been pushed")]
fn with_starting_offset_panics_after_text_is_pushed() {
    let mut doc = Document::new("JHN 1");
    doc.push("In the beginning").unwrap();
    let _ = doc.with_starting_offset(1500);
}

#[test]
fn highlights_and_validation_use_document_offsets() {
    let mut doc = Document::partial("JHN 1", 1500).with_layer("highlights");
    // "In the beginning was the Word, and the Word was with God." (57 bytes -> 1500..1557)
    doc.push("In the beginning was the Word, and the Word was with God.")
        .unwrap();

    // Register a highlight using its global offset 1502..1550.
    let highlight = doc
        .add_span("highlights", Span::from(1502..1550).with_id("hl-1"))
        .unwrap();
    assert_eq!(doc.ranges(&highlight), Some(&[1502..1550][..]));
    assert_eq!(
        doc.slice(1502..1550),
        " the beginning was the Word, and the Word was wi"
    );

    // Offsets before starting_offset or past end_offset are rejected.
    assert!(matches!(
        doc.add_span("highlights", Span::from(0..10)),
        Err(Error::OutOfRange(r)) if r == (0..10)
    ));
    assert!(matches!(
        doc.add_span("highlights", Span::from(1499..1510)),
        Err(Error::OutOfRange(r)) if r == (1499..1510)
    ));
    assert!(matches!(
        doc.add_span("highlights", Span::from(1550..1558)),
        Err(Error::OutOfRange(r)) if r == (1550..1558)
    ));

    // Multi-byte UTF-8 boundary check uses global offset in error.
    let mut utf8_doc = Document::partial("JHN 1", 1500).with_layer("highlights");
    utf8_doc.push("“Word”").unwrap(); // “ is 3 bytes at 1500..1503
    assert!(matches!(
        utf8_doc.add_span("highlights", Span::from(1501..1503)),
        Err(Error::NotCharBoundary(1501))
    ));
}

#[test]
fn push_span_rolls_back_text_on_error_in_partial_document() {
    let mut doc = Document::partial("JHN 1", 1500).with_layer("words");
    doc.push("In ").unwrap();
    doc.add_span("words", Span::from(1500..1502).with_id("w1"))
        .unwrap();

    let err = doc
        .push_span("words", "the", |span| span.with_id("w1"))
        .unwrap_err();
    assert!(matches!(err, Error::DuplicateId(_)));
    assert_eq!(doc.text(), "In ");
    assert_eq!(doc.len(), 3);
    assert_eq!(doc.end_offset(), 1503);
}

#[test]
fn selections_and_passages_work_with_starting_offset() {
    let mut doc = Document::partial("JHN 1", 1500)
        .with_layer("highlights")
        .with_layer("markers");
    doc.push("In the beginning was the Word").unwrap();
    doc.add_span("highlights", Span::from(1507..1516).with_id("hl"))
        .unwrap();
    doc.add_span("markers", Span::from(1510..1510).with_id("pt"))
        .unwrap();

    let full = doc.get_selection(..).unwrap();
    assert_eq!(full.ranges(), &[1500..1529]);

    let full_passage = doc.get_passage(..).unwrap();
    assert_eq!(full_passage.range(), 1500..1529);
    assert_eq!(full_passage.text(), "In the beginning was the Word");

    let sub_passage = doc.get_passage(1503..1520).unwrap();
    assert_eq!(sub_passage.range(), 1503..1520);
    assert_eq!(sub_passage.text(), "the beginning was");

    let hl = sub_passage.spans_in("highlights").next().unwrap();
    assert_eq!(hl.local(), &[4..13]);
    assert_eq!(hl.text(), ["beginning"]);
    assert!(hl.starts_inside());
    assert!(hl.ends_inside());

    let pt = sub_passage.spans_in("markers").next().unwrap();
    assert_eq!(pt.local(), &[7..7]);
}

#[test]
fn queries_and_links_work_on_partial_documents() {
    let mut doc = Document::partial("JHN 1", 1500)
        .with_layer("words")
        .with_layer("highlights")
        .with_link_set("refs");
    let r1 = doc.push_span("words", "In", |s| s.with_id("w1")).unwrap();
    doc.push(" ").unwrap();
    let r2 = doc.push_span("words", "the", |s| s.with_id("w2")).unwrap();
    doc.push(" ").unwrap();
    let r3 = doc
        .push_span("words", "beginning", |s| s.with_id("w3"))
        .unwrap();
    assert_eq!(r1, 1500..1502);
    assert_eq!(r2, 1503..1506);
    assert_eq!(r3, 1507..1516);

    doc.add_span("highlights", Span::from(1500..1516).with_id("hl"))
        .unwrap();
    doc.add_link(
        "refs",
        Link::new(span_id("words", "w1"), span_id("words", "w3")).with_id("l1"),
    )
    .unwrap();

    let text_hits = doc.find().with_text("beginning").get_selection().unwrap();
    assert_eq!(text_hits.ranges(), &[1507..1516]);

    let folded_hits = doc
        .find()
        .with_text_folded("BEGINNING")
        .get_selection()
        .unwrap();
    assert_eq!(folded_hits.ranges(), &[1507..1516]);

    let adj = doc
        .find()
        .within(spans_in("words"))
        .followed_by(spans_in("words"), Distance::adjacent())
        .get_selection()
        .unwrap();
    assert_eq!(adj.ranges(), &[1500..1502, 1503..1506]);

    assert_eq!(doc.find().count_spans(all_spans()).unwrap(), 4);

    let linked = doc
        .find()
        .within(span_id("words", "w1"))
        .follow_links("refs")
        .get_selection()
        .unwrap();
    assert_eq!(linked.ranges(), &[1507..1516]);

    let linked_full = doc.find().follow_links("refs").get_selection().unwrap();
    assert_eq!(linked_full.ranges(), &[1507..1516]);
}

struct OffsetSource {
    expected_range: Range<u32>,
}

impl SpanSource for OffsetSource {
    fn get_spans(&self, range: Range<u32>) -> Result<Vec<Span>, SourceError> {
        assert_eq!(range, self.expected_range);
        Ok(vec![Span::from(1507..1516).with_id("src-1")])
    }
}

#[test]
fn source_layers_and_corpus_work_with_partial_documents() {
    let mut doc = Document::partial("JHN 1", 1500).with_layer(Layer::source(
        "external",
        OffsetSource {
            expected_range: 1500..1516,
        },
    ));
    doc.push("In the beginning").unwrap();

    let hits = doc
        .find()
        .within(spans_in("external"))
        .get_selection()
        .unwrap();
    assert_eq!(hits.ranges(), &[1507..1516]);

    let mut corpus = Corpus::new();
    corpus.add_document(doc).unwrap();
    let corpus_hits = corpus
        .find()
        .with_text("beginning")
        .get_selection()
        .unwrap();
    assert_eq!(corpus_hits.len(), 1);
    assert_eq!(corpus_hits[0].0, "JHN 1");
    assert_eq!(corpus_hits[0].1.ranges(), &[1507..1516]);
}

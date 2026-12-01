//! Corpus-owned links between documents, staged traversal, and streaming
//! result visitors.
#![allow(clippy::result_large_err, clippy::single_range_in_vec_init)]

use std::ops::Range;

use klause::{
    Corpus, CorpusError, CorpusSpanRef, Document, Error, Layer, Link, LinkId, LinkRef,
    MissingEndpoint, Selection, SourceError, Span, SpanId, SpanSource, Value, span_id,
};

const ENGLISH: &str = "In the beginning God created the heavens and the earth";
const HEBREW: &str = "בראשית ברא אלהים את השמים ואת הארץ";
const GREEK: &str = "Ἐν ἀρχῇ ἐποίησεν ὁ θεὸς τὸν οὐρανὸν καὶ τὴν γῆν";

struct OneHighlight;

impl SpanSource for OneHighlight {
    fn get_spans(&self, _: Range<u32>) -> Result<Vec<Span>, SourceError> {
        Ok(vec![Span::from(0..2).with_id(1_u64)])
    }
}

/// One verse of words, numbered from 1, in a `verses` span named "GEN 1:1".
fn document(id: &str, language: &str, text: &str) -> Document {
    let mut doc = Document::new(id)
        .with_attr("language", language)
        .with_layer("words")
        .with_layer("verses");
    let start = doc.len();
    for (n, word) in text.split(' ').enumerate() {
        if n > 0 {
            doc.push(" ").unwrap();
        }
        doc.push_span("words", word, |s| s.with_id(n as u64 + 1))
            .unwrap();
    }
    doc.add_span("verses", Span::from(start..doc.len()).with_id("GEN 1:1"))
        .unwrap();
    doc
}

/// English, Hebrew, and Greek Genesis 1:1, with no links.
fn corpus() -> Corpus {
    let mut corpus = Corpus::new();
    corpus.add_document(document("en", "en", ENGLISH)).unwrap();
    corpus.add_document(document("he", "hbo", HEBREW)).unwrap();
    let mut greek = document("gr", "grc", GREEK);
    greek
        .add_layer(Layer::source("highlights", OneHighlight))
        .unwrap();
    corpus.add_document(greek).unwrap();
    corpus
}

fn word(document: &str, n: u64) -> CorpusSpanRef {
    CorpusSpanRef::new(document, "words", n)
}

fn words(document: &str, ns: &[u64]) -> Vec<CorpusSpanRef> {
    ns.iter().map(|&n| word(document, n)).collect()
}

/// English–Hebrew word alignment, including one-to-one, many-to-one, and
/// many-to-many groups.
fn aligned() -> Corpus {
    let mut corpus = corpus().with_link_set("alignment");
    for (en, he) in [
        (&[1, 2, 3][..], &[1][..]), // In the beginning ↔ בראשית
        (&[4], &[3]),               // God ↔ אלהים
        (&[5], &[2]),               // created ↔ ברא
        (&[6, 7], &[4, 5]),         // the heavens ↔ את השמים
        (&[8, 9, 10], &[6, 7]),     // and the earth ↔ ואת הארץ
    ] {
        corpus
            .add_link("alignment", Link::new(words("en", en), words("he", he)))
            .unwrap();
    }
    corpus
}

fn ranges(corpus: &Corpus, endpoints: &[CorpusSpanRef]) -> Selection {
    let doc = corpus.document(endpoints[0].document()).unwrap();
    let ranges: Vec<Range<u32>> = endpoints
        .iter()
        .flat_map(|e| doc.ranges(e.local()).unwrap().iter().cloned())
        .collect();
    doc.get_selection(ranges).unwrap()
}

fn owned(selections: Vec<(&str, Selection)>) -> Vec<(String, Selection)> {
    selections
        .into_iter()
        .map(|(id, s)| (id.to_owned(), s))
        .collect()
}

#[test]
fn corpus_span_refs_qualify_local_refs() {
    let god = CorpusSpanRef::new("en", "words", 4_u64);
    assert_eq!(god.document(), "en");
    assert_eq!(god.local(), &span_id("words", 4_u64));
    assert_eq!(CorpusSpanRef::from_ref("en", span_id("words", 4_u64)), god);
    assert_ne!(god, CorpusSpanRef::new("he", "words", 4_u64));
}

#[test]
fn corpus_links_index_both_directions() {
    let corpus = aligned();
    let alignment = corpus.link_set("alignment").unwrap();
    assert_eq!(alignment.len(), 5);
    assert_eq!(
        corpus.link_sets().map(|s| s.id()).collect::<Vec<_>>(),
        ["alignment"]
    );

    let the: Vec<_> = alignment.links_from(&word("en", 2)).collect();
    assert_eq!(the.len(), 1);
    assert_eq!(the[0].from(), words("en", &[1, 2, 3]));
    assert_eq!(the[0].to(), [word("he", 1)]);

    let heavens: Vec<_> = alignment.links_to(&word("he", 5)).collect();
    assert_eq!(heavens.len(), 1);
    assert_eq!(heavens[0].from(), words("en", &[6, 7]));
    assert_eq!(heavens[0].id(), Some(&LinkId::Int(4)));

    assert_eq!(alignment.links_from(&word("he", 1)).count(), 0);
    assert_eq!(alignment.links_to(&word("en", 1)).count(), 0);
    assert_eq!(
        corpus.link(&LinkRef::new("alignment", 2_u64)).unwrap().to(),
        [word("he", 3)]
    );
}

#[test]
fn traversal_crosses_documents_even_when_origins_are_restricted() {
    let corpus = aligned();
    // Selecting the English document chooses origins; it does not exclude
    // Hebrew destinations.
    let god = corpus
        .find()
        .in_documents(["en"])
        .with_text("God")
        .follow_links("alignment")
        .get_selection()
        .unwrap();
    assert_eq!(
        owned(god),
        [("he".to_owned(), ranges(&corpus, &[word("he", 3)]))]
    );

    let verse = corpus
        .find()
        .in_documents(["en"])
        .in_span("verses", "GEN 1:1")
        .follow_links("alignment")
        .get_selection()
        .unwrap();
    assert_eq!(
        owned(verse),
        [(
            "he".to_owned(),
            ranges(&corpus, &words("he", &[1, 2, 3, 4, 5, 6, 7]))
        )]
    );
}

#[test]
fn reverse_traversal_and_group_round_trips() {
    let corpus = aligned();
    let he = corpus.document("he").unwrap();
    let bereshit = he.ranges(&span_id("words", 1_u64)).unwrap()[0].clone();

    let back = corpus
        .find()
        .in_documents(["he"])
        .within(bereshit)
        .follow_links_back("alignment")
        .get_selection()
        .unwrap();
    assert_eq!(
        owned(back),
        [("en".to_owned(), ranges(&corpus, &words("en", &[1, 2, 3])))]
    );

    // "In" reaches its whole group: "In the beginning".
    let round_trip = corpus
        .find()
        .in_documents(["en"])
        .with_text("In")
        .follow_links("alignment")
        .follow_links_back("alignment")
        .get_selection()
        .unwrap();
    assert_eq!(
        owned(round_trip),
        [("en".to_owned(), ranges(&corpus, &words("en", &[1, 2, 3])))]
    );
}

#[test]
fn document_filters_apply_within_their_traversal_stage() {
    let mut corpus = corpus().with_link_set("translations");
    corpus
        .add_link(
            "translations",
            Link::new(word("en", 4), [word("he", 3), word("gr", 5)]),
        )
        .unwrap();
    let english = Value::from("en");
    let greek = Value::from("grc");
    let god = || {
        corpus
            .find()
            .filter_documents(|d| d.attr("language") == Some(&english))
            .with_text("God")
    };

    let both = god().follow_links("translations").get_selection().unwrap();
    assert_eq!(
        both.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        ["gr", "he"],
        "destinations follow ascending document ID order"
    );

    let by_id = god()
        .follow_links("translations")
        .in_documents(["gr"])
        .get_selection()
        .unwrap();
    assert_eq!(
        owned(by_id),
        [("gr".to_owned(), ranges(&corpus, &[word("gr", 5)]))]
    );

    let by_metadata = god()
        .follow_links("translations")
        .filter_documents(|d| d.attr("language") == Some(&greek))
        .count()
        .unwrap();
    assert_eq!(by_metadata, 1);

    // An unknown destination ID is still reported.
    assert!(matches!(
        god().follow_links("translations").in_documents(["la"]).count(),
        Err(CorpusError::UnknownDocument(id)) if id == "la"
    ));
}

#[test]
fn local_and_corpus_link_sets_with_one_id_are_followed_together() {
    let mut corpus = corpus().with_link_set("xrefs");
    let mut en = corpus.remove_document("en").unwrap();
    let john = en.push(" In the beginning was the Word").unwrap();
    en.add_span(
        "verses",
        Span::from(john.start + 1..john.end).with_id("JHN 1:1"),
    )
    .unwrap();
    en.add_link_set("xrefs").unwrap();
    en.add_link(
        "xrefs",
        Link::new(span_id("verses", "GEN 1:1"), span_id("verses", "JHN 1:1")),
    )
    .unwrap();
    corpus.add_document(en).unwrap();
    corpus
        .add_link(
            "xrefs",
            Link::new(
                CorpusSpanRef::new("en", "verses", "GEN 1:1"),
                CorpusSpanRef::new("gr", "verses", "GEN 1:1"),
            ),
        )
        .unwrap();

    let hits = corpus
        .find()
        .in_documents(["en"])
        .in_span("verses", "GEN 1:1")
        .follow_links("xrefs")
        .get_spans("verses")
        .unwrap();
    assert_eq!(
        hits.iter()
            .map(|h| (h.document_id, h.span.id().unwrap().clone()))
            .collect::<Vec<_>>(),
        [
            ("en", SpanId::from("JHN 1:1")),
            ("gr", SpanId::from("GEN 1:1"))
        ]
    );

    // Both links have ID 1; their owners keep them distinct.
    let id = LinkRef::new("xrefs", 1_u64);
    assert_eq!(
        corpus.link(&id).unwrap().to(),
        [CorpusSpanRef::new("gr", "verses", "GEN 1:1")]
    );
    assert_eq!(
        corpus.document("en").unwrap().link(&id).unwrap().to(),
        [span_id("verses", "JHN 1:1")]
    );
}

#[test]
fn link_sets_absent_from_some_documents_are_empty_there() {
    let corpus = aligned();
    // "alignment" has no Hebrew → anything links, and no document owns a
    // local set with that ID; that is not an error.
    assert_eq!(
        corpus
            .find()
            .in_documents(["he"])
            .follow_links("alignment")
            .count()
            .unwrap(),
        0
    );
    assert!(matches!(
        corpus.find().follow_links("missing").count(),
        Err(CorpusError::UnknownLinkSet(set)) if set == "missing"
    ));
    assert!(matches!(
        corpus.find().follow_links_back("missing").get_selection(),
        Err(CorpusError::UnknownLinkSet(_))
    ));
}

#[test]
fn local_set_resolution_uses_the_stage_scope_and_empty_hops_have_no_destinations() {
    let mut corpus = corpus();
    let en = corpus.remove_document("en").unwrap().with_link_set("local");
    corpus.add_document(en).unwrap();

    assert!(matches!(
        corpus.find().in_documents(["he"]).follow_links("local").count(),
        Err(CorpusError::UnknownLinkSet(set)) if set == "local"
    ));
    assert_eq!(
        corpus
            .find()
            .follow_links("local")
            .in_layer("not-a-layer")
            .count()
            .unwrap(),
        0
    );
}

#[test]
fn destination_counts_deduplicate_spans() {
    let mut corpus = corpus().with_link_set("dup");
    corpus
        .add_link("dup", Link::new(word("en", 2), word("he", 1)))
        .unwrap();
    corpus
        .add_link("dup", Link::new(word("en", 3), word("he", 1)))
        .unwrap();
    let query = || {
        corpus
            .find()
            .in_documents(["en"])
            .in_span("verses", "GEN 1:1")
            .follow_links("dup")
    };

    assert_eq!(query().count().unwrap(), 1);
    assert_eq!(query().count_spans("words").unwrap(), 1);
    let spans = query().get_spans("words").unwrap();
    assert_eq!(spans.len(), 1);
    assert_eq!((spans[0].document_id, spans[0].layer), ("he", "words"));
    assert_eq!(spans[0].span.id(), Some(&SpanId::Int(1)));
}

#[test]
fn removed_documents_leave_retained_unresolved_endpoints() {
    let mut corpus = aligned();
    let hebrew = corpus.remove_document("he").unwrap();

    assert_eq!(corpus.link_set("alignment").unwrap().len(), 5);
    let missing = corpus.missing_endpoints();
    assert_eq!(missing.len(), 7);
    assert_eq!(
        missing[0],
        MissingEndpoint {
            link: LinkRef::new("alignment", 1_u64),
            endpoint: word("he", 1)
        }
    );
    assert!(matches!(
        corpus.find().in_documents(["en"]).with_text("God").follow_links("alignment").count(),
        Err(CorpusError::UnresolvedLink { link, endpoint })
            if link == LinkRef::new("alignment", 2_u64) && endpoint == word("he", 3)
    ));

    corpus.add_document(hebrew).unwrap();
    assert!(corpus.missing_endpoints().is_empty());
    assert_eq!(
        corpus
            .find()
            .in_documents(["en"])
            .with_text("God")
            .follow_links("alignment")
            .count()
            .unwrap(),
        1
    );

    // Editing a document in place removes it, edits it, and adds it back.
    let mut english = corpus.remove_document("en").unwrap();
    english.remove_span(&span_id("words", 4_u64)).unwrap();
    corpus.add_document(english).unwrap();
    assert_eq!(
        corpus.missing_endpoints(),
        [MissingEndpoint {
            link: LinkRef::new("alignment", 2_u64),
            endpoint: word("en", 4)
        }]
    );
    assert!(matches!(
        corpus.find().in_documents(["he"]).follow_links_back("alignment").count(),
        Err(CorpusError::UnresolvedLink { endpoint, .. }) if endpoint == word("en", 4)
    ));

    let mut english = corpus.remove_document("en").unwrap();
    english.remove_span(&span_id("words", 1_u64)).unwrap();
    corpus.add_document(english).unwrap();

    // A missing origin cannot match a whole-document hit, but a surviving
    // origin in the same group can, and then the whole link must resolve.
    assert!(matches!(
        corpus.find().in_documents(["en"]).with_text("beginning").follow_links("alignment").count(),
        Err(CorpusError::UnresolvedLink { endpoint, .. }) if endpoint == word("en", 1)
    ));
    assert_eq!(
        corpus
            .find()
            .in_documents(["en"])
            .with_text("God")
            .follow_links("alignment")
            .count()
            .unwrap(),
        0
    );
}

#[test]
fn invalid_corpus_links_are_rejected_without_changes() {
    let mut corpus = aligned();
    let none: Vec<CorpusSpanRef> = Vec::new();
    assert!(matches!(
        corpus.add_link("missing", Link::new(word("en", 1), word("he", 1))),
        Err(CorpusError::UnknownLinkSet(_))
    ));
    assert!(matches!(
        corpus.add_link("alignment", Link::new(none.clone(), word("he", 1))),
        Err(CorpusError::EmptyLink)
    ));
    assert!(matches!(
        corpus.add_link("alignment", Link::new(word("en", 1), none)),
        Err(CorpusError::EmptyLink)
    ));
    assert!(matches!(
        corpus.add_link("alignment", Link::new(word("en", 1), [word("he", 1), word("la", 1)])),
        Err(CorpusError::UnknownEndpoint(e)) if e == word("la", 1)
    ));
    assert!(matches!(
        corpus.add_link("alignment", Link::new(word("en", 1), word("he", 99))),
        Err(CorpusError::UnknownEndpoint(e)) if e == word("he", 99)
    ));
    let highlight = CorpusSpanRef::new("gr", "highlights", 1_u64);
    assert!(matches!(
        corpus.add_link("alignment", Link::new(word("en", 1), highlight.clone())),
        Err(CorpusError::SourceEndpoint(e)) if e == highlight
    ));
    assert!(matches!(
        corpus.add_link("alignment", Link::new(word("en", 1), word("he", 1)).with_id(1_u64)),
        Err(CorpusError::DuplicateLinkId(link)) if link == LinkRef::new("alignment", 1_u64)
    ));
    assert!(matches!(
        corpus.add_link_set("alignment"),
        Err(CorpusError::DuplicateLinkSet(set)) if set == "alignment"
    ));

    let alignment = corpus.link_set("alignment").unwrap();
    assert_eq!(alignment.len(), 5);
    assert_eq!(alignment.links_to(&word("he", 1)).count(), 1);
}

#[test]
fn replacing_and_removing_corpus_links_update_both_indexes() {
    let mut corpus = aligned();
    let god = LinkRef::new("alignment", 2_u64);
    corpus
        .replace_link(
            &god,
            Link::new(word("en", 4), [word("he", 3), word("gr", 5)]),
        )
        .unwrap();
    let alignment = corpus.link_set("alignment").unwrap();
    assert_eq!(alignment.links_to(&word("gr", 5)).count(), 1);
    assert_eq!(alignment.links_to(&word("he", 3)).count(), 1);

    corpus.remove_link(&god).unwrap();
    let alignment = corpus.link_set("alignment").unwrap();
    assert_eq!(alignment.len(), 4);
    assert_eq!(alignment.links_from(&word("en", 4)).count(), 0);
    assert_eq!(alignment.links_to(&word("gr", 5)).count(), 0);
    assert!(
        corpus
            .document("en")
            .unwrap()
            .span(&span_id("words", 4_u64))
            .is_some()
    );
    assert!(matches!(
        corpus.remove_link(&god),
        Err(CorpusError::UnknownLink(_))
    ));
    assert!(matches!(
        corpus.replace_link(&god, Link::new(word("en", 4), word("he", 3))),
        Err(CorpusError::UnknownLink(_))
    ));
}

#[derive(Debug)]
enum VisitError {
    Corpus(CorpusError),
    Stop,
}

impl From<CorpusError> for VisitError {
    fn from(error: CorpusError) -> Self {
        Self::Corpus(error)
    }
}

#[test]
fn visitors_stream_the_same_results_as_collecting_verbs() {
    let corpus = aligned();
    let query = || corpus.find().with_text("the");

    let mut selections = Vec::new();
    query()
        .visit_selections(|id, selection| {
            selections.push((id, selection));
            Ok::<_, CorpusError>(())
        })
        .unwrap();
    assert_eq!(selections, query().get_selection().unwrap());

    let mut passages = Vec::new();
    query()
        .visit_passages(|id, passage| {
            passages.push((id, passage.range(), passage.spans().count()));
            Ok::<_, CorpusError>(())
        })
        .unwrap();
    let collected: Vec<_> = query()
        .get_passages()
        .unwrap()
        .into_iter()
        .map(|(id, p)| (id, p.range(), p.spans().count()))
        .collect();
    assert_eq!(passages, collected);

    let mut spans = Vec::new();
    query()
        .visit_spans("words", |hit| {
            spans.push((hit.document_id, hit.layer, hit.span.id().cloned()));
            Ok::<_, CorpusError>(())
        })
        .unwrap();
    let collected: Vec<_> = query()
        .get_spans("words")
        .unwrap()
        .into_iter()
        .map(|hit| (hit.document_id, hit.layer, hit.span.id().cloned()))
        .collect();
    assert_eq!(spans, collected);
    assert_eq!(spans.len(), 3);
}

#[test]
fn visitors_stop_at_the_first_error() {
    let corpus = aligned();
    let mut calls = 0;
    let result = corpus.find().in_layer("words").visit_spans("words", |_| {
        calls += 1;
        Err(VisitError::Stop)
    });
    assert!(matches!(result, Err(VisitError::Stop)));
    assert_eq!(calls, 1);

    let result = corpus
        .find()
        .in_documents(["la"])
        .visit_selections(|_, _| Ok::<_, VisitError>(()));
    assert!(
        matches!(result, Err(VisitError::Corpus(CorpusError::UnknownDocument(id))) if id == "la")
    );

    // A document error carries its document ID.
    let result = corpus
        .find()
        .in_layer("missing")
        .visit_passages(|_, _| Ok::<_, VisitError>(()));
    assert!(matches!(
        result,
        Err(VisitError::Corpus(CorpusError::Query { document, error: Error::UnknownLayer(_) }))
            if document == "en"
    ));
}

/// A tiny deterministic generator, so the model test needs no dependencies.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, below: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % below as u64) as usize
    }
}

/// The touch rule from DESIGN.md, written independently of the library.
fn touches(span: &[Range<u32>], hits: &[Range<u32>]) -> bool {
    span.iter().any(|s| {
        hits.iter().any(|h| match (s.is_empty(), h.is_empty()) {
            (true, true) => s.start == h.start,
            (true, false) => h.start <= s.start && s.start <= h.end,
            (false, true) => false,
            (false, false) => s.start < h.end && h.start < s.end,
        })
    })
}

#[test]
fn corpus_traversal_matches_an_independent_relationship_model() {
    const DOCS: [&str; 3] = ["a", "b", "c"];
    let mut corpus = Corpus::new().with_link_set("links");
    let mut pool: Vec<(CorpusSpanRef, Range<u32>)> = Vec::new();
    for id in DOCS {
        let mut doc = Document::new(id).with_layer("words");
        for n in 0..30_u64 {
            let range = doc
                .push_span("words", &format!("{id}{n}"), |s| s.with_id(n))
                .unwrap();
            pool.push((word(id, n), range));
            doc.push(" ").unwrap();
        }
        corpus.add_document(doc).unwrap();
    }

    let mut rng = Lcg(0xc0ffee);
    let mut model: Vec<(Vec<usize>, Vec<usize>)> = Vec::new();
    for _ in 0..50 {
        let side = |rng: &mut Lcg| {
            (0..1 + rng.next(3))
                .map(|_| rng.next(pool.len()))
                .collect::<Vec<_>>()
        };
        let (from, to) = (side(&mut rng), side(&mut rng));
        corpus
            .add_link(
                "links",
                Link::new(
                    from.iter().map(|&i| pool[i].0.clone()).collect::<Vec<_>>(),
                    to.iter().map(|&i| pool[i].0.clone()).collect::<Vec<_>>(),
                ),
            )
            .unwrap();
        model.push((from, to));
    }

    for _ in 0..100 {
        let origin = DOCS[rng.next(DOCS.len())];
        let len = corpus.document(origin).unwrap().len();
        let start = rng.next(len as usize) as u32;
        let end = (start + 1 + rng.next(15) as u32).min(len);
        for forward in [true, false] {
            let mut expected: Vec<(String, Vec<Range<u32>>)> =
                DOCS.iter().map(|id| (id.to_string(), Vec::new())).collect();
            for (from, to) in &model {
                let (sources, targets) = if forward { (from, to) } else { (to, from) };
                let reached = sources.iter().any(|&i| {
                    pool[i].0.document() == origin && touches(&[pool[i].1.clone()], &[start..end])
                });
                if reached {
                    for &i in targets {
                        let slot = DOCS
                            .iter()
                            .position(|d| *d == pool[i].0.document())
                            .unwrap();
                        expected[slot].1.push(pool[i].1.clone());
                    }
                }
            }
            let expected: Vec<(String, Selection)> = expected
                .into_iter()
                .filter(|(_, ranges)| !ranges.is_empty())
                .map(|(id, ranges)| {
                    let selection = corpus.document(&id).unwrap().get_selection(ranges).unwrap();
                    (id, selection)
                })
                .collect();

            let query = corpus.find().in_documents([origin]).within(start..end);
            let query = if forward {
                query.follow_links("links")
            } else {
                query.follow_links_back("links")
            };
            assert_eq!(
                owned(query.get_selection().unwrap()),
                expected,
                "{origin} {start}..{end}, forward: {forward}"
            );
        }
    }
}

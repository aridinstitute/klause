//! Links owned by a single document: lookup, traversal, edits, and missing
//! endpoints. None of these tests use a corpus.
#![allow(clippy::result_large_err, clippy::single_range_in_vec_init)]

use std::ops::Range;

use klause::{
    Document, Error, Layer, Link, LinkId, LinkRef, MissingEndpoint, Query, SourceError, Span,
    SpanRef, SpanSource, Value, span_id,
};

const VERSES: [(&str, &str); 3] = [
    (
        "GEN 1:1",
        "In the beginning God created the heavens and the earth.",
    ),
    ("JHN 1:1", "In the beginning was the Word."),
    (
        "HEB 11:3",
        "By faith we understand that the universe was formed.",
    ),
];

/// Three verses in `verses`, a point note after the first, a discontinuous
/// span in `phrases`, and empty `xrefs` and `parallels` link sets.
fn bible() -> Document {
    let mut doc = Document::new("BSB")
        .with_layer("verses")
        .with_layer("notes")
        .with_layer("phrases")
        .with_link_set("xrefs")
        .with_link_set("parallels");
    for (id, text) in VERSES {
        let range = doc.push(text).unwrap();
        doc.add_span("verses", Span::from(range.clone()).with_id(id))
            .unwrap();
        if id == "GEN 1:1" {
            doc.add_span("notes", Span::from(range.end..range.end).with_id("n1"))
                .unwrap();
        }
        doc.push(" ").unwrap();
    }
    // "In the beginning" … "the Word" in John 1:1, read as one unit.
    let john = doc.ranges(&verse("JHN 1:1")).unwrap()[0].clone();
    doc.add_span(
        "phrases",
        Span::from([
            john.start..john.start + 16,
            john.start + 21..john.start + 29,
        ])
        .with_id("logos"),
    )
    .unwrap();
    doc
}

fn verse(id: &str) -> SpanRef {
    span_id("verses", id)
}

fn ranges(doc: &Document, span: &SpanRef) -> Vec<Range<u32>> {
    doc.ranges(span).unwrap().to_vec()
}

fn hits(query: Query<'_>) -> Vec<Range<u32>> {
    query.get_selection().unwrap().ranges().to_vec()
}

#[test]
fn local_links_work_without_a_corpus_and_index_both_directions() {
    let mut doc = bible();
    let link = doc
        .add_link(
            "xrefs",
            Link::new(verse("GEN 1:1"), verse("JHN 1:1")).with_attr("kind", "allusion"),
        )
        .unwrap();
    assert_eq!(link, LinkRef::new("xrefs", 1_u64));
    assert_eq!(link.set(), "xrefs");
    assert_eq!(link.id(), &LinkId::Int(1));

    let stored = doc.link(&link).unwrap();
    assert_eq!(stored.id(), Some(&LinkId::Int(1)));
    assert_eq!(stored.from(), [verse("GEN 1:1")]);
    assert_eq!(stored.to(), [verse("JHN 1:1")]);
    assert_eq!(stored.attr("kind"), Some(&Value::from("allusion")));

    let xrefs = doc.link_set("xrefs").unwrap();
    assert_eq!(xrefs.id(), "xrefs");
    assert_eq!(xrefs.len(), 1);
    assert!(doc.link_set("parallels").unwrap().is_empty());
    assert!(doc.link_set("missing").is_none());
    assert_eq!(
        doc.link_sets().map(|set| set.id()).collect::<Vec<_>>(),
        ["xrefs", "parallels"]
    );

    let ids = |links: Vec<&Link<SpanRef>>| -> Vec<LinkId> {
        links.into_iter().map(|l| l.id().unwrap().clone()).collect()
    };
    assert_eq!(
        ids(xrefs.links_from(&verse("GEN 1:1")).collect()),
        [LinkId::Int(1)]
    );
    assert_eq!(
        ids(xrefs.links_to(&verse("JHN 1:1")).collect()),
        [LinkId::Int(1)]
    );
    // Direction is explicit: a link is not found from its `to` side.
    assert_eq!(xrefs.links_from(&verse("JHN 1:1")).count(), 0);
    assert_eq!(xrefs.links_to(&verse("GEN 1:1")).count(), 0);
    assert_eq!(
        xrefs.link(&LinkId::Int(1)).unwrap().to(),
        [verse("JHN 1:1")]
    );
}

#[test]
fn grouped_links_deduplicate_endpoints_and_assign_ids_like_spans() {
    let mut doc = bible();
    let link = Link::new(
        [verse("GEN 1:1"), verse("JHN 1:1"), verse("GEN 1:1")],
        vec![verse("HEB 11:3"), verse("HEB 11:3")],
    );
    assert_eq!(link.from(), [verse("GEN 1:1"), verse("JHN 1:1")]);
    assert_eq!(link.to(), [verse("HEB 11:3")]);
    assert_eq!(link.id(), None);

    doc.add_link("xrefs", link.with_id(7_u64)).unwrap();
    doc.add_link(
        "xrefs",
        Link::new(verse("JHN 1:1"), verse("GEN 1:1")).with_id("creation"),
    )
    .unwrap();
    // Automatic IDs follow the largest integer ID, ignoring string IDs.
    let next = doc
        .add_link("xrefs", Link::new(verse("HEB 11:3"), verse("GEN 1:1")))
        .unwrap();
    assert_eq!(next.id(), &LinkId::Int(8));

    let xrefs = doc.link_set("xrefs").unwrap();
    assert_eq!(
        xrefs
            .links()
            .map(|l| l.id().unwrap().clone())
            .collect::<Vec<_>>(),
        [LinkId::Int(7), LinkId::from("creation"), LinkId::Int(8)],
        "links iterate in the order added",
    );
    // A many-to-one link is found from each of its `from` spans.
    assert_eq!(xrefs.links_from(&verse("JHN 1:1")).count(), 2);
    assert_eq!(xrefs.links_to(&verse("GEN 1:1")).count(), 2);
}

#[test]
fn link_attributes_follow_span_conventions() {
    let link = Link::new(verse("GEN 1:1"), verse("JHN 1:1"))
        .with_attr("source", "TSK")
        .with_attr("votes", [3, 5])
        .with_attr("source", "OpenBible");
    assert_eq!(link.attr("source"), Some(&Value::from("TSK")));
    assert_eq!(link.values("source").count(), 2);
    assert_eq!(
        link.values("votes").collect::<Vec<_>>(),
        [&Value::Int(3), &Value::Int(5)]
    );
    assert_eq!(
        link.attrs().map(|(key, _)| key).collect::<Vec<_>>(),
        ["source", "source", "votes", "votes"]
    );
    let link = link.set_attr("source", "TSK").remove_attr("votes");
    assert_eq!(
        link.attrs().collect::<Vec<_>>(),
        [("source", &Value::from("TSK"))]
    );
}

#[test]
fn follow_links_replaces_hits_with_destination_ranges_in_both_directions() {
    let mut doc = bible();
    doc.add_link("xrefs", Link::new(verse("GEN 1:1"), verse("JHN 1:1")))
        .unwrap();

    assert_eq!(
        hits(
            doc.find()
                .in_span("verses", "GEN 1:1")
                .follow_links("xrefs")
        ),
        ranges(&doc, &verse("JHN 1:1"))
    );
    assert_eq!(
        hits(
            doc.find()
                .in_span("verses", "JHN 1:1")
                .follow_links_back("xrefs")
        ),
        ranges(&doc, &verse("GEN 1:1"))
    );
    // Forward from a `to` endpoint finds nothing.
    assert!(
        hits(
            doc.find()
                .in_span("verses", "JHN 1:1")
                .follow_links("xrefs")
        )
        .is_empty()
    );
    // The whole text touches every origin.
    assert_eq!(doc.find().follow_links("xrefs").count().unwrap(), 1);
}

#[test]
fn traversal_unions_grouped_discontinuous_and_point_endpoints() {
    let mut doc = bible();
    let note = span_id("notes", "n1");
    let logos = span_id("phrases", "logos");
    doc.add_link(
        "xrefs",
        Link::new(verse("GEN 1:1"), [logos.clone(), note.clone()]),
    )
    .unwrap();

    let mut expected = ranges(&doc, &logos);
    expected.extend(ranges(&doc, &note));
    assert_eq!(
        hits(
            doc.find()
                .in_span("verses", "GEN 1:1")
                .follow_links("xrefs")
        ),
        doc.get_selection(expected).unwrap().ranges(),
    );

    // Starting from either discontinuous range of `logos` reaches GEN 1:1.
    let second = ranges(&doc, &logos)[1].clone();
    assert_eq!(
        hits(doc.find().within(second).follow_links_back("xrefs")),
        ranges(&doc, &verse("GEN 1:1"))
    );
}

#[test]
fn origin_endpoints_use_touch_semantics() {
    let mut doc = bible();
    let note = span_id("notes", "n1");
    doc.add_link("xrefs", Link::new(verse("GEN 1:1"), verse("JHN 1:1")))
        .unwrap();
    doc.add_link("parallels", Link::new(note.clone(), verse("HEB 11:3")))
        .unwrap();
    let genesis = ranges(&doc, &verse("GEN 1:1"))[0].clone();
    let point = genesis.end;

    // A non-empty endpoint must overlap the hit; meeting it is not enough.
    assert_eq!(
        doc.find()
            .within(genesis.end - 1..genesis.end + 1)
            .follow_links("xrefs")
            .count()
            .unwrap(),
        1
    );
    assert_eq!(
        doc.find()
            .within(genesis.end..genesis.end + 1)
            .follow_links("xrefs")
            .count()
            .unwrap(),
        0
    );
    // A point endpoint touches a hit that starts or ends at it.
    assert_eq!(
        doc.find()
            .within(point - 1..point)
            .follow_links("parallels")
            .count()
            .unwrap(),
        1
    );
    assert_eq!(
        doc.find()
            .within(point..point + 1)
            .follow_links("parallels")
            .count()
            .unwrap(),
        1
    );
    assert_eq!(
        doc.find()
            .within(point + 1..point + 2)
            .follow_links("parallels")
            .count()
            .unwrap(),
        0
    );
}

#[test]
fn traversal_is_a_planning_boundary() {
    let mut doc = bible();
    doc.add_link(
        "xrefs",
        Link::new(verse("GEN 1:1"), [verse("JHN 1:1"), verse("HEB 11:3")]),
    )
    .unwrap();

    // Steps before traversal select origins; steps after it narrow destinations.
    assert_eq!(
        hits(
            doc.find()
                .follow_links("xrefs")
                .in_span("verses", "HEB 11:3")
                .with_text("faith")
        ),
        [{
            let heb = ranges(&doc, &verse("HEB 11:3"))[0].start;
            heb + 3..heb + 8
        }]
    );
    // A text search written after traversal searches the destinations, not the origin.
    assert_eq!(
        doc.find()
            .in_span("verses", "GEN 1:1")
            .follow_links("xrefs")
            .with_text("created")
            .count()
            .unwrap(),
        0
    );
    assert_eq!(
        doc.find()
            .in_span("verses", "GEN 1:1")
            .with_text("created")
            .follow_links("xrefs")
            .count()
            .unwrap(),
        2
    );
}

#[test]
fn cycles_are_allowed_and_each_hop_is_explicit() {
    let mut doc = bible();
    doc.add_link("xrefs", Link::new(verse("GEN 1:1"), verse("JHN 1:1")))
        .unwrap();
    doc.add_link("xrefs", Link::new(verse("JHN 1:1"), verse("GEN 1:1")))
        .unwrap();

    let start = || doc.find().in_span("verses", "GEN 1:1");
    assert_eq!(
        hits(start().follow_links("xrefs")),
        ranges(&doc, &verse("JHN 1:1"))
    );
    assert_eq!(
        hits(start().follow_links("xrefs").follow_links("xrefs")),
        ranges(&doc, &verse("GEN 1:1"))
    );
    assert_eq!(
        hits(start().follow_links("xrefs").follow_links_back("xrefs")),
        ranges(&doc, &verse("GEN 1:1"))
    );
}

#[test]
fn link_sets_are_independent() {
    let mut doc = bible();
    doc.add_link(
        "xrefs",
        Link::new(verse("GEN 1:1"), verse("JHN 1:1")).with_id(1_u64),
    )
    .unwrap();
    doc.add_link(
        "parallels",
        Link::new(verse("GEN 1:1"), verse("HEB 11:3")).with_id(1_u64),
    )
    .unwrap();

    let start = || doc.find().in_span("verses", "GEN 1:1");
    assert_eq!(
        hits(start().follow_links("xrefs")),
        ranges(&doc, &verse("JHN 1:1"))
    );
    assert_eq!(
        hits(start().follow_links("parallels")),
        ranges(&doc, &verse("HEB 11:3"))
    );
    assert_eq!(
        doc.link(&LinkRef::new("parallels", 1_u64)).unwrap().to(),
        [verse("HEB 11:3")]
    );
}

#[test]
fn traversal_results_feed_every_final_verb() {
    let mut doc = bible();
    doc.add_link(
        "xrefs",
        Link::new(verse("GEN 1:1"), [verse("JHN 1:1"), verse("HEB 11:3")]),
    )
    .unwrap();
    let query = || {
        doc.find()
            .in_span("verses", "GEN 1:1")
            .follow_links("xrefs")
    };

    let verses = query().get_spans("verses").unwrap();
    assert_eq!(
        verses
            .iter()
            .map(|s| s.id().unwrap().clone())
            .collect::<Vec<_>>(),
        [
            klause::SpanId::from("JHN 1:1"),
            klause::SpanId::from("HEB 11:3")
        ]
    );
    assert_eq!(query().count_spans("verses").unwrap(), 2);
    let passages = query().with_layers(["verses"]).get_passages().unwrap();
    assert_eq!(passages.len(), 2);
    assert_eq!(passages[1].text(), VERSES[2].1);
}

#[test]
fn unknown_link_sets_fail_in_queries_and_edits() {
    let mut doc = bible();
    assert!(matches!(
        doc.find().follow_links("missing").count(),
        Err(Error::UnknownLinkSet(set)) if set == "missing"
    ));
    assert!(matches!(
        doc.find().follow_links_back("missing").get_selection(),
        Err(Error::UnknownLinkSet(_))
    ));
    assert!(matches!(
        doc.add_link("missing", Link::new(verse("GEN 1:1"), verse("JHN 1:1"))),
        Err(Error::UnknownLinkSet(_))
    ));
    assert!(
        matches!(doc.add_link_set("xrefs"), Err(Error::DuplicateLinkSet(set)) if set == "xrefs")
    );
    doc.add_link_set("new").unwrap();
    assert!(doc.link_set("new").unwrap().is_empty());
}

#[test]
#[should_panic]
fn builder_panics_on_duplicate_link_set() {
    let _ = Document::new("BSB")
        .with_link_set("xrefs")
        .with_link_set("xrefs");
}

struct OneHighlight;

impl SpanSource for OneHighlight {
    fn get_spans(&self, _: Range<u32>) -> Result<Vec<Span>, SourceError> {
        Ok(vec![Span::from(0..2).with_id(1_u64)])
    }
}

#[test]
fn invalid_links_are_rejected_without_changes() {
    let mut doc = bible();
    doc.add_layer(Layer::source("highlights", OneHighlight))
        .unwrap();
    doc.add_link(
        "xrefs",
        Link::new(verse("GEN 1:1"), verse("JHN 1:1")).with_id(1_u64),
    )
    .unwrap();

    let empty_from: Vec<SpanRef> = Vec::new();
    assert!(matches!(
        doc.add_link("xrefs", Link::new(empty_from.clone(), verse("JHN 1:1"))),
        Err(Error::EmptyLink)
    ));
    assert!(matches!(
        doc.add_link("xrefs", Link::new(verse("JHN 1:1"), empty_from)),
        Err(Error::EmptyLink)
    ));
    // The first `to` endpoint is valid; the whole link is still rejected.
    assert!(matches!(
        doc.add_link("xrefs", Link::new(verse("HEB 11:3"), [verse("JHN 1:1"), verse("REV 1:1")])),
        Err(Error::UnknownSpan(span)) if span == verse("REV 1:1")
    ));
    assert!(matches!(
        doc.add_link(
            "xrefs",
            Link::new(verse("HEB 11:3"), span_id("nope", 1_u64))
        ),
        Err(Error::UnknownSpan(_))
    ));
    assert!(matches!(
        doc.add_link("xrefs", Link::new(span_id("highlights", 1_u64), verse("JHN 1:1"))),
        Err(Error::SourceEndpoint(span)) if span == span_id("highlights", 1_u64)
    ));
    assert!(matches!(
        doc.add_link("xrefs", Link::new(verse("HEB 11:3"), verse("GEN 1:1")).with_id(1_u64)),
        Err(Error::DuplicateLinkId(link)) if link == LinkRef::new("xrefs", 1_u64)
    ));

    let xrefs = doc.link_set("xrefs").unwrap();
    assert_eq!(xrefs.len(), 1);
    assert_eq!(xrefs.links_from(&verse("HEB 11:3")).count(), 0);
    assert_eq!(xrefs.links_to(&verse("JHN 1:1")).count(), 1);
}

#[test]
fn replacing_and_removing_links_update_both_indexes() {
    let mut doc = bible();
    let link = doc
        .add_link("xrefs", Link::new(verse("GEN 1:1"), verse("JHN 1:1")))
        .unwrap();

    // The replacement's own ID is ignored, as with spans.
    doc.replace_link(
        &link,
        Link::new(verse("HEB 11:3"), verse("GEN 1:1"))
            .with_id(99_u64)
            .with_attr("kind", "creation"),
    )
    .unwrap();
    let xrefs = doc.link_set("xrefs").unwrap();
    assert_eq!(xrefs.len(), 1);
    assert_eq!(xrefs.links_from(&verse("GEN 1:1")).count(), 0);
    assert_eq!(xrefs.links_to(&verse("JHN 1:1")).count(), 0);
    let replaced = xrefs.links_from(&verse("HEB 11:3")).next().unwrap();
    assert_eq!(replaced.id(), Some(&LinkId::Int(1)));
    assert_eq!(replaced.attr("kind"), Some(&Value::from("creation")));
    assert!(doc.link(&LinkRef::new("xrefs", 99_u64)).is_none());

    let empty: Vec<SpanRef> = Vec::new();
    assert!(matches!(
        doc.replace_link(&link, Link::new(empty, verse("GEN 1:1"))),
        Err(Error::EmptyLink)
    ));
    assert!(matches!(
        doc.replace_link(
            &LinkRef::new("xrefs", 2_u64),
            Link::new(verse("GEN 1:1"), verse("JHN 1:1"))
        ),
        Err(Error::UnknownLink(_))
    ));

    doc.remove_link(&link).unwrap();
    assert!(doc.link(&link).is_none());
    let xrefs = doc.link_set("xrefs").unwrap();
    assert!(xrefs.is_empty());
    assert_eq!(xrefs.links_to(&verse("GEN 1:1")).count(), 0);
    // Endpoint spans are untouched.
    assert!(doc.span(&verse("HEB 11:3")).is_some());
    assert!(matches!(doc.remove_link(&link), Err(Error::UnknownLink(_))));
}

#[test]
fn links_follow_span_replacement_without_being_rewritten() {
    let mut doc = bible();
    doc.add_link("xrefs", Link::new(verse("GEN 1:1"), verse("JHN 1:1")))
        .unwrap();
    let john = ranges(&doc, &verse("JHN 1:1"))[0].clone();
    let word = john.end - 5..john.end - 1;
    doc.replace_span(&verse("JHN 1:1"), Span::from(word.clone()))
        .unwrap();

    assert_eq!(
        hits(
            doc.find()
                .in_span("verses", "GEN 1:1")
                .follow_links("xrefs")
        ),
        [word]
    );
}

#[test]
fn removed_endpoints_are_retained_reported_and_resolved_again() {
    let mut doc = bible();
    let link = doc
        .add_link(
            "xrefs",
            Link::new(verse("GEN 1:1"), [verse("JHN 1:1"), verse("HEB 11:3")]),
        )
        .unwrap();
    doc.add_link("parallels", Link::new(verse("JHN 1:1"), verse("HEB 11:3")))
        .unwrap();
    let john = ranges(&doc, &verse("JHN 1:1"));
    doc.remove_span(&verse("JHN 1:1")).unwrap();

    // The link and its retained reference survive.
    assert_eq!(
        doc.link(&link).unwrap().to(),
        [verse("JHN 1:1"), verse("HEB 11:3")]
    );
    assert_eq!(
        doc.link_set("xrefs")
            .unwrap()
            .links_to(&verse("JHN 1:1"))
            .count(),
        1
    );
    assert_eq!(
        doc.missing_endpoints(),
        [
            MissingEndpoint {
                link: link.clone(),
                endpoint: verse("JHN 1:1")
            },
            MissingEndpoint {
                link: LinkRef::new("parallels", 1_u64),
                endpoint: verse("JHN 1:1")
            },
        ]
    );

    // Traversing that link fails instead of returning partial results.
    assert!(matches!(
        doc.find().in_span("verses", "GEN 1:1").follow_links("xrefs").get_selection(),
        Err(Error::UnresolvedLink { link: l, endpoint }) if l == link && endpoint == verse("JHN 1:1")
    ));

    // A live member can match the group in reverse, but a deleted sibling
    // on that same side still makes the reached link unresolved.
    assert!(matches!(
        doc.find().in_span("verses", "HEB 11:3").follow_links_back("xrefs").count(),
        Err(Error::UnresolvedLink { link: l, endpoint }) if l == link && endpoint == verse("JHN 1:1")
    ));
    // Even a full-document query cannot match a link whose only origin was removed.
    assert_eq!(doc.find().follow_links("parallels").count().unwrap(), 0);

    // A stored span with no ranges is valid, but never touches even a full hit.
    doc.add_span(
        "verses",
        Span::from(Vec::<Range<u32>>::new()).with_id("JHN 1:1"),
    )
    .unwrap();
    assert!(doc.missing_endpoints().is_empty());
    assert_eq!(doc.find().follow_links("parallels").count().unwrap(), 0);
    doc.remove_span(&verse("JHN 1:1")).unwrap();
    // Links not reached by the hits do not fail the query.
    assert_eq!(
        doc.find()
            .in_span("verses", "HEB 11:3")
            .follow_links("xrefs")
            .count()
            .unwrap(),
        0
    );

    doc.add_span("verses", Span::from(john).with_id("JHN 1:1"))
        .unwrap();
    assert!(doc.missing_endpoints().is_empty());
    assert_eq!(
        doc.find()
            .in_span("verses", "GEN 1:1")
            .follow_links("xrefs")
            .count()
            .unwrap(),
        2,
        "GEN 1:1 links to both JHN 1:1 and HEB 11:3"
    );
}

#[test]
fn local_links_move_with_their_document() {
    let mut doc = bible();
    doc.add_link("xrefs", Link::new(verse("GEN 1:1"), verse("JHN 1:1")))
        .unwrap();
    let mut corpus = klause::Corpus::new();
    corpus.add_document(doc).unwrap();
    assert_eq!(
        corpus
            .document("BSB")
            .unwrap()
            .link_set("xrefs")
            .unwrap()
            .len(),
        1
    );
    assert!(
        corpus.link_set("xrefs").is_none(),
        "local links are not copied to the corpus"
    );

    let doc = corpus.remove_document("BSB").unwrap();
    assert_eq!(doc.link_set("xrefs").unwrap().len(), 1);
    assert_eq!(
        doc.find()
            .in_span("verses", "GEN 1:1")
            .follow_links("xrefs")
            .count()
            .unwrap(),
        1
    );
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
fn traversal_matches_an_independent_relationship_model() {
    let mut doc = Document::new("model")
        .with_layer("words")
        .with_layer("points")
        .with_layer("pairs")
        .with_link_set("links");
    let mut pool: Vec<(SpanRef, Vec<Range<u32>>)> = Vec::new();
    for n in 0..60_u64 {
        let range = doc
            .push_span("words", &format!("w{n}"), |s| s.with_id(n))
            .unwrap();
        pool.push((span_id("words", n), vec![range.clone()]));
        if n % 7 == 0 {
            doc.add_span("points", Span::from(range.end..range.end).with_id(n))
                .unwrap();
            pool.push((span_id("points", n), vec![range.end..range.end]));
        }
        doc.push(" ").unwrap();
    }
    for n in 0..10_u64 {
        let a = pool[(n * 5) as usize].1[0].clone();
        let b = pool[(n * 5 + 20) as usize].1[0].clone();
        doc.add_span("pairs", Span::from([a.clone(), b.clone()]).with_id(n))
            .unwrap();
        pool.push((span_id("pairs", n), vec![a, b]));
    }

    let mut rng = Lcg(0x5eed);
    let mut model: Vec<(Vec<usize>, Vec<usize>)> = Vec::new();
    for _ in 0..40 {
        let side = |rng: &mut Lcg| {
            (0..1 + rng.next(3))
                .map(|_| rng.next(pool.len()))
                .collect::<Vec<_>>()
        };
        let (from, to) = (side(&mut rng), side(&mut rng));
        doc.add_link(
            "links",
            Link::new(
                from.iter().map(|&i| pool[i].0.clone()).collect::<Vec<_>>(),
                to.iter().map(|&i| pool[i].0.clone()).collect::<Vec<_>>(),
            ),
        )
        .unwrap();
        model.push((from, to));
    }

    let len = doc.len();
    for case in 0..200 {
        let start = rng.next(len as usize) as u32;
        let end = if case % 5 == 0 {
            start
        } else {
            (start + 1 + rng.next(12) as u32).min(len)
        };
        let hit = doc.get_selection(start..end).unwrap();
        for forward in [true, false] {
            let mut expected = Vec::new();
            for (from, to) in &model {
                let (origin, destination) = if forward { (from, to) } else { (to, from) };
                if origin.iter().any(|&i| touches(&pool[i].1, hit.ranges())) {
                    for &i in destination {
                        expected.extend(pool[i].1.iter().cloned());
                    }
                }
            }
            let query = doc.find().within(start..end);
            let actual = if forward {
                query.follow_links("links")
            } else {
                query.follow_links_back("links")
            };
            assert_eq!(
                actual.get_selection().unwrap(),
                doc.get_selection(expected).unwrap(),
                "hit {start}..{end}, forward: {forward}"
            );
        }
    }

    // Endpoint lookups agree with the model too.
    let set = doc.link_set("links").unwrap();
    for (index, (endpoint, _)) in pool.iter().enumerate() {
        let from = model
            .iter()
            .filter(|(from, _)| from.contains(&index))
            .count();
        let to = model.iter().filter(|(_, to)| to.contains(&index)).count();
        assert_eq!(set.links_from(endpoint).count(), from, "{endpoint:?}");
        assert_eq!(set.links_to(endpoint).count(), to, "{endpoint:?}");
    }
}

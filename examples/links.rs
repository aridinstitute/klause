//! Link spans together, inside one document and across documents.
//!
//! Cross-references between verses of one Bible are document-owned links; the
//! alignment between an English translation and its original-language words
//! is a corpus-owned link. Neither touches the spans themselves.
use klause::{Corpus, CorpusSpanRef, Document, Link, Span, span_id};

// Two verses sharing one theme, linked inside a single document.
fn cross_references() -> Result<Document, klause::Error> {
    let mut doc = Document::new("BSB")
        .with_layer("verses")
        .with_link_set("xrefs");
    for (id, text) in [
        (
            "GEN 3:15",
            "And I will put enmity between you and the woman",
        ),
        (
            "ROM 16:20",
            "The God of peace will soon crush Satan under your feet",
        ),
    ] {
        let range = doc.push(text)?;
        doc.add_span("verses", Span::from(range).with_id(id))?;
        doc.push(" ")?;
    }

    doc.add_link(
        "xrefs",
        Link::new(
            span_id("verses", "GEN 3:15"),
            span_id("verses", "ROM 16:20"),
        )
        .with_attr("kind", "promise"),
    )?;

    // Both directions work; a lookup never scans the set.
    let xrefs = doc.link_set("xrefs").unwrap();
    assert_eq!(xrefs.links_from(&span_id("verses", "GEN 3:15")).count(), 1);
    assert_eq!(xrefs.links_to(&span_id("verses", "ROM 16:20")).count(), 1);

    // Traversal is a query step: from the verse to the verses it cites.
    let cited = doc
        .find()
        .in_span("verses", "GEN 3:15")
        .follow_links("xrefs")
        .get_spans("verses")?;
    assert_eq!(cited[0].id(), Some(&"ROM 16:20".into()));
    Ok(doc)
}

// Four aligned words across an English and a Hebrew document.
fn alignment() -> Result<(), Box<dyn std::error::Error>> {
    let mut corpus = Corpus::new().with_link_set("alignment");
    for (id, words) in [
        ("en", &["In", "the", "beginning"][..]),
        ("he", &["בראשית"][..]),
    ] {
        let mut doc = Document::new(id).with_layer("words");
        for (n, word) in words.iter().enumerate() {
            if n > 0 {
                doc.push(" ")?;
            }
            doc.push_span("words", word, |s| s.with_id(n as u64 + 1))?;
        }
        corpus.add_document(doc)?;
    }

    let word = |doc: &str, n: u64| CorpusSpanRef::new(doc, "words", n);
    // One grouped link: the three English words align to one Hebrew word.
    corpus.add_link(
        "alignment",
        Link::new([word("en", 1), word("en", 2), word("en", 3)], word("he", 1)),
    )?;

    // From a match in the translation to the original-language text.
    let original = corpus
        .find()
        .in_documents(["en"])
        .with_text("beginning")
        .follow_links("alignment")
        .get_passages()?;
    assert_eq!(original[0].0, "he");
    assert_eq!(original[0].1.text(), "בראשית");

    // And back: every English word aligned to that Hebrew word.
    let back = corpus
        .find()
        .in_documents(["he"])
        .follow_links_back("alignment")
        .get_spans("words")?;
    assert_eq!(back.len(), 3);
    assert!(back.iter().all(|hit| hit.document_id == "en"));
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let doc = cross_references()?;
    assert_eq!(doc.link_set("xrefs").unwrap().len(), 1);
    alignment()
}

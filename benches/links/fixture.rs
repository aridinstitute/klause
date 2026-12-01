//! Generated fixtures for the link benchmarks: two Bible-sized translations
//! with word alignments, high-fanout link sets, local cross-references, and
//! the 66-document word corpus from `benches/corpus.rs`.
#![allow(dead_code)]

use klause::{Corpus, CorpusSpanRef, Document, Link, Span, span_id};

/// Words in each translation. Ten-word blocks give 9 alignment groups each.
pub const WORDS: u64 = 878_000;
pub const WORDS_PER_VERSE: u64 = 28;
pub const VERSES: u64 = WORDS.div_ceil(WORDS_PER_VERSE);
const BLOCK: u64 = 10;
/// Alignment links: 790,200.
pub const GROUPS: u64 = WORDS / BLOCK * 9;
/// Endpoints across all alignment links (21 per block): 1,843,800.
pub const ENDPOINTS: u64 = WORDS / BLOCK * 21;
/// Links in the `fanout` set, and `from` endpoints of the one `wide` link.
pub const FANOUT: u64 = 10_000;
/// Local verse-to-verse links in the English document.
pub const XREFS: u64 = 340_000;
/// A word starting a block, so it is in one one-to-one alignment group.
pub const MID_WORD: u64 = WORDS / 2 + 1;
pub const MID_VERSE: u64 = VERSES / 2;

pub const CORPUS_DOCUMENTS: usize = 66;
pub const CORPUS_WORDS: usize = 12_000;

#[derive(Clone, Copy)]
pub enum Ids {
    /// Assigned automatically, like span IDs.
    Int,
    /// `a0`, `a1`, …
    Str,
}

pub fn verse_id(n: u64) -> String {
    format!("V{n}")
}

/// One translation: `words` numbered from 1 and `verses` named `V0`, `V1`, ….
pub fn translation(id: &str, word: &str) -> Document {
    let mut doc = Document::new(id).with_layer("words").with_layer("verses");
    let mut verse_start = 0;
    for n in 1..=WORDS {
        doc.push_span("words", word, |s| s.with_id(n)).unwrap();
        if n % WORDS_PER_VERSE == 0 || n == WORDS {
            let verse = verse_id((n - 1) / WORDS_PER_VERSE);
            doc.add_span(
                "verses",
                Span::from(verse_start..doc.len()).with_id(verse.as_str()),
            )
            .unwrap();
            doc.push(" ").unwrap();
            verse_start = doc.len();
        } else {
            doc.push(" ").unwrap();
        }
    }
    doc
}

pub fn word(document: &str, n: u64) -> CorpusSpanRef {
    CorpusSpanRef::new(document, "words", n)
}

/// English and Hebrew translations with an empty `alignment` set.
pub fn translations() -> Corpus {
    let mut corpus = Corpus::new();
    corpus.add_document(translation("en", "word")).unwrap();
    corpus.add_document(translation("he", "דבר")).unwrap();
    corpus.add_link_set("alignment").unwrap();
    corpus
}

/// Per ten-word block: six one-to-one groups, one two-to-two, one
/// one-to-two, and one one-to-one that shares its Hebrew word with the
/// previous group. Generated lazily so memory runs do not count the inputs.
pub fn alignments(ids: Ids) -> impl Iterator<Item = Link<CorpusSpanRef>> {
    (0..WORDS / BLOCK).flat_map(move |block| {
        let w = |doc: &str, k: u64| word(doc, block * BLOCK + k + 1);
        let mut groups = Vec::with_capacity(9);
        for k in 0..6 {
            groups.push((vec![w("en", k)], vec![w("he", k)]));
        }
        groups.push((vec![w("en", 6), w("en", 7)], vec![w("he", 6), w("he", 7)]));
        groups.push((vec![w("en", 8)], vec![w("he", 8), w("he", 9)]));
        groups.push((vec![w("en", 9)], vec![w("he", 9)]));
        groups.into_iter().enumerate().map(move |(i, (from, to))| {
            let link = Link::new(from, to);
            match ids {
                Ids::Int => link,
                Ids::Str => link.with_id(format!("a{}", block * 9 + i as u64).as_str()),
            }
        })
    })
}

pub fn add_alignments(corpus: &mut Corpus, links: impl IntoIterator<Item = Link<CorpusSpanRef>>) {
    for link in links {
        corpus.add_link("alignment", link).unwrap();
    }
}

pub fn aligned(ids: Ids) -> Corpus {
    let mut corpus = translations();
    add_alignments(&mut corpus, alignments(ids));
    corpus
}

/// `fanout`: one Hebrew word in 10,000 one-to-one links. `wide`: one link
/// from 10,000 English words to that Hebrew word.
pub fn add_fanout(corpus: &mut Corpus) {
    corpus.add_link_set("fanout").unwrap();
    corpus.add_link_set("wide").unwrap();
    for n in 1..=FANOUT {
        corpus
            .add_link("fanout", Link::new(word("en", n), word("he", 1)))
            .unwrap();
    }
    let wide: Vec<_> = (1..=FANOUT).map(|n| word("en", n)).collect();
    corpus
        .add_link("wide", Link::new(wide, word("he", 1)))
        .unwrap();
}

/// Local verse-to-verse links with string IDs, generated lazily.
pub fn xrefs() -> impl Iterator<Item = Link<klause::SpanRef>> {
    (0..XREFS).map(|n| {
        let from = span_id("verses", verse_id(n * 7 % VERSES).as_str());
        let to = span_id("verses", verse_id((n * 13 + 1) % VERSES).as_str());
        Link::new(from, to).with_id(format!("x{n}").as_str())
    })
}

pub fn add_xrefs(doc: &mut Document, links: impl IntoIterator<Item = Link<klause::SpanRef>>) {
    doc.add_link_set("xrefs").unwrap();
    for link in links {
        doc.add_link("xrefs", link).unwrap();
    }
}

/// The `benches/corpus.rs` fixture: documents of 12,000 words, one in eight a verb.
pub fn word_corpus(documents: usize) -> Corpus {
    let mut corpus = Corpus::new();
    for n in 0..documents {
        let language = if n % 3 == 0 { "fr" } else { "en" };
        let mut doc = Document::new(format!("book-{n:02}"))
            .with_attr("language", language)
            .with_layer("words");
        for word in 0..CORPUS_WORDS {
            let (text, pos) = if word % 8 == 0 {
                ("walk", "verb")
            } else {
                ("road", "noun")
            };
            doc.push_span("words", text, |span| span.with_attr("pos", pos))
                .unwrap();
            doc.push(" ").unwrap();
        }
        corpus.add_document(doc).unwrap();
    }
    corpus
}

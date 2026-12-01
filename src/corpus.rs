use alloc::{
    boxed::Box,
    collections::{BTreeMap, BTreeSet},
    string::String,
    vec,
    vec::Vec,
};
use core::{fmt, ops::Range};

use crate::query::ValueCounts;
use crate::{
    CorpusSpanRef, Distance, Document, Error, IntoSelection, Link, LinkRef, LinkSet,
    MissingEndpoint, Passage, Query, Selection, Span, SpanFilter, SpanId, Value, span_id, spans_in,
};

/// An in-memory collection of documents with unique IDs.
///
/// Queries run independently on each selected document. Byte offsets and span
/// targets always belong to one document; nothing matches across a boundary
/// except [`CorpusQuery::follow_links`], which follows corpus-owned links.
#[derive(Debug, Default)]
pub struct Corpus {
    documents: BTreeMap<String, Document>,
    link_sets: Vec<LinkSet<CorpusSpanRef>>,
}

impl Corpus {
    /// Creates an empty corpus.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a document without replacing an existing document with the same ID.
    pub fn add_document(&mut self, document: Document) -> Result<(), CorpusError> {
        use alloc::collections::btree_map::Entry;

        match self.documents.entry(document.id().into()) {
            Entry::Vacant(entry) => {
                entry.insert(document);
                Ok(())
            }
            Entry::Occupied(entry) => Err(CorpusError::DuplicateDocument(entry.key().clone())),
        }
    }

    /// Borrows the document with this ID, if present.
    pub fn document(&self, id: &str) -> Option<&Document> {
        self.documents.get(id)
    }

    /// Removes and returns the document with this ID, if present.
    pub fn remove_document(&mut self, id: &str) -> Option<Document> {
        self.documents.remove(id)
    }

    /// Iterates over documents in ascending ID order.
    pub fn documents(&self) -> impl ExactSizeIterator<Item = &Document> {
        self.documents.values()
    }

    /// Adds an empty corpus-owned link set. Panics if the ID is taken; use
    /// [`Corpus::add_link_set`] for a recoverable error.
    pub fn with_link_set(mut self, id: impl Into<String>) -> Self {
        self.add_link_set(id).expect("link set IDs must be unique");
        self
    }

    /// Adds an empty corpus-owned link set. Documents' own link sets with the
    /// same ID are separate and keep their own link IDs.
    pub fn add_link_set(&mut self, id: impl Into<String>) -> Result<(), CorpusError> {
        let id = id.into();
        if self.link_sets.iter().any(|set| set.id() == id) {
            return Err(CorpusError::DuplicateLinkSet(id));
        }
        self.link_sets.push(LinkSet::new(id));
        Ok(())
    }

    /// Borrows the corpus-owned link set with this ID.
    pub fn link_set(&self, id: &str) -> Option<&LinkSet<CorpusSpanRef>> {
        self.link_sets.iter().find(|set| set.id() == id)
    }

    /// Iterates over corpus-owned link sets in the order they were added.
    pub fn link_sets(&self) -> impl Iterator<Item = &LinkSet<CorpusSpanRef>> {
        self.link_sets.iter()
    }

    fn validate_endpoints(&self, link: &Link<CorpusSpanRef>) -> Result<(), CorpusError> {
        if link.from().is_empty() || link.to().is_empty() {
            return Err(CorpusError::EmptyLink);
        }
        for endpoint in link.from().iter().chain(link.to()) {
            let document = self
                .document(endpoint.document())
                .ok_or_else(|| CorpusError::UnknownEndpoint(endpoint.clone()))?;
            let local = endpoint.local();
            let layer = document
                .layer(local.layer())
                .ok_or_else(|| CorpusError::UnknownEndpoint(endpoint.clone()))?;
            if layer.is_source() {
                return Err(CorpusError::SourceEndpoint(endpoint.clone()));
            }
            if layer.slot(local.id().into()).is_none() {
                return Err(CorpusError::UnknownEndpoint(endpoint.clone()));
            }
        }
        Ok(())
    }

    /// Adds a corpus-owned link. Endpoints may be in the same or different
    /// documents and must currently resolve to stored spans.
    pub fn add_link(
        &mut self,
        set: &str,
        link: Link<CorpusSpanRef>,
    ) -> Result<LinkRef, CorpusError> {
        let index = self
            .link_sets
            .iter()
            .position(|stored| stored.id() == set)
            .ok_or_else(|| CorpusError::UnknownLinkSet(set.into()))?;
        self.validate_endpoints(&link)?;
        let link_set = &mut self.link_sets[index];
        let id = link_set
            .insert(link)
            .map_err(|duplicate| CorpusError::DuplicateLinkId(LinkRef::new(set, duplicate)))?;
        Ok(LinkRef::new(set, id))
    }

    /// Replaces a corpus-owned link's endpoints and attributes, keeping its ID.
    pub fn replace_link(
        &mut self,
        reference: &LinkRef,
        link: Link<CorpusSpanRef>,
    ) -> Result<(), CorpusError> {
        let index = self
            .link_sets
            .iter()
            .position(|stored| stored.id() == reference.set())
            .ok_or_else(|| CorpusError::UnknownLinkSet(reference.set().into()))?;
        let slot = self.link_sets[index]
            .slot_of(reference.id())
            .ok_or_else(|| CorpusError::UnknownLink(reference.clone()))?;
        self.validate_endpoints(&link)?;
        self.link_sets[index].replace(slot, link);
        Ok(())
    }

    /// Removes a corpus-owned link. Its endpoint spans are not changed.
    pub fn remove_link(&mut self, reference: &LinkRef) -> Result<(), CorpusError> {
        let index = self
            .link_sets
            .iter()
            .position(|stored| stored.id() == reference.set())
            .ok_or_else(|| CorpusError::UnknownLinkSet(reference.set().into()))?;
        let slot = self.link_sets[index]
            .slot_of(reference.id())
            .ok_or_else(|| CorpusError::UnknownLink(reference.clone()))?;
        self.link_sets[index].remove(slot);
        Ok(())
    }

    /// Borrows the corpus-owned link at this reference.
    pub fn link(&self, reference: &LinkRef) -> Option<&Link<CorpusSpanRef>> {
        self.link_set(reference.set())?.link(reference.id())
    }

    /// Reports corpus-owned link endpoints that do not resolve, including
    /// endpoints in removed documents. Document-owned links are reported by
    /// [`Document::missing_endpoints`].
    pub fn missing_endpoints(&self) -> Vec<MissingEndpoint<CorpusSpanRef>> {
        let mut missing = Vec::new();
        for set in &self.link_sets {
            missing.extend(set.missing(|endpoint| {
                self.document(endpoint.document()).is_none_or(|document| {
                    document
                        .span_location_by_id(endpoint.local().layer(), endpoint.local().id().into())
                        .is_none()
                })
            }));
        }
        missing
    }

    /// Starts a query over all documents in this corpus.
    pub fn find(&self) -> CorpusQuery<'_> {
        CorpusQuery {
            corpus: self,
            stages: vec![Stage::default()],
            hops: Vec::new(),
        }
    }
}

type DocumentFilter<'a> = Box<dyn Fn(&Document) -> bool + 'a>;
type QueryStep<'a> = Box<dyn Fn(Query<'a>) -> Query<'a> + 'a>;

/// The document selection and query steps of one traversal stage.
#[derive(Default)]
struct Stage<'a> {
    ids: Option<BTreeSet<String>>,
    filters: Vec<DocumentFilter<'a>>,
    steps: Vec<QueryStep<'a>>,
}

/// A one-hop link traversal between two stages.
struct Hop {
    set: String,
    back: bool,
}

/// A query that applies the same steps independently to each selected document.
///
/// Document filters run before text or span steps, regardless of builder order.
/// Results follow ascending document ID order, then the usual order within each
/// document. An error in a document query aborts the corpus query and reports the
/// document ID. In particular, a required layer missing from a selected document
/// is an error; use [`CorpusQuery::filter_documents`] to skip such documents.
///
/// [`CorpusQuery::follow_links`] splits the query into stages: selections and
/// filters written before it choose the origin documents and hits, and those
/// written after it apply to the documents the links reach.
pub struct CorpusQuery<'a> {
    corpus: &'a Corpus,
    stages: Vec<Stage<'a>>,
    hops: Vec<Hop>,
}

impl<'a> CorpusQuery<'a> {
    fn stage(&mut self) -> &mut Stage<'a> {
        self.stages.last_mut().expect("a query always has a stage")
    }

    /// Sets the eligible document IDs, replacing an earlier list in this
    /// traversal stage. Repeated IDs are ignored. If any ID is unknown, the
    /// final verb returns an error.
    pub fn in_documents(mut self, ids: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.stage().ids = Some(ids.into_iter().map(Into::into).collect());
        self
    }

    /// Narrows the eligible documents to those satisfying the predicate.
    /// Multiple predicates must all match. Inspect [`Document::values`] to filter
    /// by metadata or [`Document::layer`] to cope with heterogeneous layers.
    pub fn filter_documents(mut self, predicate: impl Fn(&Document) -> bool + 'a) -> Self {
        self.stage().filters.push(Box::new(predicate));
        self
    }

    fn step(mut self, apply: impl Fn(Query<'a>) -> Query<'a> + 'a) -> Self {
        self.stage().steps.push(Box::new(apply));
        self
    }

    /// Keeps the portions of the hits within a selection resolved in each document.
    pub fn within(self, selection: impl IntoSelection + Clone + 'a) -> Self {
        self.step(move |query| query.within(selection.clone()))
    }

    /// Removes the portions of the hits inside a selection resolved in each document.
    pub fn outside(self, selection: impl IntoSelection + Clone + 'a) -> Self {
        self.step(move |query| query.outside(selection.clone()))
    }

    /// Keeps the portions of the hits covered by the named layer in each document.
    pub fn in_layer(self, layer: impl Into<String>) -> Self {
        self.within(spans_in(layer))
    }

    /// Keeps the portions of the hits covered by the named span in each document.
    pub fn in_span(self, layer: impl Into<String>, id: impl Into<SpanId>) -> Self {
        self.within(span_id(layer, id))
    }

    /// Finds literal occurrences wholly within each document's hit ranges.
    pub fn with_text(self, text: &str) -> Self {
        let text = String::from(text);
        self.step(move |query| query.with_text(&text))
    }

    /// Finds occurrences using Unicode lowercase and ignoring combining marks.
    pub fn with_text_folded(self, text: &str) -> Self {
        let text = String::from(text);
        self.step(move |query| query.with_text_folded(&text))
    }

    /// Keeps hits followed by a matching span range in the same document.
    pub fn followed_by(self, filter: impl Into<SpanFilter>, distance: Distance) -> Self {
        let filter = filter.into();
        self.step(move |query| query.followed_by(filter.clone(), distance.clone()))
    }

    /// Keeps hits preceded by a matching span range in the same document.
    pub fn preceded_by(self, filter: impl Into<SpanFilter>, distance: Distance) -> Self {
        let filter = filter.into();
        self.step(move |query| query.preceded_by(filter.clone(), distance.clone()))
    }

    /// Expands hits to the ranges of touching spans within each document.
    pub fn expand_to(self, filter: impl Into<SpanFilter>) -> Self {
        let filter = filter.into();
        self.step(move |query| query.expand_to(filter.clone()))
    }

    /// Replaces the hits with the `to` endpoints of links in `set`, from both
    /// corpus-owned and document-owned sets with that ID, whose `from`
    /// endpoints touch a hit. Hits may move to other documents.
    ///
    /// This starts a new stage: document selections and filters written
    /// before it choose the origin documents, and those written after it
    /// restrict the destination documents.
    /// The set must exist on the corpus or on an eligible origin document.
    pub fn follow_links(mut self, set: impl Into<String>) -> Self {
        self.hops.push(Hop {
            set: set.into(),
            back: false,
        });
        self.stages.push(Stage::default());
        self
    }

    /// Like [`CorpusQuery::follow_links`], from `to` endpoints back to `from` endpoints.
    pub fn follow_links_back(mut self, set: impl Into<String>) -> Self {
        self.hops.push(Hop {
            set: set.into(),
            back: true,
        });
        self.stages.push(Stage::default());
        self
    }

    /// Snapshots the current hit ranges so returned passages expose them via [`Passage::hits`].
    ///
    /// Calling this before [`CorpusQuery::expand_to`] preserves the matched sub-ranges within
    /// each expanded passage. Multiple calls within a stage union their hits.
    pub fn highlight(self) -> Self {
        self.step(Query::highlight)
    }

    /// Limits the layers loaded for passages without changing which text matches.
    pub fn with_layers(self, layers: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let layers: Vec<String> = layers.into_iter().map(Into::into).collect();
        self.step(move |query| query.with_layers(layers.iter().cloned()))
    }

    fn build_query(
        &self,
        doc: &'a Document,
        stage: &Stage<'a>,
        initial: Option<Selection>,
    ) -> Query<'a> {
        let query = doc.find();
        let query = match initial {
            Some(hits) => query.with_hits(hits),
            None => query,
        };
        stage.steps.iter().fold(query, |query, step| step(query))
    }

    /// Adds the destination ranges from one origin document to this hop's frontier.
    fn follow_from(
        &self,
        hop: &Hop,
        doc: &'a Document,
        hits: &Selection,
        dest: &mut BTreeMap<&'a str, Vec<Range<u32>>>,
    ) -> Result<(), CorpusError> {
        if let Some(local) = doc.link_set(&hop.set) {
            let followed =
                local
                    .follow(doc, hits, hop.back)
                    .map_err(|error| CorpusError::Query {
                        document: doc.id().into(),
                        error,
                    })?;
            if !followed.is_empty() {
                dest.entry(doc.id())
                    .or_default()
                    .extend(followed.into_ranges());
            }
        }
        if let Some(set) = self.corpus.link_set(&hop.set) {
            set.follow_corpus(self.corpus, doc, hits, hop.back, |id, ranges| {
                if !ranges.is_empty() {
                    dest.entry(id).or_default().extend_from_slice(ranges);
                }
            })?;
        }
        Ok(())
    }

    /// Runs every stage but the last and returns each eligible document with
    /// the hits it carries into the last stage.
    fn prepare(&self) -> Result<Vec<(&'a Document, Option<Selection>)>, CorpusError> {
        let stage = &self.stages[0];
        let mut frontier: Vec<(&'a Document, Option<Selection>)> = Vec::new();
        if let Some(ids) = &stage.ids {
            let documents = ids
                .iter()
                .map(|id| {
                    self.corpus
                        .document(id)
                        .ok_or_else(|| CorpusError::UnknownDocument(id.clone()))
                })
                .collect::<Result<Vec<_>, _>>()?;
            frontier.extend(
                documents
                    .into_iter()
                    .filter(|doc| stage.filters.iter().all(|filter| filter(doc)))
                    .map(|doc| (doc, None)),
            );
        } else {
            frontier.extend(
                self.corpus
                    .documents()
                    .filter(|doc| stage.filters.iter().all(|filter| filter(doc)))
                    .map(|doc| (doc, None)),
            );
        }
        for (i, hop) in self.hops.iter().enumerate() {
            let stage = &self.stages[i];
            if self.corpus.link_set(&hop.set).is_none()
                && !frontier
                    .iter()
                    .any(|(doc, _)| doc.link_set(&hop.set).is_some())
            {
                return Err(CorpusError::UnknownLinkSet(hop.set.clone()));
            }
            let mut dest = BTreeMap::new();
            for (doc, initial) in frontier {
                let hits = self
                    .build_query(doc, stage, initial)
                    .get_selection()
                    .map_err(|error| CorpusError::Query {
                        document: doc.id().into(),
                        error,
                    })?;
                if !hits.is_empty() {
                    self.follow_from(hop, doc, &hits, &mut dest)?;
                }
            }
            let next = &self.stages[i + 1];
            let mut following: Vec<(&'a Document, Option<Selection>)> = Vec::new();
            if let Some(ids) = &next.ids {
                for id in ids {
                    let doc = self
                        .corpus
                        .document(id)
                        .ok_or_else(|| CorpusError::UnknownDocument(id.clone()))?;
                    if next.filters.iter().all(|filter| filter(doc))
                        && let Some(ranges) = dest.remove(doc.id())
                    {
                        following.push((doc, Some(Selection::from_ranges(ranges))));
                    }
                }
            } else {
                for (id, ranges) in dest {
                    let doc = self
                        .corpus
                        .document(id)
                        .expect("destination documents are validated while following links");
                    if next.filters.iter().all(|filter| filter(doc)) {
                        following.push((doc, Some(Selection::from_ranges(ranges))));
                    }
                }
            }
            frontier = following;
        }
        Ok(frontier)
    }

    fn for_each(
        self,
        mut run: impl FnMut(&'a Document, Query<'a>) -> Result<(), Error>,
    ) -> Result<(), CorpusError> {
        let stage = self.stages.last().expect("a query always has a stage");
        for (doc, initial) in self.prepare()? {
            run(doc, self.build_query(doc, stage, initial)).map_err(|error| {
                CorpusError::Query {
                    document: doc.id().into(),
                    error,
                }
            })?;
        }
        Ok(())
    }

    /// Returns each nonempty selection paired with its document ID.
    pub fn get_selection(self) -> Result<Vec<(&'a str, Selection)>, CorpusError> {
        let mut selections = Vec::new();
        self.for_each(|doc, query| {
            let hits = query.get_selection()?;
            if !hits.is_empty() {
                selections.push((doc.id(), hits));
            }
            Ok(())
        })?;
        Ok(selections)
    }

    /// Calls `visit` with each nonempty selection, in document order, without
    /// retaining earlier documents' results. Stops at the first error.
    pub fn visit_selections<E: From<CorpusError>>(
        self,
        mut visit: impl FnMut(&'a str, Selection) -> Result<(), E>,
    ) -> Result<(), E> {
        let stage = self.stages.last().expect("a query always has a stage");
        for (doc, initial) in self.prepare().map_err(E::from)? {
            let hits = self
                .build_query(doc, stage, initial)
                .get_selection()
                .map_err(|error| {
                    E::from(CorpusError::Query {
                        document: doc.id().into(),
                        error,
                    })
                })?;
            if !hits.is_empty() {
                visit(doc.id(), hits)?;
            }
        }
        Ok(())
    }

    /// Returns a passage for each matching range, paired with its document ID.
    pub fn get_passages(self) -> Result<Vec<(&'a str, Passage)>, CorpusError> {
        let mut passages = Vec::new();
        self.for_each(|doc, query| {
            passages.extend(
                query
                    .get_passages()?
                    .into_iter()
                    .map(|passage| (doc.id(), passage)),
            );
            Ok(())
        })?;
        Ok(passages)
    }

    /// Calls `visit` with each passage. Passages for one document are built
    /// before the first is visited; earlier documents' passages are not retained.
    pub fn visit_passages<E: From<CorpusError>>(
        self,
        mut visit: impl FnMut(&'a str, Passage) -> Result<(), E>,
    ) -> Result<(), E> {
        let stage = self.stages.last().expect("a query always has a stage");
        for (doc, initial) in self.prepare().map_err(E::from)? {
            let passages = self
                .build_query(doc, stage, initial)
                .get_passages()
                .map_err(|error| {
                    E::from(CorpusError::Query {
                        document: doc.id().into(),
                        error,
                    })
                })?;
            for passage in passages {
                visit(doc.id(), passage)?;
            }
        }
        Ok(())
    }

    /// Returns spans that match the filter and touch a hit in their document.
    pub fn get_spans(
        self,
        filter: impl Into<SpanFilter>,
    ) -> Result<Vec<CorpusSpan<'a>>, CorpusError> {
        let filter = filter.into();
        let mut spans = Vec::new();
        self.for_each(|doc, query| {
            spans.extend(
                query
                    .matched_spans(&filter)?
                    .into_iter()
                    .map(|matched| CorpusSpan {
                        document_id: doc.id(),
                        layer: doc.layers().nth(matched.layer_index).unwrap().id(),
                        span: matched.span,
                    }),
            );
            Ok(())
        })?;
        Ok(spans)
    }

    /// Calls `visit` with each matching span, in the order of [`CorpusQuery::get_spans`].
    /// Spans for one document are built before the first is visited; earlier
    /// documents' spans are not retained.
    pub fn visit_spans<E: From<CorpusError>>(
        self,
        filter: impl Into<SpanFilter>,
        mut visit: impl FnMut(CorpusSpan<'a>) -> Result<(), E>,
    ) -> Result<(), E> {
        let filter = filter.into();
        let stage = self.stages.last().expect("a query always has a stage");
        for (doc, initial) in self.prepare().map_err(E::from)? {
            let matched = self
                .build_query(doc, stage, initial)
                .matched_spans(&filter)
                .map_err(|error| {
                    E::from(CorpusError::Query {
                        document: doc.id().into(),
                        error,
                    })
                })?;
            for matched in matched {
                visit(CorpusSpan {
                    document_id: doc.id(),
                    layer: doc.layers().nth(matched.layer_index).unwrap().id(),
                    span: matched.span,
                })?;
            }
        }
        Ok(())
    }

    /// Counts matching ranges across the selected documents.
    pub fn count(self) -> Result<usize, CorpusError> {
        let mut count = 0;
        self.for_each(|_, query| {
            count += query.count()?;
            Ok(())
        })?;
        Ok(count)
    }

    /// Counts matching spans that touch any hit in their own document.
    pub fn count_spans(self, filter: impl Into<SpanFilter>) -> Result<usize, CorpusError> {
        let filter = filter.into();
        let mut count = 0;
        self.for_each(|_, query| {
            count += query.count_spans_matching(&filter)?;
            Ok(())
        })?;
        Ok(count)
    }

    /// Counts touching spans per distinct value across the selected documents.
    /// Each span contributes at most once per equal value, even if it touches
    /// several hits. Results are sorted by descending count, then value order.
    pub fn count_values(self, layer: &str, key: &str) -> Result<Vec<(Value, usize)>, CorpusError> {
        let mut counts = ValueCounts::default();
        self.for_each(|_, query| query.count_values_into(layer, key, &mut counts))?;
        Ok(counts.finish())
    }
}

/// A query result identified by its document and layer, together with the span data.
#[derive(Clone, Debug)]
pub struct CorpusSpan<'a> {
    /// ID of the document the span came from.
    pub document_id: &'a str,
    /// ID of the layer the span came from.
    pub layer: &'a str,
    /// The matching span, whose target is local to the document.
    pub span: Span,
}

/// An error from adding documents or running a corpus query.
#[derive(Debug)]
pub enum CorpusError {
    /// A requested document ID does not exist.
    UnknownDocument(String),
    /// A document with this ID already exists.
    DuplicateDocument(String),
    /// No corpus-owned or selected document-owned link set has this ID.
    UnknownLinkSet(String),
    /// A corpus-owned link set with this ID already exists.
    DuplicateLinkSet(String),
    /// No corpus-owned link has this reference.
    UnknownLink(LinkRef),
    /// A corpus-owned link with this reference already exists.
    DuplicateLinkId(LinkRef),
    /// A link with no `from` or no `to` endpoints.
    EmptyLink,
    /// A link endpoint's document or span does not exist.
    UnknownEndpoint(CorpusSpanRef),
    /// A link endpoint is in a source layer; links connect stored spans only.
    SourceEndpoint(CorpusSpanRef),
    /// Query traversal reached a corpus-owned link whose endpoint does not resolve.
    UnresolvedLink {
        /// The link being followed.
        link: LinkRef,
        /// The endpoint that does not resolve.
        endpoint: CorpusSpanRef,
    },
    /// A query failed inside this document.
    Query {
        /// ID of the document whose query failed.
        document: String,
        /// The underlying error.
        error: Error,
    },
}

impl fmt::Display for CorpusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownDocument(id) => write!(f, "unknown document: {id}"),
            Self::DuplicateDocument(id) => write!(f, "duplicate document ID: {id}"),
            Self::UnknownLinkSet(set) => write!(f, "unknown link set: {set}"),
            Self::DuplicateLinkSet(set) => write!(f, "duplicate link set: {set}"),
            Self::UnknownLink(link) => write!(f, "unknown link: {link:?}"),
            Self::DuplicateLinkId(link) => write!(f, "duplicate link ID: {link:?}"),
            Self::EmptyLink => f.write_str("link needs at least one endpoint on each side"),
            Self::UnknownEndpoint(span) => write!(f, "unknown link endpoint: {span:?}"),
            Self::SourceEndpoint(span) => {
                write!(f, "link endpoint is in a source layer: {span:?}")
            }
            Self::UnresolvedLink { link, endpoint } => {
                write!(f, "link {link:?} has a missing endpoint: {endpoint:?}")
            }
            Self::Query { document, error } => write!(f, "document {document}: {error}"),
        }
    }
}

impl core::error::Error for CorpusError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Query { error, .. } => Some(error),
            _ => None,
        }
    }
}

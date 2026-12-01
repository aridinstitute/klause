#![cfg_attr(not(feature = "std"), no_std)]

//! Klause stores and queries annotated text.
//!
//! A [`Document`] holds text and annotation layers. A [`Span`] is an annotation
//! that targets text ranges, another span, or a run of spans; a [`Selection`] is just a set of
//! text ranges. A [`Passage`] gives you the text and annotations for one range.
//! A [`Corpus`] runs the same query across multiple documents and aggregates
//! counts without mixing their byte offsets.
//!
//! The API examples use Genesis 3:15, often starting from the excerpt
//! “And I will put enmity”. In that excerpt, the byte range `15..21` is “enmity”.
//!
//! See the [README](https://github.com/aridinstitute/klause#readme) for an
//! overview and usage examples.

extern crate alloc;

mod corpus;

mod document;
mod layer;
mod link;
mod passage;
mod query;
mod selection;
mod source;

pub use corpus::{Corpus, CorpusError, CorpusQuery, CorpusSpan};
pub use document::{
    Document, Error, IntoDocument, IntoValues, Span, SpanId, SpanRef, Target, Value,
};
pub use layer::Layer;
pub use link::{
    CorpusSpanRef, Endpoint, IntoEndpoints, Link, LinkId, LinkRef, LinkSet, MissingEndpoint,
};
pub use passage::{Passage, PassageSpan};
pub use query::{Distance, Query};
pub use selection::{
    AnyOf, IntoSelection, Selection, SpanFilter, ValueMatcher, all_spans, any_of, span_id, spans_in,
};
pub use source::{SourceError, SpanSource};

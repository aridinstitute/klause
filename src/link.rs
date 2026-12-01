//! Grouped relationships between spans, such as translation alignments and
//! cross-references.
//!
//! A [`Link`] joins a nonempty set of `from` spans to a nonempty set of `to`
//! spans. Links never change a span's ranges, and spans hold no link data.
//! Documents own links whose endpoints are local [`SpanRef`]s; a corpus owns
//! links whose endpoints are document-qualified [`CorpusSpanRef`]s.

use alloc::{
    boxed::Box,
    collections::{BTreeMap, BTreeSet},
    string::String,
    sync::Arc,
    vec,
    vec::Vec,
};
use core::{cmp::Ordering, fmt, ops::Range};
#[cfg(not(feature = "std"))]
use spin::Once as CacheCell;
#[cfg(feature = "std")]
use std::sync::OnceLock as CacheCell;

use crate::corpus::{Corpus, CorpusError};
use crate::document::{Attributes, Document, Error, IntoValues, SpanId, SpanRef, Value};
use crate::layer::{IdRef, Ids, Rows};
use crate::selection::Selection;

/// Identifier of a link, unique within its link set. Links use the same
/// integer-or-string IDs as spans.
pub type LinkId = SpanId;

// A string span ID is packed into the endpoint key by flagging the document
// code, leaving integer IDs their full u64 range. Document codes stay below
// 2^31 because the intern table indexes them with u32.
const STRING_FLAG: u32 = 1 << 31;
const DOC_MASK: u32 = !STRING_FLAG;

/// An interned link endpoint. Ordered by masked document, layer, string flag,
/// then ID, so one document/layer group's keys are contiguous.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    doc: u32,
    layer: u32,
    id: u64,
}

impl Key {
    fn group(&self) -> (u32, u32) {
        (self.doc & DOC_MASK, self.layer)
    }

    fn span_id(self, tables: &Tables) -> IdRef<'_> {
        if self.doc & STRING_FLAG == 0 {
            IdRef::Int(self.id)
        } else {
            IdRef::Str(tables.strings.name(self.id as u32))
        }
    }

    fn ranges<'a>(self, tables: &Tables, doc: &'a Document) -> Option<&'a [Range<u32>]> {
        let layer = doc.layer(tables.layers.name(self.layer))?;
        Some(layer.ranges(layer.slot(self.span_id(tables))?))
    }
}

impl Ord for Key {
    fn cmp(&self, other: &Self) -> Ordering {
        (
            self.doc & DOC_MASK,
            self.layer,
            self.doc & STRING_FLAG,
            self.id,
        )
            .cmp(&(
                other.doc & DOC_MASK,
                other.layer,
                other.doc & STRING_FLAG,
                other.id,
            ))
    }
}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug, Default)]
struct InternTable {
    names: Vec<Arc<str>>,
    codes: BTreeMap<Arc<str>, u32>,
}

impl InternTable {
    fn intern(&mut self, name: &str) -> u32 {
        if let Some(&code) = self.codes.get(name) {
            return code;
        }
        let code = u32::try_from(self.names.len()).expect("intern table exceeds u32::MAX entries");
        let name = Arc::<str>::from(name);
        self.names.push(name.clone());
        self.codes.insert(name, code);
        code
    }

    fn code(&self, name: &str) -> Option<u32> {
        self.codes.get(name).copied()
    }

    fn name(&self, code: u32) -> &str {
        &self.names[code as usize]
    }
}

/// Intern tables for the document, layer, and string span IDs of a link set.
#[doc(hidden)]
#[derive(Clone, Debug, Default)]
pub struct Tables {
    docs: InternTable,
    layers: InternTable,
    strings: InternTable,
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for crate::SpanRef {}
    impl Sealed for super::CorpusSpanRef {}
}

/// A span reference that can be a link endpoint: [`SpanRef`] inside a document
/// or [`CorpusSpanRef`] inside a corpus.
pub trait Endpoint: sealed::Sealed + Clone + PartialEq + Eq + PartialOrd + Ord {
    #[doc(hidden)]
    fn intern(tables: &mut Tables, endpoint: &Self) -> Key;
    #[doc(hidden)]
    fn resolve(tables: &Tables, key: Key) -> Self;
    /// Builds a key without interning; `None` when the endpoint cannot exist.
    #[doc(hidden)]
    fn key(tables: &Tables, endpoint: &Self) -> Option<Key>;
}

fn pack_id(tables: &mut Tables, id: &SpanId) -> (u32, u64) {
    match id {
        SpanId::Int(id) => (0, *id),
        SpanId::Str(id) => (STRING_FLAG, u64::from(tables.strings.intern(id))),
    }
}

fn pack_id_ref(tables: &Tables, id: IdRef<'_>) -> Option<(u32, u64)> {
    match id {
        IdRef::Int(id) => Some((0, id)),
        IdRef::Str(id) => Some((STRING_FLAG, u64::from(tables.strings.code(id)?))),
    }
}

fn unpack_id(tables: &Tables, flag: u32, id: u64) -> SpanId {
    if flag == 0 {
        SpanId::Int(id)
    } else {
        SpanId::Str(tables.strings.name(id as u32).into())
    }
}

impl Endpoint for SpanRef {
    fn intern(tables: &mut Tables, endpoint: &Self) -> Key {
        let layer = tables.layers.intern(endpoint.layer());
        let (flag, id) = pack_id(tables, endpoint.id());
        Key {
            doc: flag,
            layer,
            id,
        }
    }

    fn resolve(tables: &Tables, key: Key) -> Self {
        Self::new(
            tables.layers.name(key.layer),
            unpack_id(tables, key.doc & STRING_FLAG, key.id),
        )
    }

    fn key(tables: &Tables, endpoint: &Self) -> Option<Key> {
        let layer = tables.layers.code(endpoint.layer())?;
        let (flag, id) = pack_id_ref(tables, endpoint.id().into())?;
        Some(Key {
            doc: flag,
            layer,
            id,
        })
    }
}

impl Endpoint for CorpusSpanRef {
    fn intern(tables: &mut Tables, endpoint: &Self) -> Key {
        let doc = tables.docs.intern(endpoint.document());
        let layer = tables.layers.intern(endpoint.local().layer());
        let (flag, id) = pack_id(tables, endpoint.local().id());
        Key {
            doc: doc | flag,
            layer,
            id,
        }
    }

    fn resolve(tables: &Tables, key: Key) -> Self {
        Self::new(
            tables.docs.name(key.doc & DOC_MASK),
            tables.layers.name(key.layer),
            unpack_id(tables, key.doc & STRING_FLAG, key.id),
        )
    }

    fn key(tables: &Tables, endpoint: &Self) -> Option<Key> {
        let doc = tables.docs.code(endpoint.document())?;
        let layer = tables.layers.code(endpoint.local().layer())?;
        let (flag, id) = pack_id_ref(tables, endpoint.local().id().into())?;
        Some(Key {
            doc: doc | flag,
            layer,
            id,
        })
    }
}

/// One or more endpoints for one side of a [`Link`].
pub trait IntoEndpoints<E: Endpoint> {
    /// Converts the input into endpoints in the order given.
    fn into_endpoints(self) -> Vec<E>;
}

impl IntoEndpoints<SpanRef> for SpanRef {
    fn into_endpoints(self) -> Vec<SpanRef> {
        vec![self]
    }
}

impl IntoEndpoints<CorpusSpanRef> for CorpusSpanRef {
    fn into_endpoints(self) -> Vec<CorpusSpanRef> {
        vec![self]
    }
}

impl<E: Endpoint, const N: usize> IntoEndpoints<E> for [E; N] {
    fn into_endpoints(self) -> Vec<E> {
        Vec::from(self)
    }
}

impl<E: Endpoint> IntoEndpoints<E> for Vec<E> {
    fn into_endpoints(self) -> Vec<E> {
        self
    }
}

/// A reference to a span in a specific corpus document.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CorpusSpanRef {
    document: String,
    span: SpanRef,
}

impl CorpusSpanRef {
    /// Creates a reference from a document ID, layer ID, and span ID.
    pub fn new(
        document: impl Into<String>,
        layer: impl Into<String>,
        id: impl Into<SpanId>,
    ) -> Self {
        Self {
            document: document.into(),
            span: SpanRef::new(layer, id),
        }
    }

    /// Qualifies a document-local reference with its document ID.
    pub fn from_ref(document: impl Into<String>, span: SpanRef) -> Self {
        Self {
            document: document.into(),
            span,
        }
    }

    /// Returns the document ID.
    pub fn document(&self) -> &str {
        &self.document
    }

    /// Returns the reference within the document.
    pub fn local(&self) -> &SpanRef {
        &self.span
    }
}

fn dedupe<E: Endpoint>(endpoints: Vec<E>) -> Vec<E> {
    let mut seen = BTreeSet::new();
    endpoints
        .into_iter()
        .filter(|endpoint| seen.insert(endpoint.clone()))
        .collect()
}

/// A grouped relationship from one set of spans to another.
///
/// Repeated endpoints on one side are kept once, in first-seen order. A link
/// without an ID gets one when it is added, like a span.
#[derive(Clone, Debug)]
pub struct Link<E: Endpoint> {
    id: Option<LinkId>,
    from: Vec<E>,
    to: Vec<E>,
    attrs: Attributes,
}

impl<E: Endpoint> Link<E> {
    /// Creates a link from one or more spans to one or more spans.
    pub fn new(from: impl IntoEndpoints<E>, to: impl IntoEndpoints<E>) -> Self {
        Self {
            id: None,
            from: dedupe(from.into_endpoints()),
            to: dedupe(to.into_endpoints()),
            attrs: Attributes::default(),
        }
    }

    /// Sets this link's ID.
    pub fn with_id(mut self, id: impl Into<LinkId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Appends values to an attribute.
    pub fn with_attr(mut self, key: impl Into<String>, values: impl IntoValues) -> Self {
        self.attrs.append(key.into(), values);
        self
    }

    /// Replaces every value of an attribute.
    pub fn set_attr(mut self, key: impl Into<String>, values: impl IntoValues) -> Self {
        self.attrs.set(key.into(), values);
        self
    }

    /// Removes every value of an attribute.
    pub fn remove_attr(mut self, key: &str) -> Self {
        self.attrs.remove(key);
        self
    }

    /// Returns the link's ID, if it has one.
    pub fn id(&self) -> Option<&LinkId> {
        self.id.as_ref()
    }

    /// Returns the origin endpoints.
    pub fn from(&self) -> &[E] {
        &self.from
    }

    /// Returns the destination endpoints.
    pub fn to(&self) -> &[E] {
        &self.to
    }

    /// Returns the first value of an attribute.
    pub fn attr(&self, key: &str) -> Option<&Value> {
        self.attrs.values(key).next()
    }

    /// Returns every value of an attribute, in the order added.
    pub fn values(&self, key: &str) -> impl Iterator<Item = &Value> {
        self.attrs.values(key)
    }

    /// Returns `(key, value)` pairs, keys in the order first added.
    pub fn attrs(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.attrs.iter()
    }
}

/// The address of a link: its set ID and link ID. The owner (a document or a
/// corpus) is implied by where it is used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkRef {
    set: String,
    id: LinkId,
}

impl LinkRef {
    /// Creates a reference from a link set ID and a link ID.
    pub fn new(set: impl Into<String>, id: impl Into<LinkId>) -> Self {
        Self {
            set: set.into(),
            id: id.into(),
        }
    }

    /// Returns the link set ID.
    pub fn set(&self) -> &str {
        &self.set
    }

    /// Returns the link ID.
    pub fn id(&self) -> &LinkId {
        &self.id
    }
}

#[derive(Clone, Debug)]
struct Row {
    attrs: Option<Box<Attributes>>,
}

/// Sorted endpoint keys with the link slot and side (0 = `from`, 1 = `to`) of
/// each. Built lazily and invalidated by any edit.
#[derive(Clone, Debug, Default)]
struct EndpointIndex {
    keys: Vec<Key>,
    refs: Vec<u32>,
}

impl EndpointIndex {
    fn build<E: Endpoint>(set: &LinkSet<E>) -> Self {
        let len: usize = set.side_groups.iter().flat_map(BTreeMap::values).sum();
        let mut keys = Vec::with_capacity(len);
        let mut refs = Vec::with_capacity(len);
        for slot in set.live_slots() {
            let base = (slot as u32) << 1;
            refs.extend(core::iter::repeat_n(base, set.from.get(slot).len()));
            keys.extend_from_slice(set.from.get(slot));
            refs.extend(core::iter::repeat_n(base | 1, set.to.get(slot).len()));
            keys.extend_from_slice(set.to.get(slot));
        }
        let end = u32::try_from(len).expect("link index exceeds u32::MAX endpoints");
        let mut order: Vec<u32> = (0..end).collect();
        // Include the input offset for ties without allocating stable-sort scratch.
        order.sort_unstable_by_key(|&i| (keys[i as usize], i));
        Self {
            keys: order.iter().map(|&i| keys[i as usize]).collect(),
            refs: order.iter().map(|&i| refs[i as usize]).collect(),
        }
    }

    /// Every link slot with this key as an endpoint on the given side.
    fn probe(&self, key: Key, side: usize, out: &mut Vec<u32>) {
        let start = self.keys.partition_point(|&k| k < key);
        for i in start..self.keys.len() {
            if self.keys[i] != key {
                break;
            }
            let entry = self.refs[i];
            if (entry & 1) as usize == side {
                out.push(entry >> 1);
            }
        }
    }

    /// Every link slot with any endpoint of this document/layer group on the
    /// given side. Group keys are contiguous because of `Key`'s ordering.
    fn probe_group(
        &self,
        group: (u32, u32),
        side: usize,
        out: &mut Vec<u32>,
        mut exists: impl FnMut(Key) -> bool,
    ) {
        let start = self.keys.partition_point(|&k| k.group() < group);
        for i in start..self.keys.len() {
            if self.keys[i].group() != group {
                break;
            }
            let entry = self.refs[i];
            if (entry & 1) as usize == side && exists(self.keys[i]) {
                out.push(entry >> 1);
            }
        }
    }
}

// Borrowed public reads need stable addresses. The same lazily allocated
// radix tree the layer span cache uses, generic over the cached value.
struct Cache<T>(CacheCell<CacheNode<T>>);

enum CacheNode<T> {
    Branch(Box<[CacheCell<CacheNode<T>>; 16]>),
    Leaf(Box<[CacheCell<T>; 16]>),
}

fn get_or_init<T>(cell: &CacheCell<T>, build: impl FnOnce() -> T) -> &T {
    #[cfg(feature = "std")]
    {
        cell.get_or_init(build)
    }
    #[cfg(not(feature = "std"))]
    {
        cell.call_once(build)
    }
}

impl<T> Default for Cache<T> {
    fn default() -> Self {
        Self(CacheCell::new())
    }
}

impl<T> Cache<T> {
    fn get_or_init(&self, slot: usize, build: impl FnOnce() -> T) -> &T {
        let mut node = &self.0;
        for shift in (1..8).rev() {
            let CacheNode::Branch(children) = get_or_init(node, || {
                CacheNode::Branch(Box::new(core::array::from_fn(|_| CacheCell::new())))
            }) else {
                unreachable!()
            };
            node = &children[(slot >> (shift * 4)) & 15];
        }
        let CacheNode::Leaf(values) = get_or_init(node, || {
            CacheNode::Leaf(Box::new(core::array::from_fn(|_| CacheCell::new())))
        }) else {
            unreachable!()
        };
        get_or_init(&values[slot & 15], build)
    }

    fn remove(&mut self, slot: usize) {
        fn remove<T>(node: &mut CacheCell<CacheNode<T>>, slot: usize, shift: usize) {
            let empty = match node.get_mut() {
                Some(CacheNode::Branch(children)) => {
                    remove(&mut children[(slot >> shift) & 15], slot, shift - 4);
                    children.iter().all(|child| child.get().is_none())
                }
                Some(CacheNode::Leaf(values)) => {
                    values[slot & 15] = CacheCell::new();
                    values.iter().all(|value| value.get().is_none())
                }
                None => false,
            };
            if empty {
                *node = CacheCell::new();
            }
        }
        remove(&mut self.0, slot, 28);
    }
}

/// A named group of links with indexes from both sides.
pub struct LinkSet<E: Endpoint> {
    id: String,
    ids: Ids,
    next_id: Option<u64>,
    rows: Vec<Row>,
    from: Rows<Key>,
    to: Rows<Key>,
    slot_count: usize,
    free: Vec<u32>,
    // Number of links touching each document/layer group, per side.
    side_groups: [BTreeMap<(u32, u32), usize>; 2],
    tables: Tables,
    index: CacheCell<EndpointIndex>,
    borrowed: Cache<Link<E>>,
}

impl<E: Endpoint> Clone for LinkSet<E> {
    fn clone(&self) -> Self {
        Self {
            id: self.id.clone(),
            ids: self.ids.clone(),
            next_id: self.next_id,
            rows: self.rows.clone(),
            from: self.from.clone(),
            to: self.to.clone(),
            slot_count: self.slot_count,
            free: self.free.clone(),
            side_groups: self.side_groups.clone(),
            tables: self.tables.clone(),
            index: CacheCell::new(),
            borrowed: Cache::default(),
        }
    }
}

impl<E: Endpoint> fmt::Debug for LinkSet<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LinkSet")
            .field("id", &self.id)
            .field("links", &self.len())
            .finish()
    }
}

impl<E: Endpoint> LinkSet<E> {
    pub(crate) fn new(id: String) -> Self {
        assert!(!id.is_empty(), "link set ID must not be empty");
        Self {
            id,
            ids: Ids::default(),
            next_id: Some(1),
            rows: Vec::new(),
            from: Rows::default(),
            to: Rows::default(),
            slot_count: 0,
            free: Vec::new(),
            side_groups: [BTreeMap::new(), BTreeMap::new()],
            tables: Tables::default(),
            index: CacheCell::new(),
            borrowed: Cache::default(),
        }
    }

    /// Returns the set ID.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns the number of links.
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// Returns whether the set has no links.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the link with this ID.
    pub fn link(&self, id: &LinkId) -> Option<&Link<E>> {
        self.slot_of(id).map(|slot| self.borrowed_link(slot))
    }

    /// Iterates over the links in this set.
    pub fn links(&self) -> impl Iterator<Item = &Link<E>> {
        self.live_slots().map(|slot| self.borrowed_link(slot))
    }

    /// Links with this span among their `from` endpoints.
    /// Uses the endpoint index; it does not scan the set.
    pub fn links_from(&self, endpoint: &E) -> impl Iterator<Item = &Link<E>> {
        self.links_for(endpoint, 0)
    }

    /// Links with this span among their `to` endpoints.
    pub fn links_to(&self, endpoint: &E) -> impl Iterator<Item = &Link<E>> {
        self.links_for(endpoint, 1)
    }

    fn links_for(&self, endpoint: &E, side: usize) -> impl Iterator<Item = &Link<E>> {
        let mut slots = Vec::new();
        if let Some(key) = E::key(&self.tables, endpoint) {
            let index = self.index();
            index.probe(key, side, &mut slots);
        }
        slots
            .into_iter()
            .map(|slot| self.borrowed_link(slot as usize))
    }

    pub(crate) fn slot_of(&self, id: &LinkId) -> Option<usize> {
        self.ids.slot(id.into())
    }

    pub(crate) fn live_slots(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.slot_count).filter(|slot| !self.free.contains(&(*slot as u32)))
    }

    fn borrowed_link(&self, slot: usize) -> &Link<E> {
        self.borrowed.get_or_init(slot, || self.materialize(slot))
    }

    fn materialize(&self, slot: usize) -> Link<E> {
        Link {
            id: Some(self.ids.id(slot).into()),
            from: self
                .from
                .get(slot)
                .iter()
                .map(|&key| E::resolve(&self.tables, key))
                .collect(),
            to: self
                .to
                .get(slot)
                .iter()
                .map(|&key| E::resolve(&self.tables, key))
                .collect(),
            attrs: self.rows[slot]
                .attrs
                .as_deref()
                .cloned()
                .unwrap_or_default(),
        }
    }

    fn index(&self) -> &EndpointIndex {
        get_or_init(&self.index, || EndpointIndex::build(self))
    }

    fn bump(&mut self, keys: &[Key], side: usize, add: bool) {
        for key in keys {
            let group = key.group();
            let count = self.side_groups[side].entry(group).or_insert(0);
            if add {
                *count += 1;
            } else {
                *count -= 1;
                if *count == 0 {
                    self.side_groups[side].remove(&group);
                }
            }
        }
    }

    /// Inserts a validated link, returning its ID or the duplicate ID.
    pub(crate) fn insert(&mut self, link: Link<E>) -> Result<LinkId, LinkId> {
        let id = match link.id {
            Some(id) => {
                if self.slot_of(&id).is_some() {
                    return Err(id);
                }
                id
            }
            None => SpanId::Int(self.next_id.expect("automatic link ID exceeds u64::MAX")),
        };
        if let SpanId::Int(value) = id
            && self.next_id.is_some_and(|next| value >= next)
        {
            self.next_id = value.checked_add(1);
        }
        let from: Vec<Key> = link
            .from
            .iter()
            .map(|endpoint| E::intern(&mut self.tables, endpoint))
            .collect();
        let to: Vec<Key> = link
            .to
            .iter()
            .map(|endpoint| E::intern(&mut self.tables, endpoint))
            .collect();
        let slot = self
            .free
            .pop()
            .map_or(self.slot_count, |slot| slot as usize);
        self.bump(&from, 0, true);
        self.bump(&to, 1, true);
        self.from.set(slot, from.into_iter());
        self.to.set(slot, to.into_iter());
        let attrs = if link.attrs.is_empty() {
            None
        } else {
            Some(Box::new(link.attrs))
        };
        if slot == self.rows.len() {
            self.rows.push(Row { attrs });
        } else {
            self.rows[slot] = Row { attrs };
        }
        if slot == self.slot_count {
            self.slot_count += 1;
        }
        self.ids.insert(id.clone(), slot);
        self.index = CacheCell::new();
        Ok(id)
    }

    /// Replaces a link's endpoints and attributes, keeping its ID.
    pub(crate) fn replace(&mut self, slot: usize, link: Link<E>) {
        let old_from = self.from.get(slot).to_vec();
        let old_to = self.to.get(slot).to_vec();
        self.bump(&old_from, 0, false);
        self.bump(&old_to, 1, false);
        let from: Vec<Key> = link
            .from
            .iter()
            .map(|endpoint| E::intern(&mut self.tables, endpoint))
            .collect();
        let to: Vec<Key> = link
            .to
            .iter()
            .map(|endpoint| E::intern(&mut self.tables, endpoint))
            .collect();
        self.bump(&from, 0, true);
        self.bump(&to, 1, true);
        self.borrowed.remove(slot);
        self.from.set(slot, from.into_iter());
        self.to.set(slot, to.into_iter());
        self.rows[slot].attrs = if link.attrs.is_empty() {
            None
        } else {
            Some(Box::new(link.attrs))
        };
        self.index = CacheCell::new();
    }

    pub(crate) fn remove(&mut self, slot: usize) {
        let from = self.from.get(slot).to_vec();
        let to = self.to.get(slot).to_vec();
        self.bump(&from, 0, false);
        self.bump(&to, 1, false);
        self.borrowed.remove(slot);
        self.ids.remove(slot, &mut self.next_id);
        self.rows[slot].attrs = None;
        self.free.push(slot as u32);
        self.index = CacheCell::new();
    }

    /// Every endpoint that `absent` reports as missing, in link order.
    pub(crate) fn missing(&self, mut absent: impl FnMut(&E) -> bool) -> Vec<MissingEndpoint<E>> {
        let mut missing = Vec::new();
        for slot in self.live_slots() {
            let link = || LinkRef::new(self.id.clone(), SpanId::from(self.ids.id(slot)));
            for keys in [self.from.get(slot), self.to.get(slot)] {
                for &key in keys {
                    let endpoint = E::resolve(&self.tables, key);
                    if absent(&endpoint) {
                        missing.push(MissingEndpoint {
                            link: link(),
                            endpoint,
                        });
                    }
                }
            }
        }
        missing
    }

    fn destinations<E2>(
        &self,
        mut slots: Vec<u32>,
        side: usize,
        mut resolve: impl FnMut(Key, bool) -> Option<()>,
        mut error: impl FnMut(LinkRef, E) -> E2,
    ) -> Result<(), E2> {
        slots.sort_unstable();
        slots.dedup();
        for slot in slots {
            let slot = slot as usize;
            let sides = [self.from.get(slot), self.to.get(slot)];
            for (keys, emit) in [(sides[side], false), (sides[1 - side], true)] {
                for &key in keys {
                    if resolve(key, emit).is_none() {
                        return Err(error(
                            LinkRef::new(self.id.clone(), SpanId::from(self.ids.id(slot))),
                            E::resolve(&self.tables, key),
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn key_of(&self, doc: u32, layer: u32, id: IdRef<'_>) -> Option<Key> {
        let (flag, id) = pack_id_ref(&self.tables, id)?;
        Some(Key {
            doc: doc | flag,
            layer,
            id,
        })
    }
}

impl LinkSet<SpanRef> {
    /// Links whose origin endpoints touch `hits`, followed to their
    /// destination ranges within this document.
    pub(crate) fn follow(
        &self,
        doc: &Document,
        hits: &Selection,
        back: bool,
    ) -> Result<Selection, Error> {
        let side = usize::from(back);
        let mut slots = Vec::new();
        {
            let index = self.index();
            let full = hits.ranges() == core::slice::from_ref(&doc.text_range());
            for &(_, layer_code) in self.side_groups[side].keys() {
                let Some(layer) = doc.layer(self.tables.layers.name(layer_code)) else {
                    continue;
                };
                if full {
                    index.probe_group((0, layer_code), side, &mut slots, |key| {
                        layer
                            .slot(key.span_id(&self.tables))
                            .is_some_and(|slot| !layer.ranges(slot).is_empty())
                    });
                } else {
                    for range in hits.ranges() {
                        for slot in layer.position_slots(range, false) {
                            if let Some(key) = self.key_of(0, layer_code, layer.id_at(slot)) {
                                index.probe(key, side, &mut slots);
                            }
                        }
                    }
                }
            }
        }
        let mut ranges = Vec::new();
        self.destinations(
            slots,
            side,
            |key, emit| {
                let endpoint_ranges = key.ranges(&self.tables, doc)?;
                if emit {
                    ranges.extend_from_slice(endpoint_ranges);
                }
                Some(())
            },
            |link, endpoint| Error::UnresolvedLink { link, endpoint },
        )?;
        Ok(Selection::from_ranges(ranges))
    }
}

impl LinkSet<CorpusSpanRef> {
    /// Links whose origin endpoints touch `hits` in `origin`, followed to
    /// destination ranges in any document of the corpus.
    pub(crate) fn follow_corpus<'a>(
        &self,
        corpus: &'a Corpus,
        origin: &Document,
        hits: &Selection,
        back: bool,
        mut extend: impl FnMut(&'a str, &[Range<u32>]),
    ) -> Result<(), CorpusError> {
        let side = usize::from(back);
        let Some(doc_code) = self.tables.docs.code(origin.id()) else {
            return Ok(());
        };
        let mut slots = Vec::new();
        {
            let index = self.index();
            let full = hits.ranges() == core::slice::from_ref(&origin.text_range());
            for (&(_, layer_code), _) in
                self.side_groups[side].range((doc_code, 0)..=(doc_code, u32::MAX))
            {
                let Some(layer) = origin.layer(self.tables.layers.name(layer_code)) else {
                    continue;
                };
                if full {
                    index.probe_group((doc_code, layer_code), side, &mut slots, |key| {
                        layer
                            .slot(key.span_id(&self.tables))
                            .is_some_and(|slot| !layer.ranges(slot).is_empty())
                    });
                } else {
                    for range in hits.ranges() {
                        for slot in layer.position_slots(range, false) {
                            if let Some(key) = self.key_of(doc_code, layer_code, layer.id_at(slot))
                            {
                                index.probe(key, side, &mut slots);
                            }
                        }
                    }
                }
            }
        }
        self.destinations(
            slots,
            side,
            |key, emit| {
                let doc = corpus.document(self.tables.docs.name(key.doc & DOC_MASK))?;
                let ranges = key.ranges(&self.tables, doc)?;
                if emit {
                    extend(doc.id(), ranges);
                }
                Some(())
            },
            |link, endpoint| CorpusError::UnresolvedLink { link, endpoint },
        )
    }
}

/// A link endpoint that does not currently resolve to a stored span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingEndpoint<E: Endpoint> {
    /// The link that holds the endpoint.
    pub link: LinkRef,
    /// The endpoint that does not resolve.
    pub endpoint: E,
}

impl Document {
    /// Adds an empty link set. Panics if the ID is taken; use
    /// [`Document::add_link_set`] for a recoverable error.
    pub fn with_link_set(mut self, id: impl Into<String>) -> Self {
        self.add_link_set(id).expect("link set IDs must be unique");
        self
    }

    /// Adds an empty link set, failing with [`Error::DuplicateLinkSet`] if the ID is taken.
    pub fn add_link_set(&mut self, id: impl Into<String>) -> Result<(), Error> {
        let id = id.into();
        if self.link_sets.iter().any(|set| set.id() == id) {
            return Err(Error::DuplicateLinkSet(id));
        }
        self.link_sets.push(LinkSet::new(id));
        Ok(())
    }

    /// Borrows the link set with this ID.
    pub fn link_set(&self, id: &str) -> Option<&LinkSet<SpanRef>> {
        self.link_sets.iter().find(|set| set.id() == id)
    }

    /// Iterates over link sets in the order they were added.
    pub fn link_sets(&self) -> impl Iterator<Item = &LinkSet<SpanRef>> {
        self.link_sets.iter()
    }

    fn validate_endpoints(&self, link: &Link<SpanRef>) -> Result<(), Error> {
        if link.from().is_empty() || link.to().is_empty() {
            return Err(Error::EmptyLink);
        }
        for endpoint in link.from().iter().chain(link.to()) {
            let layer = self
                .layer(endpoint.layer())
                .ok_or_else(|| Error::UnknownSpan(endpoint.clone()))?;
            if layer.is_source() {
                return Err(Error::SourceEndpoint(endpoint.clone()));
            }
            if layer.slot(endpoint.id().into()).is_none() {
                return Err(Error::UnknownSpan(endpoint.clone()));
            }
        }
        Ok(())
    }

    /// Adds a link between stored spans of this document.
    ///
    /// Fails without changes on an unknown set, an empty side, a missing
    /// endpoint, a source-layer endpoint, or a duplicate ID.
    pub fn add_link(&mut self, set: &str, link: Link<SpanRef>) -> Result<LinkRef, Error> {
        let index = self
            .link_sets
            .iter()
            .position(|stored| stored.id() == set)
            .ok_or_else(|| Error::UnknownLinkSet(set.into()))?;
        self.validate_endpoints(&link)?;
        let link_set = &mut self.link_sets[index];
        let id = link_set
            .insert(link)
            .map_err(|duplicate| Error::DuplicateLinkId(LinkRef::new(set, duplicate)))?;
        Ok(LinkRef::new(set, id))
    }

    /// Replaces a link's endpoints and attributes, keeping its ID.
    pub fn replace_link(&mut self, reference: &LinkRef, link: Link<SpanRef>) -> Result<(), Error> {
        let index = self
            .link_sets
            .iter()
            .position(|stored| stored.id() == reference.set())
            .ok_or_else(|| Error::UnknownLinkSet(reference.set().into()))?;
        let slot = self.link_sets[index]
            .slot_of(reference.id())
            .ok_or_else(|| Error::UnknownLink(reference.clone()))?;
        self.validate_endpoints(&link)?;
        self.link_sets[index].replace(slot, link);
        Ok(())
    }

    /// Removes a link. Its endpoint spans are not changed.
    pub fn remove_link(&mut self, reference: &LinkRef) -> Result<(), Error> {
        let index = self
            .link_sets
            .iter()
            .position(|stored| stored.id() == reference.set())
            .ok_or_else(|| Error::UnknownLinkSet(reference.set().into()))?;
        let slot = self.link_sets[index]
            .slot_of(reference.id())
            .ok_or_else(|| Error::UnknownLink(reference.clone()))?;
        self.link_sets[index].remove(slot);
        Ok(())
    }

    /// Borrows the link at this reference.
    pub fn link(&self, reference: &LinkRef) -> Option<&Link<SpanRef>> {
        self.link_set(reference.set())?.link(reference.id())
    }

    /// Reports link endpoints whose spans no longer exist, by set, then link order.
    pub fn missing_endpoints(&self) -> Vec<MissingEndpoint<SpanRef>> {
        let mut missing = Vec::new();
        for set in &self.link_sets {
            missing.extend(set.missing(|endpoint| {
                self.span_location_by_id(endpoint.layer(), endpoint.id().into())
                    .is_none()
            }));
        }
        missing
    }

    /// Follows one hop of links in `set` from `hits`, as a query step.
    pub(crate) fn follow_links(
        &self,
        hits: &Selection,
        set: &str,
        back: bool,
    ) -> Result<Selection, Error> {
        let link_set = self
            .link_set(set)
            .ok_or_else(|| Error::UnknownLinkSet(set.into()))?;
        link_set.follow(self, hits, back)
    }
}

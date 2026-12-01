# Changelog

All notable changes to Klause are documented in this file.

## [0.3.0] - 2026-12-01

### Added
- **Overlay layers**: Added `Layer::overlay`, `Layer::is_overlay`, `Layer::with_replacement`, `Layer::with_span`, `Span::with_replacement`, `Span::replacement`, and `Document::replace_text` to apply text edits (replacements, insertions, deletions) and recalculate all span offsets and `Target::Span` / `Target::Between` cascades in-memory.
- **Explicit query highlights**: Added `Query::highlight()`, `CorpusQuery::highlight()`, and `Passage::hits()` to capture passage-local hit byte ranges.
- **Partial documents**: Added `Document::partial(id, starting_offset)`, `Document::with_starting_offset`, `Document::starting_offset`, and `Document::end_offset` for documents starting at a non-zero byte offset.
- **Span links & corpus links**: Added `Link`, `LinkId`, `LinkRef`, `LinkSet`, `Endpoint`, `IntoEndpoints`, `MissingEndpoint`, `CorpusSpanRef`, and link traversal in `Query` and `CorpusQuery` (`follow_links`, `follow_links_back`).
- **Corpus visitors**: Added streaming span and passage visitor methods on `Corpus` and `CorpusQuery`.

## [0.2.0] - 2026-11-23

### Added
- **`Between` span targets**: Added `Span::between` (`Target::Between`) for spans spanning between two endpoints in the same layer in text order.
- **Frozen shared layers**: Added `Document::freeze_layers`, `Document::freeze_layer`, and `Layer::is_frozen` for copy-on-write layer sharing across document snapshots.

### Changed
- **Compact columnar layer storage**: Stored layer spans in compact flat columns (`Ids`, `Rows`, `Targets`, `AttributeColumns`) with lazy attribute and position indexes.
- **Streaming edit cascades**: Streamed single-target `replace_span` and `remove_span` cascades when no `Between` targets are present.

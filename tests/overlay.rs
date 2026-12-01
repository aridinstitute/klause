use klause::{Document, Error, Layer, Span, SpanId, Target};

#[test]
fn overlay_swaps_text_and_recalculates_later_spans() {
    let mut doc = Document::new("doc").with_layer("italics");
    doc.push("I love my dog so much!").unwrap();
    let so = doc
        .add_span("italics", Span::from(14..16).with_id("so"))
        .unwrap();

    doc.add_layer(Layer::overlay("edits").with_replacement(10..13, "kitten"))
        .unwrap();

    assert_eq!(doc.text(), "I love my kitten so much!");
    assert_eq!(doc.ranges(&so).unwrap(), &[17..19]);
    assert_eq!(doc.slice(17..19), "so");

    let span = doc.span(&so).unwrap();
    assert!(matches!(span.target(), Target::Text(ranges) if ranges == &[17..19]));

    let passage = doc
        .get_passage(doc.starting_offset()..doc.end_offset())
        .unwrap();
    assert_eq!(passage.text(), "I love my kitten so much!");
    let italic_spans: Vec<_> = passage.spans_in("italics").collect();
    assert_eq!(italic_spans.len(), 1);
    assert_eq!(italic_spans[0].text(), ["so"]);
    assert_eq!(italic_spans[0].local(), &[17..19]);

    let edit_spans: Vec<_> = passage.spans_in("edits").collect();
    assert_eq!(edit_spans.len(), 1);
    assert_eq!(edit_spans[0].text(), ["kitten"]);
    assert_eq!(edit_spans[0].replacement(), Some("kitten"));
}

#[test]
fn incremental_replace_text_and_multiple_overlay_layers_compose() {
    let mut doc = Document::new("doc")
        .with_layer("words")
        .with_layer(Layer::overlay("edits1"))
        .with_layer(Layer::overlay("edits2"));
    doc.push("I love my dog so much!").unwrap();

    let dog = doc.add_span("words", Span::from(10..13)).unwrap();
    let so = doc.add_span("words", Span::from(14..16)).unwrap();
    let much = doc.add_span("words", Span::from(17..21)).unwrap();

    // Swap "dog" (10..13) for "kitten" (10..16, +3 bytes)
    let edit1 = doc.replace_text("edits1", 10..13, "kitten").unwrap();
    assert_eq!(doc.text(), "I love my kitten so much!");
    assert_eq!(doc.ranges(&dog).unwrap(), &[10..16]);
    assert_eq!(doc.ranges(&so).unwrap(), &[17..19]);
    assert_eq!(doc.ranges(&much).unwrap(), &[20..24]);
    assert_eq!(doc.ranges(&edit1).unwrap(), &[10..16]);

    // Now delete "so " (17..20, -3 bytes) in a second overlay layer
    doc.replace_text("edits2", 17..20, "").unwrap();
    assert_eq!(doc.text(), "I love my kitten much!");
    assert_eq!(doc.ranges(&dog).unwrap(), &[10..16]);
    assert!(doc.ranges(&so).unwrap().is_empty());
    assert_eq!(doc.ranges(&much).unwrap(), &[17..21]);
    // Earlier overlay layer's span is still at 10..16
    assert_eq!(doc.ranges(&edit1).unwrap(), &[10..16]);
}

#[test]
fn batch_overlay_layer_handles_multiple_edits_in_original_coordinates() {
    let mut doc = Document::new("doc").with_layer("words");
    doc.push("I love my dog so much!").unwrap();
    let whole = doc.add_span("words", Span::from(0..22)).unwrap();
    let so = doc.add_span("words", Span::from(14..16)).unwrap();
    let bang = doc.add_span("words", Span::from(21..22)).unwrap();

    // Both ranges are in original document coordinates (0..22)
    let edits = Layer::overlay("edits")
        .with_replacement(17..21, "a lot")
        .with_replacement(10..13, "kitten");
    doc.add_layer(edits).unwrap();

    assert_eq!(doc.text(), "I love my kitten so a lot!");
    assert_eq!(doc.ranges(&whole).unwrap(), &[0..26]);
    assert_eq!(doc.ranges(&so).unwrap(), &[17..19]);
    assert_eq!(doc.ranges(&bang).unwrap(), &[25..26]);
    assert_eq!(doc.slice(17..19), "so");
    assert_eq!(doc.slice(25..26), "!");
}

#[test]
fn overlay_insertion_at_boundary_shifts_following_span_not_preceding() {
    let mut doc = Document::new("doc").with_layer("words");
    doc.push("I love my dog so much!").unwrap();
    let prefix = doc.add_span("words", Span::from(0..14)).unwrap();
    let so = doc.add_span("words", Span::from(14..16)).unwrap();

    doc.add_layer(Layer::overlay("edits").with_replacement(14..14, "very "))
        .unwrap();

    assert_eq!(doc.text(), "I love my dog very so much!");
    assert_eq!(doc.ranges(&prefix).unwrap(), &[0..14]);
    assert_eq!(doc.ranges(&so).unwrap(), &[19..21]);
    assert_eq!(doc.slice(19..21), "so");
}

#[test]
fn overlay_cascades_to_span_and_between_targets_and_frozen_snapshots() {
    let mut doc = Document::new("doc")
        .with_layer("words")
        .with_layer("phrases")
        .with_layer("notes");
    doc.push("I love my dog so much!").unwrap();
    let dog = doc.add_span("words", Span::from(10..13)).unwrap();
    let so = doc.add_span("words", Span::from(14..16)).unwrap();
    let phrase = doc
        .add_span("phrases", Span::between(dog.clone(), so.clone()))
        .unwrap();
    let note = doc
        .add_span("notes", Span::on_ref(&phrase).with_attr("kind", "idiom"))
        .unwrap();

    let frozen = doc.freeze_layers();
    let mut overlaid = frozen.clone();
    overlaid
        .add_layer(
            Layer::overlay("edits").with_span(
                Span::from(10..13)
                    .with_replacement("kitten")
                    .with_id(SpanId::from("swap"))
                    .with_attr("author", "editor"),
            ),
        )
        .unwrap();

    // Original frozen snapshot is untouched
    assert_eq!(frozen.text(), "I love my dog so much!");
    assert_eq!(frozen.ranges(&so).unwrap(), &[14..16]);
    assert_eq!(frozen.ranges(&phrase).unwrap(), &[10..16]);
    assert_eq!(frozen.ranges(&note).unwrap(), &[10..16]);

    // Overlaid snapshot has recalculated text, frozen layers, and dependent cascades
    assert_eq!(overlaid.text(), "I love my kitten so much!");
    assert!(overlaid.layer("words").unwrap().is_frozen());
    assert_eq!(overlaid.ranges(&dog).unwrap(), &[10..16]);
    assert_eq!(overlaid.ranges(&so).unwrap(), &[17..19]);
    assert_eq!(overlaid.ranges(&phrase).unwrap(), &[10..19]);
    assert_eq!(overlaid.ranges(&note).unwrap(), &[10..19]);

    // Querying the overlaid document uses the updated text and positions
    let hits = overlaid
        .find()
        .in_layer("words")
        .with_text("kitten")
        .get_passages()
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].text(), "kitten");
}

#[test]
fn overlay_works_with_partial_documents_and_multibyte_utf8() {
    let mut doc = Document::partial("part", 100).with_layer("words");
    let full = doc.push("café dog naïve").unwrap();
    assert_eq!(full, 100..116);
    let naive = doc.add_span("words", Span::from(110..116)).unwrap();
    assert_eq!(doc.slice(110..116), "naïve");

    // "dog" is at 106..109 (since "café " is 6 bytes: c a f \xc3 \xa9 ' ')
    doc.add_layer(Layer::overlay("edits").with_replacement(106..109, "cat—"))
        .unwrap();

    assert_eq!(doc.text(), "café cat— naïve");
    // "cat—" is 6 bytes ('c','a','t','—' where '—' is 3 bytes), delta = +3
    assert_eq!(doc.ranges(&naive).unwrap(), &[113..119]);
    assert_eq!(doc.slice(113..119), "naïve");
}

#[test]
fn overlay_partial_overlap_and_disjoint_multi_range_merging() {
    let mut doc = Document::new("doc").with_layer("spans");
    doc.push("I love my dog so much!").unwrap();

    let left_overlap = doc.add_span("spans", Span::from(7..12)).unwrap(); // "my do"
    let right_overlap = doc.add_span("spans", Span::from(11..16)).unwrap(); // "og so"
    let split = doc
        .add_span("spans", Span::from([7..10, 13..16]))
        .unwrap(); // "my " + " so"

    // Delete "dog" (10..13 -> "")
    doc.add_layer(Layer::overlay("edits").with_replacement(10..13, ""))
        .unwrap();

    assert_eq!(doc.text(), "I love my  so much!");
    assert_eq!(doc.ranges(&left_overlap).unwrap(), &[7..10]); // "my "
    assert_eq!(doc.ranges(&right_overlap).unwrap(), &[10..13]); // " so"
    // Adjacent ranges [7..10, 10..13] merge into 7..13
    assert_eq!(doc.ranges(&split).unwrap(), &[7..13]);
}

#[test]
fn overlay_validation_errors_are_atomic() {
    let mut doc = Document::new("doc")
        .with_layer("words")
        .with_layer(Layer::overlay("edits"));
    doc.push("I love my dog so much!").unwrap();
    let so = doc.add_span("words", Span::from(14..16)).unwrap();

    assert!(matches!(
        doc.add_span("words", Span::from(10..13).with_replacement("kitten")),
        Err(Error::NotOverlayLayer(_))
    ));
    assert!(matches!(
        doc.add_span("edits", Span::from(10..13)),
        Err(Error::MissingReplacement)
    ));
    assert!(matches!(
        doc.add_span(
            "edits",
            Span::from([0..2, 10..13]).with_replacement("kitten")
        ),
        Err(Error::InvalidOverlayTarget)
    ));
    assert!(matches!(
        doc.add_layer(
            Layer::overlay("bad")
                .with_replacement(10..13, "kitten")
                .with_replacement(12..16, "cat")
        ),
        Err(Error::OverlappingOverlay)
    ));
    let edit = doc.replace_text("edits", 10..13, "kitten").unwrap();
    assert!(matches!(
        doc.remove_span(&edit),
        Err(Error::ReadOnlyLayer(_))
    ));

    // Only the valid edit was applied; "so" is at 17..19
    assert_eq!(doc.text(), "I love my kitten so much!");
    assert_eq!(doc.ranges(&so).unwrap(), &[17..19]);
}

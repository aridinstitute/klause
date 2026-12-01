//! Heap, RSS, and load-time comparison between loading the full BSB Bible
//! and loading a single book or chapter as a partial Document.
//!
//! Each scenario runs in a fresh process so allocator reuse does not skew it.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    hint::black_box,
    process::{self, Command},
    sync::atomic::{AtomicUsize, Ordering},
    time::Instant,
};

use klause::{Document, Span, span_id, spans_in};

#[path = "../tests/common/bsb_usj.rs"]
mod bsb_usj;

struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grow(bytes: usize) {
    let live = LIVE.fetch_add(bytes, Ordering::Relaxed) + bytes;
    PEAK.fetch_max(live, Ordering::Relaxed);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            grow(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new = unsafe { System.realloc(ptr, layout, new_size) };
        if !new.is_null() {
            if new_size >= layout.size() {
                grow(new_size - layout.size());
            } else {
                LIVE.fetch_sub(layout.size() - new_size, Ordering::Relaxed);
            }
        }
        new
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const MB: f64 = 1_000_000.0;

fn rss_bytes() -> Option<usize> {
    let output = Command::new("ps")
        .args(["-o", "rss=", "-p", &process::id().to_string()])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let kib: usize = String::from_utf8(output.stdout).ok()?.trim().parse().ok()?;
    Some(kib * 1024)
}

fn report(label: &str) {
    let live = LIVE.load(Ordering::Relaxed);
    let peak = PEAK.load(Ordering::Relaxed);
    match rss_bytes() {
        Some(rss) => println!(
            "  {label:<32} live {:>8.2} MB   peak {:>8.2} MB   RSS {:>8.2} MB",
            live as f64 / MB,
            peak as f64 / MB,
            rss as f64 / MB,
        ),
        None => println!(
            "  {label:<32} live {:>8.2} MB   peak {:>8.2} MB   ({live} B live, {peak} B peak)",
            live as f64 / MB,
            peak as f64 / MB,
        ),
    }
}

fn add_words_offset(doc: &mut Document) {
    let text = doc.text().to_owned();
    let base = doc.starting_offset();
    let mut start = None;
    for (at, ch) in text.char_indices().chain([(text.len(), ' ')]) {
        if ch.is_alphanumeric() {
            start.get_or_insert(at);
        } else if let Some(start) = start.take() {
            doc.add_span(
                "words",
                Span::from(base + start as u32..base + at as u32)
                    .with_attr("token", text[start..at].to_lowercase()),
            )
            .unwrap();
        }
    }
}

fn full_bible() {
    let t0 = Instant::now();
    let mut doc = bsb_usj::load().unwrap();
    let elapsed = t0.elapsed();
    let text_bytes = doc.len();
    let jhn1 = doc
        .find()
        .within(
            spans_in("verses")
                .with_attr("book", "JHN")
                .with_attr("chapter", 1),
        )
        .get_selection()
        .unwrap();
    let start = jhn1.ranges()[0].start;
    doc.add_layer("highlights").unwrap();
    doc.add_span(
        "highlights",
        Span::from(start + 2..start + 50).with_id("hl"),
    )
    .unwrap();
    let passage = doc.get_passage(span_id("highlights", "hl")).unwrap();
    black_box(passage);
    println!(
        "  text: {text_bytes} bytes, load+index: {:.1} ms",
        elapsed.as_secs_f64() * 1000.0
    );
    report("full Bible loaded");
}

fn partial_slice(
    label: &str,
    starting_offset: u32,
    slice_text: &str,
    verse_ranges: &[(i64, std::ops::Range<u32>)],
) {
    let t0 = Instant::now();
    let mut doc = Document::partial(label, starting_offset)
        .with_layer("verses")
        .with_layer("words")
        .with_layer("highlights");
    doc.push(slice_text).unwrap();
    for (v, range) in verse_ranges {
        doc.add_span("verses", Span::from(range.clone()).with_attr("verse", *v))
            .unwrap();
    }
    add_words_offset(&mut doc);
    let elapsed = t0.elapsed();
    let text_bytes = doc.len();
    doc.add_span(
        "highlights",
        Span::from(starting_offset + 2..starting_offset + 50).with_id("hl"),
    )
    .unwrap();
    let passage = doc.get_passage(span_id("highlights", "hl")).unwrap();
    black_box(passage);
    println!(
        "  text: {text_bytes} bytes, load+index: {:.1} ms",
        elapsed.as_secs_f64() * 1000.0
    );
    report(&format!("{label} loaded"));
}

fn extract_jhn1_fixture() -> (u32, String, Vec<(i64, std::ops::Range<u32>)>) {
    let doc = bsb_usj::load().unwrap();
    let verses = doc
        .find()
        .within(
            spans_in("verses")
                .with_attr("book", "JHN")
                .with_attr("chapter", 1),
        )
        .get_spans("verses")
        .unwrap();
    let start = doc
        .ranges(
            &verses[0]
                .id()
                .map(|id| klause::SpanRef::new("verses", id.clone()))
                .unwrap(),
        )
        .unwrap()[0]
        .start;
    let last_ref = klause::SpanRef::new("verses", verses.last().unwrap().id().unwrap().clone());
    let end = doc.ranges(&last_ref).unwrap().last().unwrap().end;
    let slice_text = doc.slice(start..end).to_owned();
    let verse_ranges = verses
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let r = doc
                .ranges(&klause::SpanRef::new("verses", s.id().unwrap().clone()))
                .unwrap()[0]
                .clone();
            ((i + 1) as i64, r)
        })
        .collect();
    (start, slice_text, verse_ranges)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--run-child") {
        let scenario = args[pos + 1].as_str();
        match scenario {
            "full" => full_bible(),
            "jhn1_file" => {
                let tmp = std::env::temp_dir().join("klause_jhn1_fixture.txt");
                let raw = std::fs::read_to_string(&tmp).unwrap();
                let mut lines = raw.lines();
                let start: u32 = lines.next().unwrap().parse().unwrap();
                let text = lines.next().unwrap().to_owned();
                let verses: Vec<(i64, std::ops::Range<u32>)> = lines
                    .map(|line| {
                        let mut parts = line.split_whitespace();
                        let v: i64 = parts.next().unwrap().parse().unwrap();
                        let s: u32 = parts.next().unwrap().parse().unwrap();
                        let e: u32 = parts.next().unwrap().parse().unwrap();
                        (v, s..e)
                    })
                    .collect();
                // Reset peak after reading the fixture file so we measure only Document loading.
                PEAK.store(LIVE.load(Ordering::Relaxed), Ordering::Relaxed);
                partial_slice("JHN 1", start, &text, &verses);
            }
            _ => panic!("unknown scenario"),
        }
        return;
    }

    // Extract JHN 1 once in the parent process and write to a temp file for the child process.
    let (start, text, verses) = extract_jhn1_fixture();
    let tmp = std::env::temp_dir().join("klause_jhn1_fixture.txt");
    let mut buf = format!("{start}\n{}\n", text.replace('\n', " "));
    for (v, r) in &verses {
        buf.push_str(&format!("{v} {} {}\n", r.start, r.end));
    }
    std::fs::write(&tmp, buf).unwrap();

    let exe = std::env::current_exe().unwrap();
    for (label, arg) in [("Full BSB Bible", "full"), ("Partial JHN 1", "jhn1_file")] {
        println!("\n=== {label} ===");
        let status = Command::new(&exe)
            .args(["--run-child", arg])
            .status()
            .unwrap();
        assert!(status.success());
    }
    let _ = std::fs::remove_file(&tmp);
}

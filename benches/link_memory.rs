//! Heap and RSS for links and corpus results. Each scenario runs in a fresh
//! process so earlier scenarios and allocator reuse do not skew it.
//!
//! ```sh
//! cargo bench --locked --bench link_memory                       # every scenario
//! cargo bench --locked --bench link_memory -- --scenario corpus  # one scenario
//! ```
//!
//! Live and peak bytes come from a counting global allocator, so they measure
//! requested heap bytes exactly. RSS is sampled with `ps` and also includes
//! allocator overhead and retained pages.
#![allow(clippy::result_large_err, clippy::single_range_in_vec_init)]

use std::{
    alloc::{GlobalAlloc, Layout, System},
    hint::black_box,
    process::{self, Command},
    sync::atomic::{AtomicUsize, Ordering},
    time::Instant,
};

use klause::{CorpusError, spans_in};

#[path = "links/fixture.rs"]
mod fixture;
use fixture::*;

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

fn rss_bytes() -> usize {
    let output = Command::new("ps")
        .args(["-o", "rss=", "-p", &process::id().to_string()])
        .output()
        .expect("RSS measurement requires ps (macOS or Linux)");
    assert!(
        output.status.success(),
        "ps failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let kib: usize = String::from_utf8(output.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    kib * 1024
}

/// Prints live heap, peak heap since the last reset, and RSS; returns live bytes.
fn report(label: &str) -> usize {
    let live = LIVE.load(Ordering::Relaxed);
    println!(
        "  {label:<46} live {:>8.1} MB   peak {:>8.1} MB   RSS {:>8.1} MB",
        live as f64 / MB,
        PEAK.load(Ordering::Relaxed) as f64 / MB,
        rss_bytes() as f64 / MB,
    );
    live
}

fn reset_peak() {
    PEAK.store(LIVE.load(Ordering::Relaxed), Ordering::Relaxed);
}

fn per_item(label: &str, bytes: usize, links: u64, endpoints: u64) {
    println!(
        "  {label:<46} {:.1} MB: {:.1} B/link, {:.1} B/endpoint",
        bytes as f64 / MB,
        bytes as f64 / links as f64,
        bytes as f64 / endpoints as f64,
    );
}

/// The existing unlinked corpus fixture, at each size.
fn corpus(documents: usize) {
    report("before loading");
    let corpus = word_corpus(documents);
    let loaded = report("loaded, indexes unbuilt");
    let verbs = corpus
        .find()
        .count_spans(spans_in("words").with_attr("pos", "verb"))
        .unwrap();
    assert_eq!(verbs, documents * CORPUS_WORDS / 8);
    report("after first verb count");
    println!(
        "  index growth: {:.1} MB",
        (LIVE.load(Ordering::Relaxed) - loaded) as f64 / MB
    );

    reset_peak();
    let start = LIVE.load(Ordering::Relaxed);
    let spans = corpus.find().get_spans("words").unwrap();
    let collected = PEAK.load(Ordering::Relaxed) - start;
    drop(black_box(spans));
    println!(
        "  collect every span: peak +{:.1} MB",
        collected as f64 / MB
    );

    reset_peak();
    let start = LIVE.load(Ordering::Relaxed);
    corpus
        .find()
        .visit_spans("words", |span| {
            black_box(&span);
            Ok::<_, CorpusError>(())
        })
        .unwrap();
    println!(
        "  visit every span:   peak +{:.1} MB",
        (PEAK.load(Ordering::Relaxed) - start) as f64 / MB
    );
}

fn alignment(ids: Ids) {
    report("before loading");
    let mut corpus = translations();
    let loaded = report("two translations loaded");
    add_alignments(&mut corpus, alignments(ids));
    let linked = report("alignments added");
    per_item("alignment storage", linked - loaded, GROUPS, ENDPOINTS);
    reset_peak();
    let start = Instant::now();
    let reached = corpus
        .find()
        .in_documents(["en"])
        .follow_links("alignment")
        .count_spans("words")
        .unwrap();
    assert_eq!(reached as u64, WORDS);
    println!(
        "  first traversal and count: {:.1} ms",
        start.elapsed().as_secs_f64() * 1e3
    );
    let traversed = report("after Bible-wide traversal");
    println!(
        "  traversal: retained +{:.1} MB, peak +{:.1} MB",
        (traversed - linked) as f64 / MB,
        (PEAK.load(Ordering::Relaxed) - linked) as f64 / MB,
    );
}

fn fanout() {
    let mut corpus = translations();
    let loaded = report("two translations loaded");
    add_fanout(&mut corpus);
    let linked = report("fanout and wide sets added");
    per_item(
        "fanout + wide storage",
        linked - loaded,
        FANOUT + 1,
        FANOUT * 3,
    );
}

fn local_xrefs() {
    let mut doc = translation("en", "word");
    let loaded = report("translation loaded");
    add_xrefs(&mut doc, xrefs());
    let linked = report("local cross-references added");
    per_item("cross-reference storage", linked - loaded, XREFS, XREFS * 2);
    let found = doc
        .find()
        .in_span("verses", verse_id(MID_VERSE).as_str())
        .follow_links_back("xrefs")
        .get_spans("verses")
        .unwrap();
    black_box(found);
    report("after one reverse lookup");
}

const SCENARIOS: [(&str, fn()); 7] = [
    ("corpus-1", || corpus(1)),
    ("corpus-12", || corpus(12)),
    ("corpus", || corpus(CORPUS_DOCUMENTS)),
    ("alignment-int", || alignment(Ids::Int)),
    ("alignment-str", || alignment(Ids::Str)),
    ("fanout", fanout),
    ("local-xrefs", local_xrefs),
];

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(name) = args
        .iter()
        .position(|a| a == "--scenario")
        .and_then(|i| args.get(i + 1))
    {
        let (_, run) = SCENARIOS
            .iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("unknown scenario {name}"));
        run();
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let mut failed = Vec::new();
    for (name, _) in SCENARIOS {
        println!("{name}");
        let status = Command::new(&exe)
            .args(["--scenario", name])
            .status()
            .unwrap();
        if !status.success() {
            println!("  failed: {status}");
            failed.push(name);
        }
    }
    assert!(failed.is_empty(), "failed scenarios: {failed:?}");
}

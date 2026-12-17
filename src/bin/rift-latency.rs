use monster_rift::{run_live, LiveReport, LiveScript};
use std::time::{Duration, Instant};

struct Scenario {
    name: &'static str,
    setup: &'static str,
    keys: String,
    repeat: usize,
    interval: Duration,
}

fn scenarios() -> Vec<Scenario> {
    vec![
        Scenario {
            name: "type",
            setup: "800Go",
            keys: "let value = compute(alpha, beta);<Enter>".into(),
            repeat: 6,
            interval: Duration::from_millis(60),
        },
        Scenario {
            name: "hold-j",
            setup: "gg",
            keys: "j".into(),
            repeat: 300,
            interval: Duration::from_millis(33),
        },
        Scenario {
            name: "flood-j",
            setup: "gg",
            keys: format!("{}{}", "j".repeat(1500), "k".repeat(1500)),
            repeat: 3,
            interval: Duration::from_millis(1),
        },
        Scenario {
            name: "smooth-scroll",
            setup: "gg",
            keys: "<PageDown><PageDown><PageDown><PageUp><PageUp><PageUp>".into(),
            repeat: 4,
            interval: Duration::from_millis(400),
        },
    ]
}

const TAIL: Duration = Duration::from_millis(500);
const ACTIVE_GAP: Duration = Duration::from_millis(250);
const SHORT_WINDOW: Duration = Duration::from_secs(1);

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn percentile(sorted: &[Duration], p: usize) -> Duration {
    sorted
        .get((sorted.len() * p / 100).min(sorted.len().saturating_sub(1)))
        .copied()
        .unwrap_or_default()
}

fn fps(frames: usize, window: Duration) -> f64 {
    if window.is_zero() {
        return 0.0;
    }
    f64::from(u32::try_from(frames).unwrap_or(u32::MAX)) / window.as_secs_f64()
}

fn summarize(name: &str, report: &LiveReport) {
    let first = report.measured_from;
    let Some(&start) = report.sent.get(first) else {
        println!("| {name} | no keys sent |");
        return;
    };
    let end = report.sent.last().copied().unwrap_or(start) + TAIL;

    let mut latency = Vec::new();
    let mut queue = Vec::new();
    let mut unrendered = 0;
    for i in first..report.sent.len() {
        let Some(&read) = report.read.get(i) else {
            unrendered += 1;
            continue;
        };
        queue.push(read - report.sent[i]);
        match report.flushes.iter().find(|f| f.keys_read > i) {
            Some(flush) => latency.push(flush.at - report.sent[i]),
            None => unrendered += 1,
        }
    }
    latency.sort();
    queue.sort();

    let frames: Vec<Instant> = report
        .flushes
        .iter()
        .filter(|f| f.bytes > 0 && f.at >= start && f.at <= end)
        .map(|f| f.at)
        .collect();
    let last = frames.last().copied().unwrap_or(start);
    let short = frames
        .iter()
        .filter(|at| at.duration_since(start) < SHORT_WINDOW)
        .count();
    let mut gaps: Vec<Duration> = frames
        .windows(2)
        .map(|w| w[1] - w[0])
        .filter(|gap| *gap <= ACTIVE_GAP)
        .collect();
    gaps.sort();

    println!(
        "| {name} | {} | {:.2} | {:.2} | {:.2} | {:.2} | {:.3} | {} | {:.1} | {:.1} | {:.2} | {:.2} | {:.2} | {} |",
        report.sent.len() - first,
        ms(percentile(&latency, 50)),
        ms(percentile(&latency, 95)),
        ms(percentile(&latency, 99)),
        ms(latency.last().copied().unwrap_or_default()),
        ms(percentile(&queue, 50)),
        frames.len(),
        fps(short, SHORT_WINDOW.min(last - start)),
        fps(frames.len(), last - start),
        ms(percentile(&gaps, 50)),
        ms(percentile(&gaps, 95)),
        ms(gaps.last().copied().unwrap_or_default()),
        unrendered,
    );
}

fn main() {
    let mut file = String::from("src/editor/rendering.rs");
    let mut rows = 50;
    let mut cols = 180;
    let mut selected = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--file" => file = args.next().unwrap_or(file),
            "--rows" => rows = args.next().and_then(|v| v.parse().ok()).unwrap_or(rows),
            "--cols" => cols = args.next().and_then(|v| v.parse().ok()).unwrap_or(cols),
            _ => selected.push(arg),
        }
    }

    println!("file={file} size={rows}x{cols}");
    println!("| scenario | keys | lat p50 ms | lat p95 | lat p99 | lat max | queue p50 | frames | fps 1s | fps full | gap p50 ms | gap p95 | gap max | unrendered |");
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    for scenario in scenarios() {
        if !selected.is_empty() && !selected.iter().any(|s| s == scenario.name) {
            continue;
        }
        let script = LiveScript {
            file: Some(&file),
            rows,
            cols,
            warmup: Duration::from_millis(1500),
            setup: scenario.setup,
            keys: &scenario.keys,
            repeat: scenario.repeat,
            interval: scenario.interval,
            tail: TAIL,
        };
        match run_live(&script) {
            Ok(report) => summarize(scenario.name, &report),
            Err(e) => println!("| {} | error [{}] {} |", scenario.name, e.code, e.message),
        }
    }
    print_spans();
}

#[cfg(feature = "perf_instrumentation")]
fn print_spans() {
    let mut stats = monster_rift::span_stats();
    let total = |avg_ms: f64, count: u64| avg_ms * monster_rift::u64_to_f64(count);
    stats.sort_by(|a, b| total(b.1.avg_ms, b.1.count).total_cmp(&total(a.1.avg_ms, a.1.count)));
    println!("\n| span | n | avg ms | max ms | total ms | avg allocs |");
    println!("|---|---|---|---|---|---|");
    for (name, s) in stats {
        println!(
            "| {name} | {} | {:.3} | {:.3} | {:.1} | {:.1} |",
            s.count,
            s.avg_ms,
            s.max_ms,
            total(s.avg_ms, s.count),
            s.avg_allocs
        );
    }
}

#[cfg(not(feature = "perf_instrumentation"))]
const fn print_spans() {}

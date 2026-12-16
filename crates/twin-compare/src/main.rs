//! Sends the same data and the same requests to real Riak (the reference) and to the twin (the
//! candidate), and reports every difference with the smallest failing request as a curl pair.
//!
//! ```text
//! export CARGO_TARGET_DIR=/dev/shm/riak_twin/compare
//! cargo run -p twin-compare -- run --reference http://127.0.0.1:18098 \
//!     --candidate http://127.0.0.1:28098 --cand-solr http://127.0.0.1:28093 --seed 1 --queries 10000
//! # the harness against itself (must give no difference): one server, two prefixes
//! cargo run -p twin-compare -- run --reference http://127.0.0.1:18098 --candidate http://127.0.0.1:18098 \
//!     --ref-prefix cmp_a_ --cand-prefix cmp_b_
//! # a candidate that corrupts 5 % of the answers (must give differences)
//! cargo run -p twin-compare -- proxy --listen 127.0.0.1:18298 --upstream http://127.0.0.1:18098
//! ```
//!
//! Parts: `replay` (every request of riak-probe.sh and riak-probe-2.sh), `corpus` (usual
//! query forms with usual parameters), `generated` (random queries, `--seed`). The report
//! goes to `--out` (`report-<seed>.txt`, and one line per case in `cases-<part>-<seed>.tsv`).
//! Two more uses need an extractor for Erlang terms on the reference (stock Riak has none):
//! `--format erlang` stores the documents of `corpus` and `generated` as Erlang terms, and the
//! part `extract` only sends terms to `PUT /search/extract`, which stores nothing:
//!
//! ```text
//! cargo run -p twin-compare -- run --reference http://<node>:8098 \
//!     --candidate http://127.0.0.1:8098 --parts extract --queries 200
//! ```
//!
//! Not replayed from riak-probe-2.sh: props sent while Riak is still creating the index (the
//! twin creates it at once) and the 60 s wait for anti-entropy.

mod cases;
mod compare;
mod data;
mod grammar;
mod http;
mod proxy;
mod replay;
mod schema;
mod side;
mod terms;

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::bail;
use clap::{Parser, Subcommand, ValueEnum};
use rand::prelude::*;

use crate::cases::{Case, Q, Walk, segments};
use crate::compare::{Norm, Outcome};
use crate::grammar::Gen;
use crate::http::Client;
use crate::schema::{INDEXES, Index};
use crate::side::{Object, Side};

#[derive(Parser)]
#[command(about = "Compares the Riak twin with real Riak KV 2.2.3 / Solr 4.10.4")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Load the data in both servers, send the requests, compare.
    Run(RunArgs),
    /// Forward to a server and corrupt some answers (to validate the harness).
    Proxy {
        #[arg(long)]
        listen: String,
        #[arg(long)]
        upstream: String,
        /// Where `/internal_solr` requests go (default: upstream with port 8098 -> 8093).
        #[arg(long)]
        solr_upstream: Option<String>,
        /// Percentage of answers to corrupt.
        #[arg(long, default_value_t = 5)]
        percent: u64,
        #[arg(long, default_value_t = 1)]
        seed: u64,
    },
    /// Remove the buckets and indexes of a prefix.
    Clean {
        #[arg(long)]
        base: String,
        #[arg(long)]
        solr: Option<String>,
        #[arg(long, default_value = "cmp_")]
        prefix: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Part {
    Replay,
    Corpus,
    Generated,
    /// Fields of generated Erlang terms (`--queries` of them); writes nothing.
    Extract,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Format {
    Json,
    Erlang,
}

#[derive(Parser)]
struct RunArgs {
    /// Base URL of the reference (real Riak), e.g. http://127.0.0.1:18098
    #[arg(long)]
    reference: String,
    /// Base URL of the candidate (the twin)
    #[arg(long)]
    candidate: String,
    /// Solr base URL of the reference (default: port 8098 -> 8093 in the base URL)
    #[arg(long)]
    ref_solr: Option<String>,
    #[arg(long)]
    cand_solr: Option<String>,
    /// Prefix of every bucket, index and schema name on the reference
    #[arg(long, default_value = "cmp_")]
    ref_prefix: String,
    #[arg(long, default_value = "cmp_")]
    cand_prefix: String,
    /// Seed of the generated queries (printed at start; random when absent)
    #[arg(long)]
    seed: Option<u64>,
    /// Number of generated queries
    #[arg(long, default_value_t = 1000)]
    queries: usize,
    /// Concurrent cases (each sends to the reference then to the candidate)
    #[arg(long, default_value_t = 4)]
    threads: usize,
    /// Seed of the documents
    #[arg(long, default_value_t = 1)]
    data_seed: u64,
    #[arg(long, value_delimiter = ',', default_value = "replay,corpus,generated")]
    parts: Vec<Part>,
    /// How the documents of corpus and generated are stored
    #[arg(long, value_enum, default_value_t = Format::Json)]
    format: Format,
    /// Use the documents already loaded by a previous run with --keep
    #[arg(long)]
    skip_load: bool,
    /// Keep the buckets and indexes at the end
    #[arg(long)]
    keep: bool,
    /// Differences to shrink (the others are reported as found)
    #[arg(long, default_value_t = 40)]
    max_shrink: usize,
    /// Directory of the report
    #[arg(long, default_value = "/dev/shm/riak_twin/compare-logs")]
    out: PathBuf,
}

const DOC_COUNTS: [(Index, usize); 3] = [
    (Index::RepairLines, 300),
    (Index::FrameOrders, 150),
    (Index::PaintJobs, 100),
];

fn main() -> anyhow::Result<()> {
    match Cli::parse().cmd {
        Cmd::Run(args) => run(args),
        Cmd::Proxy {
            listen,
            upstream,
            solr_upstream,
            percent,
            seed,
        } => {
            let solr = solr_upstream.or_else(|| solr_of(&upstream));
            proxy::serve(&listen, &upstream, solr.as_deref(), percent, seed)
        }
        Cmd::Clean { base, solr, prefix } => {
            let side = make_side("server", &base, solr, &prefix)?;
            clean_indexes(&side);
            drop_replay(&side, 8)
        }
    }
}

fn solr_of(base: &str) -> Option<String> {
    base.trim_end_matches('/')
        .strip_suffix("8098")
        .map(|b| format!("{b}8093"))
}

fn make_side(
    name: &'static str,
    base: &str,
    solr: Option<String>,
    prefix: &str,
) -> anyhow::Result<Side> {
    let base = base.trim_end_matches('/').to_string();
    let Some(solr) = solr.or_else(|| solr_of(&base)) else {
        bail!("give the Solr URL of {base}");
    };
    if !prefix.starts_with("cmp_") {
        bail!("prefixes must start with cmp_");
    }
    Ok(Side {
        name,
        base,
        solr,
        prefix: prefix.into(),
        client: Client::new(),
    })
}

/// Maps `f` over `items` on `threads` threads, keeping the order.
pub fn par_map<T: Send, R: Send>(
    items: Vec<T>,
    threads: usize,
    f: impl Fn(T) -> R + Sync,
) -> Vec<R> {
    let queue = Mutex::new(items.into_iter().enumerate());
    let results = Mutex::new(Vec::new());
    thread::scope(|s| {
        for _ in 0..threads.max(1) {
            s.spawn(|| {
                loop {
                    let next = queue.lock().unwrap().next();
                    let Some((i, item)) = next else { break };
                    let r = f(item);
                    results.lock().unwrap().push((i, r));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(i, _)| *i);
    results.into_iter().map(|(_, r)| r).collect()
}

fn clean_indexes(side: &Side) {
    for index in INDEXES {
        let name = side.name_of(index);
        if let Err(e) = side.drop_bucket(&name, Some(&name), 8) {
            eprintln!("{e}");
        }
    }
}

fn drop_replay(side: &Side, threads: usize) -> anyhow::Result<()> {
    for b in replay::BUCKETS {
        let name = format!("{}{b}", side.prefix);
        let index = replay::INDEXES.contains(b).then_some(name.as_str());
        side.drop_bucket(&name, index, threads)?;
    }
    Ok(())
}

#[derive(Default)]
struct Tally {
    total: usize,
    same: usize,
    weak: usize,
    not_implemented: Vec<String>,
    diffs: Vec<String>,
}

impl Tally {
    fn line(&self, part: &str) -> String {
        format!(
            "{part:<10} {:>6} cases: {:>6} same ({} with counts only), {:>4} different, {:>4} not implemented by the twin",
            self.total,
            self.same + self.weak,
            self.weak,
            self.diffs.len(),
            self.not_implemented.len()
        )
    }
}

fn run(mut args: RunArgs) -> anyhow::Result<()> {
    let reference = make_side(
        "reference",
        &args.reference,
        args.ref_solr.clone(),
        &args.ref_prefix,
    )?;
    let candidate = make_side(
        "candidate",
        &args.candidate,
        args.cand_solr.clone(),
        &args.cand_prefix,
    )?;
    if reference.base == candidate.base && reference.prefix == candidate.prefix {
        bail!("the reference and the candidate share a server: give them different prefixes");
    }
    let seed = args.seed.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(1, |d| d.as_nanos() as u64 % 1_000_000)
    });
    args.seed = Some(seed);
    println!(
        "seed {seed}, data seed {}, {} generated queries, reference {} ({}), candidate {} ({})",
        args.data_seed,
        args.queries,
        reference.base,
        reference.prefix,
        candidate.base,
        candidate.prefix
    );
    std::fs::create_dir_all(&args.out)?;
    let norm = Norm {
        ref_prefix: &reference.prefix,
        cand_prefix: &candidate.prefix,
    };
    let started = Instant::now();
    let mut report = String::new();
    let mut summary = Vec::new();

    let docs: Vec<(Index, Vec<Object>)> = DOC_COUNTS
        .iter()
        .map(|&(index, n)| (index, objects(args.format, index, n, args.data_seed)))
        .collect();
    let needs_data = args
        .parts
        .iter()
        .any(|p| matches!(p, Part::Corpus | Part::Generated));
    if needs_data && !args.skip_load {
        let load = |side: &Side| -> anyhow::Result<Vec<u64>> {
            docs.iter()
                .map(|(index, d)| side.load(*index, d, 8))
                .collect()
        };
        let (r, c) = thread::scope(|s| {
            let r = s.spawn(|| load(&reference));
            let c = s.spawn(|| load(&candidate));
            (r.join().unwrap(), c.join().unwrap())
        });
        let (r, c) = (r?, c?);
        for (((index, d), rn), cn) in docs.iter().zip(&r).zip(&c) {
            let line = format!(
                "{}: {} objects, indexed {rn} by the reference, {cn} by the candidate",
                index.base(),
                d.len()
            );
            println!("{line}");
            summary.push(line);
        }
    }

    if args.parts.contains(&Part::Replay) {
        let tally = run_replay(&reference, &candidate, &norm, &mut report)?;
        summary.push(tally.line("replay"));
        if !args.keep {
            thread::scope(|s| {
                s.spawn(|| drop_replay(&reference, 8));
                s.spawn(|| drop_replay(&candidate, 8));
            });
        }
    }

    if args.parts.contains(&Part::Extract) {
        let tally = run_extract(&reference, &candidate, seed, &args, &mut report);
        summary.push(tally.line("extract"));
    }

    let mut searches: Vec<(&str, Vec<Case>)> = Vec::new();
    if args.parts.contains(&Part::Corpus) {
        searches.push(("corpus", cases::corpus()));
    }
    if args.parts.contains(&Part::Generated) {
        searches.push(("generated", generate(seed, args.queries, &docs)));
    }
    for (part, cases) in searches {
        let tally = run_cases(
            part,
            cases,
            &reference,
            &candidate,
            &norm,
            &args,
            &mut report,
        );
        summary.push(tally.line(part));
    }

    if needs_data && !args.keep {
        thread::scope(|s| {
            s.spawn(|| clean_indexes(&reference));
            s.spawn(|| clean_indexes(&candidate));
        });
    }
    let path = args.out.join(format!("report-{seed}.txt"));
    let header = format!(
        "seed {seed}, data seed {}, {:.0} s\n{}\n\n",
        args.data_seed,
        started.elapsed().as_secs_f64(),
        summary.join("\n")
    );
    std::fs::write(&path, header.clone() + &report)?;
    println!("\n{header}report: {}", path.display());
    Ok(())
}

fn run_replay(
    reference: &Side,
    candidate: &Side,
    norm: &Norm,
    report: &mut String,
) -> anyhow::Result<Tally> {
    let steps = replay::steps();
    eprintln!(
        "replay: dropping the replay buckets, then {} steps on each side",
        steps.len()
    );
    let (r, c) = thread::scope(|s| {
        let r = s.spawn(|| drop_replay(reference, 8).map(|_| replay::run(&steps, reference)));
        let c = s.spawn(|| drop_replay(candidate, 8).map(|_| replay::run(&steps, candidate)));
        (r.join().unwrap(), c.join().unwrap())
    });
    let (r, c) = (r?, c?);
    let mut tally = Tally::default();
    for ((step, ra), ca) in steps.iter().zip(&r).zip(&c) {
        tally.total += 1;
        let entry = |what: &str| {
            let mut e = format!("## replay: {} ({what})\n", step.label);
            if let (Some(rq), Some(cq)) = (&ra.req, &ca.req) {
                let _ = writeln!(e, "{}\n{}", rq.curl(), cq.curl());
            }
            e
        };
        match replay::compare(step, ra, ca, norm) {
            Outcome::Same => tally.same += 1,
            Outcome::Weak => tally.weak += 1,
            Outcome::NotImplemented => {
                tally.not_implemented.push(step.label.clone());
                let _ = write!(
                    report,
                    "{}    {}\n\n",
                    entry("not implemented"),
                    ca.resp.text()
                );
            }
            Outcome::Diff(d) => {
                tally.diffs.push(step.label.clone());
                let _ = write!(report, "{}    {d}\n\n", entry("difference"));
            }
        }
    }
    Ok(tally)
}

fn objects(format: Format, index: Index, count: usize, seed: u64) -> Vec<Object> {
    match format {
        Format::Json => data::documents(index, count, seed)
            .into_iter()
            .map(|d| Object {
                key: d.key,
                content_type: "application/json",
                body: d.body.to_string().into_bytes(),
            })
            .collect(),
        Format::Erlang => terms::documents(index, count, seed)
            .into_iter()
            .map(|(key, term)| Object {
                key,
                content_type: terms::CONTENT_TYPE,
                body: term.encode(),
            })
            .collect(),
    }
}

/// Sends generated terms to `PUT /search/extract` on both sides and compares the fields,
/// whatever their order.
fn run_extract(
    reference: &Side,
    candidate: &Side,
    seed: u64,
    args: &RunArgs,
    report: &mut String,
) -> Tally {
    let each = args.queries.div_ceil(INDEXES.len());
    let terms: Vec<terms::Term> = INDEXES
        .iter()
        .flat_map(|index| terms::documents(*index, each, seed))
        .map(|(_, term)| term)
        .collect();
    let results = par_map(terms, args.threads, |term| {
        let ask = |side: &Side| {
            side.send(
                &http::Req::new("PUT", side.url("/search/extract"))
                    .body(terms::CONTENT_TYPE, term.encode()),
            )
        };
        let (r, c) = (ask(reference), ask(candidate));
        let fields = (terms::extracted(&r.body), terms::extracted(&c.body));
        let lines = match fields {
            (Some(rf), Some(cf)) if r.status == 200 && c.status == 200 => {
                terms::difference(&rf, &cf)
            }
            _ if r.status == c.status && r.body == c.body => Vec::new(),
            _ => vec![
                format!("-{} {}", r.status, r.text()),
                format!("+{} {}", c.status, c.text()),
            ],
        };
        (term, lines)
    });
    let mut tally = Tally::default();
    for (term, lines) in results {
        tally.total += 1;
        if lines.is_empty() {
            tally.same += 1;
            continue;
        }
        tally.diffs.push(term.to_string());
        let _ = writeln!(report, "## extract (- reference, + candidate)\n{term}");
        for line in lines {
            let _ = writeln!(report, "    {line}");
        }
        report.push('\n');
    }
    tally
}

/// Random cases over the three indexes: mostly single requests, some cursor and start/rows walks.
fn generate(seed: u64, n: usize, docs: &[(Index, Vec<Object>)]) -> Vec<Case> {
    let keys: Vec<Vec<String>> = docs
        .iter()
        .map(|(_, d)| d.iter().map(|d| d.key.clone()).collect())
        .collect();
    let mut gens: Vec<Gen> = docs
        .iter()
        .zip(&keys)
        .enumerate()
        .map(|(i, ((index, _), k))| {
            Gen::new(seed.wrapping_mul(31).wrapping_add(i as u64), *index, k)
        })
        .collect();
    let mut rng = StdRng::seed_from_u64(seed);
    (0..n)
        .map(|i| {
            let g = &mut gens[*[0, 0, 0, 0, 0, 0, 1, 1, 1, 2].choose(&mut rng).unwrap()];
            let q = match g.query() {
                Ok(tree) => Q::Tree(tree),
                Err(text) => Q::Text(text),
            };
            let (walk, params) = match rng.random_range(0..100) {
                0..=7 => (Walk::Cursor, g.cursor_params()),
                8..=10 => {
                    let mut p = g.params();
                    p.retain(|(k, _)| k != "rows" && k != "start");
                    (Walk::Stream(*[7, 50].choose(&mut rng).unwrap()), p)
                }
                _ => (Walk::One, g.params()),
            };
            Case {
                label: format!("generated #{i}"),
                index: g.index,
                walk,
                q,
                params: segments(&params),
            }
        })
        .collect()
}

fn run_cases(
    part: &str,
    cases: Vec<Case>,
    reference: &Side,
    candidate: &Side,
    norm: &Norm,
    args: &RunArgs,
    report: &mut String,
) -> Tally {
    let total = cases.len();
    let done = AtomicUsize::new(0);
    let started = Instant::now();
    let outcomes = par_map(cases, args.threads, |case| {
        let r = case.run(reference);
        let c = case.run(candidate);
        let outcome = case.compare(&r, &c, norm);
        let n = done.fetch_add(1, Ordering::Relaxed) + 1;
        if n.is_multiple_of(500) || n == total {
            eprintln!(
                "{part}: {n}/{total} in {:.0} s",
                started.elapsed().as_secs_f64()
            );
        }
        let message = c.pages.last().map(|p| p.text()).unwrap_or_default();
        let first = &r.pages[0];
        let found = first
            .json()
            .and_then(|j| j.pointer("/response/numFound").and_then(|n| n.as_u64()));
        let line = format!(
            "{}\t{}\t{}\t{}\t{:?}\t{}\n",
            case.label,
            first.status,
            found.map_or("-".into(), |n| n.to_string()),
            r.pages.len(),
            outcome,
            r.urls[0]
        );
        (case, outcome, message, line)
    });
    let log: String = outcomes.iter().map(|o| o.3.as_str()).collect();
    let _ = std::fs::write(
        args.out
            .join(format!("cases-{part}-{}.tsv", args.seed.unwrap_or(0))),
        log,
    );
    let mut tally = Tally {
        total,
        ..Tally::default()
    };
    let mut failures = Vec::new();
    for (case, outcome, message, _) in outcomes {
        match outcome {
            Outcome::Same => tally.same += 1,
            Outcome::Weak => tally.weak += 1,
            Outcome::NotImplemented => tally
                .not_implemented
                .push(format!("{}: {message}", case.label)),
            Outcome::Diff(d) => failures.push((case, d)),
        }
    }
    if !tally.not_implemented.is_empty() {
        let _ = writeln!(
            report,
            "## {part}: answered 'not implemented' by the candidate"
        );
        for line in &tally.not_implemented {
            let _ = writeln!(report, "    {}", compare::short(line));
        }
        report.push('\n');
    }
    eprintln!(
        "{part}: {} differences, shrinking up to {}",
        failures.len(),
        args.max_shrink
    );
    let rest = failures.split_off(failures.len().min(args.max_shrink));
    let shrunk = par_map(failures, args.threads, |(case, d)| {
        shrink(case, d, reference, candidate, norm)
    });
    for (case, d) in shrunk.into_iter().chain(rest) {
        let r = case.run(reference);
        let c = case.run(candidate);
        let walk = match case.walk {
            Walk::One => "",
            Walk::Cursor => " (first page of a cursor walk: follow nextCursorMark)",
            Walk::Stream(_) => " (first page of a start/rows walk)",
        };
        let _ = write!(
            report,
            "## {part}: {} on {}{walk}\nq: {}\n    {d}\ncurl -s -g '{}'\ncurl -s -g '{}'\n\n",
            case.label,
            case.index.base(),
            case.describe(),
            http::escape_uri(&r.urls[0]),
            http::escape_uri(&c.urls[0]),
        );
        tally.diffs.push(case.label);
    }
    tally
}

/// Drops parameters and clauses while a difference remains.
fn shrink(
    case: Case,
    diff: String,
    reference: &Side,
    candidate: &Side,
    norm: &Norm,
) -> (Case, String) {
    const BUDGET: usize = 200;
    let (mut best, mut best_diff) = (case, diff);
    let mut tries = 0;
    'outer: loop {
        for smaller in best.shrink() {
            tries += 1;
            if tries > BUDGET {
                break 'outer;
            }
            let (r, c) = (smaller.run(reference), smaller.run(candidate));
            if let Outcome::Diff(d) = smaller.compare(&r, &c, norm) {
                best = smaller;
                best_diff = d;
                continue 'outer;
            }
        }
        break;
    }
    (best, best_diff)
}

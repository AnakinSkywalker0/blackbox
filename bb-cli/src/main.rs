mod blame;
mod ci;
mod explain;
mod failures;
mod fix;
mod heat;
mod hook;
mod install;
mod mcp;
mod selftest;
mod update;
mod watch;

use bb_core::model::{describe_sensors as describe, Sample};
use bb_core::sensors::SensorReader;
use bb_core::rules::{analyze, Thresholds};
use bb_core::sampler::Sampler;
use bb_core::store::{default_db_path, Store};
use bb_core::timeparse::{parse_duration, parse_when};
use chrono::{DateTime, Local, TimeZone};
use clap::{Parser, Subcommand};
use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(name = "bb", version, about = "A flight recorder for your computer's performance")]
struct Cli {
    /// Use a different database file
    #[arg(long, global = true)]
    db: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(clap::Args)]
struct RunOpts {
    /// Seconds between samples
    #[arg(long, default_value_t = 1)]
    interval: u64,
    /// Days of history to keep
    #[arg(long, default_value_t = 7)]
    retention_days: u32,
    /// Programs kept per sample, per category (CPU, disk, memory)
    #[arg(long, default_value_t = 5)]
    top_n: usize,
}

impl RunOpts {
    fn to_args(&self) -> Vec<String> {
        vec![
            "--interval".into(), self.interval.to_string(),
            "--retention-days".into(), self.retention_days.to_string(),
            "--top-n".into(), self.top_n.to_string(),
        ]
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// Record one sample per interval until Ctrl+C
    Run(RunOpts),
    /// Record in the background (no terminal needed)
    Start {
        #[command(flatten)]
        opts: RunOpts,
        /// Print nothing (used by start at login)
        #[arg(long)]
        quiet: bool,
    },
    /// Stop the background recorder
    Stop,
    /// Set up bb: copy it onto your PATH, start recording, and start at every login
    Install {
        /// Don't start recording automatically at login
        #[arg(long)]
        no_autostart: bool,
        /// Don't start recording right now (it still starts at login). Installers use this so
        /// they never leave a background process behind
        #[arg(long)]
        no_start: bool,
    },
    /// Check GitHub for a newer version and install it (the only command that uses the network)
    Update {
        /// Only report whether an update exists; install nothing
        #[arg(long)]
        check: bool,
    },
    /// Undo `install`: stop recording, remove start at login and the PATH entry
    Uninstall {
        /// Also delete all recorded data
        #[arg(long)]
        purge: bool,
    },
    /// Show the biggest programs right now
    Top {
        /// How many programs to show
        #[arg(short, default_value_t = 10)]
        n: usize,
        /// Refresh every second until Ctrl+C
        #[arg(long)]
        watch: bool,
    },
    /// Explain why the machine was slow around WHEN
    Why {
        /// now, HH:MM, HH:MM:SS or "10m ago"
        #[arg(default_value = "now")]
        when: String,
        /// Total window analysed, centred on WHEN (30s, 90s, 10m...)
        #[arg(long, default_value = "4m")]
        span: String,
    },
    /// Tell blackbox whether the last `bb why` was right (stays on this machine)
    Feedback {
        /// right, partly or wrong
        verdict: Option<String>,
        /// An optional note, for example what the real cause was
        #[arg(short, long)]
        note: Option<String>,
        /// Show how often each kind of explanation was judged right
        #[arg(long)]
        summary: bool,
        /// Print all feedback as JSON, to share if you want to help tune the rules
        #[arg(long)]
        export: bool,
    },
    /// Apply safe, reversible fixes (lower a CPU hog's priority, leave Power saver, trim startup) and measure the effect
    Fix {
        /// Reverse the last batch of fixes
        #[arg(long)]
        undo: bool,
        /// Apply every proposed change without asking one by one
        #[arg(long, short)]
        yes: bool,
        /// Only show what would be changed
        #[arg(long)]
        dry_run: bool,
        /// Limit to these kinds: priority, memory, power, startup (startup is only offered when named)
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
    },
    /// Which programs cost you the most heat, battery and CPU, and what got heavier lately
    Blame {
        /// Days of history to look at
        #[arg(long, default_value_t = 7)]
        days: i64,
    },
    /// Score this machine's cooling: `bb heat test` runs a fixed 3-minute load; `bb heat` lists past results
    Heat {
        #[command(subcommand)]
        cmd: Option<HeatCmd>,
    },
    /// List recent failed commands (recorded by the shell hook and `bb watch`)
    Failures {
        /// How many to show
        #[arg(short = 'n', long, default_value_t = 10)]
        limit: u32,
    },
    /// Explain error text from a file, stdin or the clipboard, in the same words `bb why` uses
    Explain {
        /// File with the error text ("-" or nothing reads stdin)
        file: Option<PathBuf>,
        /// Read the clipboard instead
        #[arg(long, short)]
        clipboard: bool,
        /// The exit code the command returned, if you know it
        #[arg(long, allow_hyphen_values = true)]
        exit: Option<i32>,
        /// Print a GitHub comment instead (nothing at all when there is no diagnosis worth posting)
        #[arg(long)]
        markdown: bool,
        /// With --markdown: the job name to put in the heading
        #[arg(long, requires = "markdown")]
        title: Option<String>,
        /// With --markdown: a github.com link to the failing run
        #[arg(long, requires = "markdown")]
        run_url: Option<String>,
    },
    /// Run a command, show its output live, and if it fails say why (exits with the command's own code)
    Watch {
        /// Don't save a failure to the database
        #[arg(long)]
        no_record: bool,
        /// The command and its arguments, for example: bb watch cargo build
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true, num_args = 1..)]
        command: Vec<String>,
    },
    /// Used by the GitHub Action's script. Not meant to be run by hand
    #[command(hide = true)]
    Ci {
        #[command(subcommand)]
        cmd: CiCmd,
    },
    /// Let an AI agent ask blackbox why a command failed (a read-only MCP server)
    Mcp {
        #[command(subcommand)]
        cmd: McpCmd,
    },
    /// Notice failed commands in your shell and offer `bb why` (edits your shell profile, with a backup)
    Hook {
        #[command(subcommand)]
        cmd: HookCmd,
    },
    /// Show what has been recorded
    Status,
    /// Show which sensors (battery, temperature, GPU, disk latency) work on this machine
    Sensors,
    /// Cause real slowdowns on this machine and check that `bb why` names them
    Selftest {
        /// Run only these scenarios (control, cpu_hog, cpu_spike, disk_heavy, memory)
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        /// Also run the memory-pressure test (makes the machine sluggish for ~20 s)
        #[arg(long)]
        memory: bool,
    },
    #[command(hide = true)]
    SelftestWorker {
        kind: String,
        #[arg(long)]
        secs: u64,
        #[arg(long, default_value_t = 0)]
        mb: u64,
    },
    /// Measure blackbox's own cost on this machine
    Bench {
        /// How long to measure, in seconds
        #[arg(long, default_value_t = 15)]
        secs: u64,
    },
}

#[derive(Subcommand)]
enum CiCmd {
    /// Reads a pull request's comments (JSON) on stdin and says which one, if any, to update
    PickComment {
        #[arg(long)]
        marker: String,
        /// File holding the comment we are about to post
        #[arg(long)]
        body_file: PathBuf,
    },
}

#[derive(Subcommand)]
enum McpCmd {
    /// Serve over stdio. Your MCP client starts this; it isn't meant to be run by hand
    Serve,
}

#[derive(Subcommand)]
enum HookCmd {
    /// Add the hook to your shell profile (backs it up first; safe to run twice)
    Install {
        /// powershell, bash or zsh
        shell: String,
        /// Edit this file instead of the shell's usual profile
        #[arg(long)]
        profile: Option<PathBuf>,
    },
    /// Remove the hook, leaving the rest of your profile as it was
    Uninstall {
        /// powershell, bash or zsh
        shell: String,
        /// Edit this file instead of the shell's usual profile
        #[arg(long)]
        profile: Option<PathBuf>,
    },
    /// Show whether the hook is installed
    Status,
    /// Used by the hook itself to remember a failed command. Silent by design.
    #[command(hide = true)]
    Record {
        #[arg(long, allow_hyphen_values = true)]
        exit: i32,
        /// The command line. Without it, it is read from BB_HOOK_CMD (the PowerShell hook
        /// uses that, because Windows PowerShell 5.1 mangles quoted arguments)
        #[arg(long, allow_hyphen_values = true)]
        cmd: Option<String>,
        #[arg(long)]
        cwd: Option<String>,
    },
}

#[derive(Subcommand)]
enum HeatCmd {
    /// Run every core flat out for 3 minutes, watch it cool, and score the cooling (about 4.5 minutes)
    Test {
        /// Start without asking
        #[arg(long, short)]
        yes: bool,
    },
}

fn main() {
    update::clean_up_old_version();
    let cli = Cli::parse();
    let db = cli.db.unwrap_or_else(default_db_path);
    let result = match cli.cmd {
        Cmd::Run(o) => run(&db, o.interval, o.retention_days, o.top_n),
        Cmd::Start { opts, quiet } => install::start(&db, &opts.to_args(), quiet),
        Cmd::Stop => install::stop(&db, false),
        Cmd::Install { no_autostart, no_start } => install::install(&db, no_autostart, !no_start),
        Cmd::Uninstall { purge } => install::uninstall(&db, purge),
        Cmd::Update { check } => update::run(&db, check),
        Cmd::Top { n, watch } => top(n, watch),
        Cmd::Why { when, span } => why(&db, &when, &span),
        Cmd::Feedback { verdict, note, summary, export } => feedback(&db, verdict, note.as_deref().unwrap_or(""), summary, export),
        Cmd::Fix { undo, yes, dry_run, only } => fix::run(&db, undo, yes, dry_run, &only),
        Cmd::Blame { days } => blame::run(&db, days),
        Cmd::Heat { cmd: Some(HeatCmd::Test { yes }) } => heat::test(&db, yes),
        Cmd::Heat { cmd: None } => heat::history(&db),
        Cmd::Failures { limit } => failures::list(&db, limit),
        Cmd::Explain { file, clipboard, exit, markdown, title, run_url } => explain::run(file.as_deref(), clipboard, exit, &explain::Options { markdown, title, run_url }),
        Cmd::Watch { no_record, command } => watch::run(&db, &command, !no_record),
        Cmd::Ci { cmd: CiCmd::PickComment { marker, body_file } } => ci::pick_comment(&marker, &body_file),
        Cmd::Mcp { cmd: McpCmd::Serve } => mcp::serve(&db),
        Cmd::Hook { cmd } => match cmd {
            HookCmd::Install { shell, profile } => hook::install(&shell, profile.as_deref()),
            HookCmd::Uninstall { shell, profile } => hook::uninstall(&shell, profile.as_deref()),
            HookCmd::Status => hook::status(),
            HookCmd::Record { exit, cmd, cwd } => {
                let cmd = cmd.or_else(|| std::env::var("BB_HOOK_CMD").ok()).unwrap_or_default();
                hook::record(&db, exit, &cmd, cwd.as_deref())
            }
        },
        Cmd::Status => status(&db),
        Cmd::Sensors => sensors(),
        Cmd::Selftest { only, memory } => selftest::run(&only, memory, install::running_pid(&db).is_some(), &db),
        Cmd::SelftestWorker { kind, secs, mb } => selftest::worker(&kind, secs, mb),
        Cmd::Bench { secs } => bench(secs),
    };
    if let Err(e) = result {
        eprintln!("bb: {e}");
        std::process::exit(1);
    }
}

type Res = Result<(), String>;

fn open(db: &std::path::Path) -> Result<Store, String> {
    Store::open(db).map_err(|e| format!("can't open database {}: {e}", db.display()))
}

pub(crate) fn fmt_time(ts: i64) -> String {
    match Local.timestamp_opt(ts, 0).single() {
        Some(t) => t.format("%a %H:%M:%S").to_string(),
        None => ts.to_string(),
    }
}

fn fmt_bytes(b: u64) -> String {
    let b = b as f64;
    if b >= 1e9 { format!("{:.1} GB", b / 1_073_741_824.0) }
    else if b >= 1e6 { format!("{:.0} MB", b / 1_048_576.0) }
    else { format!("{:.0} KB", b / 1024.0) }
}

fn stop_flag() -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    let _ = ctrlc::set_handler(move || s.store(true, Ordering::SeqCst));
    stop
}

/// Sleeps until `deadline`, waking early on Ctrl+C.
fn sleep_until(deadline: Instant, stop: &AtomicBool) {
    while !stop.load(Ordering::SeqCst) {
        let now = Instant::now();
        if now >= deadline {
            return;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(100)));
    }
}

fn run(db: &std::path::Path, interval: u64, retention_days: u32, top_n: usize) -> Res {
    let interval = Duration::from_secs(interval.max(1));
    let _pid = install::PidGuard::acquire(db)?;
    bb_core::sampler::raise_priority();
    let mut store = open(db)?;
    let stop = stop_flag();
    let mut sampler = Sampler::new(top_n);
    println!("Recording to {} every {}s. Press Ctrl+C to stop.", db.display(), interval.as_secs());

    let mut next = Instant::now() + interval;
    let mut last_maintain = Instant::now() - Duration::from_secs(3600);
    let mut count = 0u64;
    while !stop.load(Ordering::SeqCst) {
        sleep_until(next, &stop);
        if stop.load(Ordering::SeqCst) {
            break;
        }
        next += interval;
        if next < Instant::now() {
            next = Instant::now() + interval; // fell behind (e.g. laptop slept)
        }
        let now = Local::now().timestamp();
        let sample = sampler.sample(now);
        if let Err(e) = store.insert(&sample) {
            eprintln!("bb: write failed: {e}");
        }
        count += 1;
        if last_maintain.elapsed() >= Duration::from_secs(600) {
            last_maintain = Instant::now();
            if let Err(e) = store.maintain(now, retention_days) {
                eprintln!("bb: cleanup failed: {e}");
            }
        }
        if count % 60 == 0 {
            println!("{}  {} samples recorded", fmt_time(now), count);
        }
    }
    let _ = store.compact();
    println!("Stopped after {count} samples.");
    Ok(())
}

fn sensors() -> Res {
    let mut r = SensorReader::new();
    r.read(); // rate counters need a first reading to measure against
    std::thread::sleep(Duration::from_secs(1));
    let x = r.read();
    println!("Sensor readings on this machine:\n");
    let rows = describe(&x);
    for (label, v) in &rows {
        match v {
            Some(v) => println!("  {label:<16} {v}"),
            None => println!("  {label:<16} not available"),
        }
    }
    if let Some(name) = r.gpu_name() {
        println!("\nNVIDIA GPU monitored: {name}");
    }
    let missing = rows.iter().filter(|(_, v)| v.is_none()).count();
    if missing > 0 {
        println!("\n{missing} sensor(s) unavailable. `bb why` simply skips rules that need them.");
    }
    Ok(())
}

fn print_top(s: &Sample, n: usize) {
    println!(
        "CPU {:.0}%   memory {} / {}   swap {}   clock {} MHz   disk {}/s",
        s.cpu_pct, fmt_bytes(s.mem_used), fmt_bytes(s.mem_total),
        fmt_bytes(s.swap_used), s.clock_mhz, fmt_bytes(s.disk_bps)
    );
    let extras: Vec<String> = describe(&s.sensors)
        .into_iter()
        .filter_map(|(l, v)| v.map(|v| format!("{l}: {v}")))
        .collect();
    if !extras.is_empty() {
        println!("{}", extras.join("   "));
    }
    let mut rows = s.procs.clone();
    rows.sort_by(|a, b| b.cpu_pct.total_cmp(&a.cpu_pct).then(b.mem_bytes.cmp(&a.mem_bytes)));
    println!("\n{:<34} {:>6} {:>10} {:>10}", "PROGRAM", "CPU%", "MEMORY", "DISK/s");
    for p in rows.iter().take(n) {
        let name = if p.count > 1 { format!("{} ({})", p.name, p.count) } else { p.name.clone() };
        let name: String = name.chars().take(34).collect();
        println!("{:<34} {:>5.1}% {:>10} {:>10}", name, p.cpu_pct, fmt_bytes(p.mem_bytes), fmt_bytes(p.disk_bps));
    }
}

fn top(n: usize, watch: bool) -> Res {
    // Keep enough programs per category that the merged list can fill `n` rows.
    let mut sampler = Sampler::new(n.max(1) * 3);
    let stop = stop_flag();
    loop {
        let s = sampler.sample_after(Duration::from_secs(1), Local::now().timestamp());
        if watch {
            print!("\x1b[2J\x1b[H");
        }
        print_top(&s, n);
        if !watch || stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        if watch {
            println!("\nCtrl+C to quit");
        }
    }
}

/// The time window `bb why WHEN --span SPAN` looks at.
pub(crate) fn why_window(when: &str, span: &str, now: DateTime<Local>) -> Result<(i64, i64), String> {
    let centre = parse_when(when, now)?;
    let span = parse_duration(span)?.max(2);
    let half = span / 2;
    // "now" means the recent past, not a window that is half in the future.
    Ok(if centre >= now.timestamp() - 1 { (centre - span, centre) } else { (centre - half, centre + half) })
}

fn why(db: &std::path::Path, when: &str, span: &str) -> Res {
    let (from, to) = why_window(when, span, Local::now())?;

    let store = open(db)?;
    let samples = store.window(from, to).map_err(|e| e.to_string())?;
    if samples.is_empty() {
        println!("Nothing was recorded then.");
        match store.stats().map_err(|e| e.to_string())? {
            s if s.samples == 0 => println!("The database is empty. Start the recorder with `bb run`."),
            s => println!(
                "Recorded data covers {} to {}. See `bb status`.",
                fmt_time(s.first_ts.unwrap_or(0)),
                fmt_time(s.last_ts.unwrap_or(0))
            ),
        }
        failures::print_in_window(&store, from, to);
        return Ok(());
    }

    println!("Window: {} to {}  ({} samples)\n", fmt_time(from), fmt_time(to), samples.len());
    let best = store.best_mhz().map_err(|e| e.to_string())?;
    let findings = analyze(&samples, best, &Thresholds::default());
    // Remember the answer so the user can say whether it was right.
    let titles: Vec<String> = findings.iter().map(|f| f.title.clone()).collect();
    let _ = store.log_why(Local::now().timestamp(), from, to, &titles, env!("CARGO_PKG_VERSION"));
    const ASK: &str = "Was this right? Tell blackbox with: bb feedback right | partly | wrong [--note TEXT]   (stays on this machine)";
    if findings.is_empty() {
        println!("No clear cause. CPU, memory, disk, GPU, heat and power all looked normal in this window.");
        println!("Try a shorter or different --span. It may also be something blackbox can't see yet (network, or a sensor `bb sensors` shows as unavailable).");
        failures::print_in_window(&store, from, to);
        println!("\n{ASK}");
        return Ok(());
    }
    println!("Most likely causes:\n");
    for (i, f) in findings.iter().enumerate() {
        println!("{:>2}. [{}] {}", i + 1, f.confidence.label(), f.title);
        for e in &f.evidence {
            println!("      - {e}");
        }
        if let Some(h) = &f.hint {
            println!("      > {h}");
        }
        println!();
    }
    failures::print_in_window(&store, from, to);
    println!("{ASK}");
    offer_fix(db, &titles)
}

/// After a diagnosis, point at the `bb fix` kinds that match it. Added after the
/// diagnosis so the diagnosis text itself is unchanged. Nothing is applied here:
/// `fix::run` asks before every change.
fn offer_fix(db: &std::path::Path, titles: &[String]) -> Res {
    if !fix::supported() {
        return Ok(());
    }
    let only = fix::kinds_for_findings(titles);
    if only.is_empty() {
        return Ok(());
    }
    let list = only.join(",");
    println!("
bb fix can act on this: bb fix --only {list}");
    println!("It looks at the machine as it is now (not at the time you asked about), asks before each change,");
    println!("shows before and after, and `bb fix --undo` reverses it.");
    // Both ends must be a terminal: with stdout redirected (`bb why > out.txt`) the question
    // would land in the file and bb would sit waiting for an answer nobody can see.
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() && fix::ask("Run it now?") {
        let only: Vec<String> = only.iter().map(|k| k.to_string()).collect();
        return fix::run(db, false, false, false, &only);
    }
    Ok(())
}

fn feedback(db: &std::path::Path, verdict: Option<String>, note: &str, summary: bool, export: bool) -> Res {
    let store = open(db)?;
    let rows = store.why_log().map_err(|e| e.to_string())?;
    if export {
        let json: Vec<serde_json::Value> = rows
            .iter()
            .map(|w| serde_json::json!({
                "asked_at": w.ts, "window_from": w.from_ts, "window_to": w.to_ts,
                "explanations": w.titles, "version": w.version, "verdict": w.verdict, "note": w.note,
            }))
            .collect();
        println!("{}", serde_json::to_string_pretty(&json).map_err(|e| e.to_string())?);
        return Ok(());
    }
    if summary || verdict.is_none() {
        print_feedback_summary(&rows);
        if verdict.is_none() {
            return Ok(());
        }
    }
    let Some(v) = verdict else { return Ok(()) };
    let v = v.to_lowercase();
    if !["right", "partly", "wrong"].contains(&v.as_str()) {
        return Err(format!("'{v}' isn't right, partly or wrong"));
    }
    let note = (!note.trim().is_empty()).then(|| note.trim());
    match store.set_verdict(&v, note).map_err(|e| e.to_string())? {
        None => Err("there's no `bb why` answer to judge yet. Run `bb why` first.".into()),
        Some(w) => {
            let top = w.titles.first().map_or("no clear cause", |t| t.as_str());
            println!("Recorded: the answer about {} was {v}.", top);
            println!("Thanks. This stays on your machine. See the totals with `bb feedback --summary`.");
            Ok(())
        }
    }
}

/// Tallies verdicts against the top explanation of each answer.
fn print_feedback_summary(rows: &[bb_core::store::WhyLog]) {
    use std::collections::BTreeMap;
    let judged: Vec<_> = rows.iter().filter(|w| w.verdict.is_some()).collect();
    println!("Explanations given: {}. Judged by you: {}.", rows.len(), judged.len());
    if judged.is_empty() {
        println!("After a `bb why`, run `bb feedback right`, `partly` or `wrong` to start building this up.");
        return;
    }
    // kind -> (right, partly, wrong). The verdict is counted against the top explanation.
    let mut by: BTreeMap<&str, (u32, u32, u32)> = BTreeMap::new();
    for w in &judged {
        let kind = w.titles.first().map_or("no_cause", |t| bb_core::rules::kind_of(t));
        let e = by.entry(kind).or_default();
        match w.verdict.as_deref() {
            Some("right") => e.0 += 1,
            Some("partly") => e.1 += 1,
            _ => e.2 += 1,
        }
    }
    println!("\n{:<16} {:>6} {:>7} {:>6}", "TOP EXPLANATION", "right", "partly", "wrong");
    for (k, (r, p, x)) in by {
        println!("{k:<16} {r:>6} {p:>7} {x:>6}");
    }
    println!("\nA cause that is often wrong needs its threshold tuned. `bb feedback --export` prints everything as JSON.");
}

fn status(db: &std::path::Path) -> Res {
    println!("Database: {}", db.display());
    if !db.exists() {
        println!("No database yet. Start the recorder with `bb run`.");
        return Ok(());
    }
    let size: u64 = ["", "-wal", "-shm"]
        .iter()
        .filter_map(|ext| std::fs::metadata(format!("{}{}", db.display(), ext)).ok())
        .map(|m| m.len())
        .sum();
    println!("Size:     {}", fmt_bytes(size));
    let st = open(db)?.stats().map_err(|e| e.to_string())?;
    println!("Samples:  {}", st.samples);
    if let (Some(first), Some(last)) = (st.first_ts, st.last_ts) {
        println!("Covers:   {} to {}", fmt_time(first), fmt_time(last));
        let hrs = (last - first) as f64 / 3600.0;
        println!("Span:     {hrs:.1} hours");
        if st.best_mhz > 0 {
            println!("Best clock seen: {} MHz", st.best_mhz);
        }
        let age = Local::now().timestamp() - last;
        if age > 30 {
            println!("\nWarning: the last sample is {age}s old. The recorder doesn't seem to be running. Start it with `bb start`.");
        } else {
            println!("\nRecorder looks active (last sample {age}s ago).");
        }
    } else {
        println!("No samples yet.");
    }
    Ok(())
}

fn bench(secs: u64) -> Res {
    let path = std::env::temp_dir().join(format!("bb-bench-{}.db", std::process::id()));
    let result = bench_inner(&path, secs.max(2));
    for ext in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{}", path.display(), ext));
    }
    result
}

fn bench_inner(path: &std::path::Path, secs: u64) -> Res {
    let mut store = open(path)?;
    let mut sampler = Sampler::new(5);
    let mut times = Vec::new();
    println!("Measuring for {secs}s...");
    let start = Instant::now();
    let mut tick = 0u64;
    while start.elapsed() < Duration::from_secs(secs) {
        tick += 1;
        std::thread::sleep((start + Duration::from_secs(tick)).saturating_duration_since(Instant::now()));
        let t0 = Instant::now();
        let s = sampler.sample(Local::now().timestamp());
        store.insert(&s).map_err(|e| e.to_string())?;
        times.push(t0.elapsed());
    }
    let ms: Vec<f64> = times.iter().map(|d| d.as_secs_f64() * 1000.0).collect();
    let avg = ms.iter().sum::<f64>() / ms.len() as f64;
    let worst = ms.iter().cloned().fold(0.0, f64::max);

    let mut sys = sysinfo::System::new();
    let pid = sysinfo::get_current_pid().map_err(|e| e.to_string())?;
    sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
    let rss = sys.process(pid).map(|p| p.memory()).unwrap_or(0);

    println!("\nSamples taken:     {}", ms.len());
    println!("Work per sample:   {avg:.1} ms average, {worst:.1} ms worst");
    println!("CPU at 1 sample/s: about {:.2}% of one core", avg / 10.0);
    println!("Memory:            about {} resident", fmt_bytes(rss));
    Ok(())
}




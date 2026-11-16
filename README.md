<p align="center"><img src="docs/img/logo.svg" alt="blackbox logo" width="96"></p>

# blackbox (`bb`)

**A flight recorder for your computer's performance. Ask it why your machine was slow, and it tells you.**

[![CI](https://github.com/AnakinSkywalker0/blackbox/actions/workflows/ci.yml/badge.svg)](https://github.com/AnakinSkywalker0/blackbox/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/AnakinSkywalker0/blackbox)](https://github.com/AnakinSkywalker0/blackbox/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)
![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20%7C%20macOS-informational)
![Rust](https://img.shields.io/badge/built%20with-Rust-orange)

<p align="center"><img src="docs/img/bb-why.svg" alt="bb why naming memory pressure as the cause of a slowdown, with evidence" width="640"></p>

Task Manager shows you numbers and Performance Recorder gives you raw traces, but neither tells you **why** the machine was slow. blackbox records your machine's vitals once a second in the background, using about 2% of one core. When something felt slow, run `bb why 15:40` and it names the likely cause in plain English, with the evidence.

The capture above is real and unstaged. It was taken during a release build of blackbox itself. The obvious suspect was the compiler. The recording shows the build was mostly a single-threaded link, and the real problem was RAM at 84 to 95% full with Windows paging memory out to disk. That's the kind of answer blackbox is built to give.

### Highlights

- **It tests itself.** `bb selftest` causes real slowdowns on your machine (CPU hog, a short burst, heavy disk, memory pressure) plus a quiet control run, then reports "detected N of M" and any false alarms.
- **It explains 14 kinds of slowdown**, including short CPU spikes and disk stalls that averages hide, CPU throttling with the cause (heat, Battery Saver, battery limits), GPU throttling, and machine stalls.
- **Private by design, and free.** All data stays on your machine in a local SQLite file; nothing is ever uploaded. The only network use is `bb update`, which runs only when you type it. Licensed under the [MIT license](LICENSE).
- **Small and cheap.** About 2% of one core and 40 MB of RAM on Windows. Old data is thinned automatically, so a week of history is about 140 MB.
- **Easy to install and update.** One-line installers, a Windows installer, Scoop, and `bb update` with checksum verification. Over 160 automated tests run on Windows, Linux and macOS in CI.

> **Status: v0.5.1**, with a desktop window. Runs on Windows, Linux and macOS. Windows has the most sensors. See [Limits](#limits-read-this) before trusting it blindly, and the [roadmap](ROADMAP.md) for what's next.

---

## Contents

1. [Install](#install)
2. [Quick start](#quick-start)
3. [Commands](#commands)
4. [What `bb why` can explain](#what-bb-why-can-explain)
5. [Run it automatically at login (Windows)](#run-it-automatically-at-login-windows)
6. [How much it costs](#how-much-it-costs)
7. [Where your data lives](#where-your-data-lives)
8. [Limits (read this)](#limits-read-this)
9. [Troubleshooting](#troubleshooting)
10. [Project layout and tests](#project-layout-and-tests)
11. [Roadmap](#roadmap)

---

## Install

**One line.** Windows (PowerShell):

```
irm https://raw.githubusercontent.com/AnakinSkywalker0/blackbox/main/install.ps1 | iex
```

Linux and macOS:

```
curl -fsSL https://raw.githubusercontent.com/AnakinSkywalker0/blackbox/main/install.sh | sh
```

Each script downloads the latest release, checks its SHA-256 against the published checksum, and runs the installer. Read them first if you like: they are short. Or download directly:

**Prebuilt (Windows):** download `bb-v*-setup-x64.exe` from the [Releases page](../../releases) and run it. No admin rights and no Rust needed. It puts `bb` on your PATH, starts recording, and starts it at every login. Uninstall from Windows Settings > Apps. Windows may warn about an unknown publisher because the installer is not code-signed yet: click **More info**, then **Run anyway**.

**Scoop** (works today, no admin rights, no installer window):

```
scoop bucket add blackbox https://github.com/AnakinSkywalker0/blackbox
scoop install blackbox/bb
scoop update bb
```

Scoop puts `bb` on your PATH but does not register start at login; run `bb start`, or `bb install` for login startup.

**Winget** (live since 2026-11-10; version 0.5.1 since 2026-11-14):

```
winget install AnakinSkywalker0.blackbox
winget upgrade AnakinSkywalker0.blackbox
```

**Silent installs** (winget, scripts, `/VERYSILENT`) put `bb` on your PATH and register start at login, but do **not** start recording straight away. A fresh silent install must not leave a background process behind, or automated installers wait for it forever. Recording starts at your next login, or run `bb start`. The interactive installer offers a "Start recording now" checkbox, and the one-line script starts it for you. Upgrading restarts the recorder if it was running.

Windows always-latest link: `https://github.com/AnakinSkywalker0/blackbox/releases/latest/download/bb-setup-x64.exe`.

**Linux and macOS:** each release has a `.tar.gz` per system (`linux-x86_64`, `macos-arm64`, `macos-x86_64`). Unpack it and run `./bb install`. It copies `bb` to `~/.local/bin`, starts recording, and starts it at login. Each release also ships a plain Windows zip and `.sha256` checksums.

**Or build it from source.** No admin rights are needed to build or run.

**1. Install Rust** from <https://rustup.rs>.

**2. On Windows, install the C++ build tools** (Rust needs a linker, and the bundled SQLite is compiled from C):
Visual Studio Build Tools, with the **"Desktop development with C++"** workload.

**3. Build:**

```
cd blackbox
cargo build --release
```

The program is `target\release\bb.exe` (Windows) or `target/release/bb` (Linux/macOS). Copy it somewhere on your `PATH`, for example `C:\Tools\bb.exe`, so you can just type `bb`. If the build or the first run misbehaves, see [Troubleshooting](#troubleshooting).

---

## Quick start

**Step 1. Check the overhead on your machine (15 seconds):**

```
bb bench
```

**Step 2. Start recording.** Leave this terminal open (or use [auto-start](#run-it-automatically-at-login-windows)):

```
bb run
```

**Step 3. Use your laptop normally.** Work, build, game, open 40 browser tabs.

**Step 4. When something felt slow, ask:**

```
bb why 15:40          # around 15:40 today (or yesterday, if 15:40 hasn't happened yet)
bb why "10m ago"      # around ten minutes ago
bb why now            # the last couple of minutes
```

**Step 5. Check on the recorder any time:**

```
bb status
```

Tip: the recorder only knows about moments it was running. Start it early and leave it on.

---

## Commands

Every command accepts `--db <path>` to use a different database file.

### `bb run`

Records one sample per second into the database. Runs in the foreground until you press Ctrl+C. Stopping it mid-write is safe.

| Option | Default | Meaning |
|---|---|---|
| `--interval <secs>` | `1` | Seconds between samples |
| `--retention-days <n>` | `7` | How many days of history to keep |
| `--top-n <n>` | `5` | Programs kept per sample, per category (CPU, disk, memory) |

Each sample stores system-wide CPU, memory, pagefile/swap, average clock speed and total disk throughput, plus the top programs by CPU, disk and memory. **Programs are grouped by name**, so `chrome.exe` with 30 child processes shows up as one row, "chrome.exe (30 processes)".

### `bb top`

A quick look at the biggest programs right now.

| Option | Meaning |
|---|---|
| `-n <count>` | How many programs to show (default 10) |
| `--watch` | Refresh every second until Ctrl+C |

### `bb why [WHEN]`

Explains why the machine was slow around `WHEN`.

`WHEN` accepts:

| Form | Example | Meaning |
|---|---|---|
| `now` | `bb why now` | The present (default) |
| `HH:MM` | `bb why 15:40` | Today at that time, or yesterday if it's still in the future |
| `HH:MM:SS` | `bb why 15:40:30` | Same, to the second |
| `<n>s/m/h ago` | `bb why "10m ago"` | Relative time. Quote it in your shell |

| Option | Default | Meaning |
|---|---|---|
| `--span <dur>` | `4m` | Total window analysed, centred on `WHEN`. Use `30s`, `90s`, `10m`... |

Choosing a span: use a short span (`--span 60s`) to pin down a brief freeze, a longer one (`--span 10m`) for a long sluggish stretch. A very long span averages the problem away.

### `bb status`

Shows the database path and size, how many samples exist, the time range covered, and the best clock speed seen. It warns you if the recorder doesn't look like it's running.

### `bb sensors`

Shows which extra sensors work on this machine (battery and power, temperature, CPU speed, GPU load and temperature, GPU throttling, disk latency and queue) with their current readings. A sensor your hardware or drivers don't expose shows "not available", and `bb why` skips the rules that need it.

<img src="docs/img/bb-sensors.svg" alt="bb sensors output on a Windows laptop with an NVIDIA GPU" width="520">

### `bb update`

Checks GitHub for a newer release and installs it.

```
$ bb update
Current version: 0.2.0
Update available: 0.2.0 -> 0.3.0
Downloading bb-v0.3.0-windows-x86_64.zip...
Checksum OK (3641 KB).
Updated C:\Users\you\AppData\Local\blackbox\bin\bb.exe to 0.3.0.
Recording restarted.
```

| Option | Meaning |
|---|---|
| `--check` | Only report whether an update exists. Installs nothing |

What it does: downloads the release zip and its SHA-256 checksum from this project's GitHub releases (and nowhere else), refuses to continue if they don't match, runs the new program once to confirm it reports the expected version, then swaps it in and restarts the recorder if one was running. If anything fails, your current version and your recording are left exactly as they were. Your recorded data is kept, and an older database is upgraded in place. A downgrade is not supported, because a database written by a newer version may not open in an older one.

Updating works on Windows, Linux (x86-64) and macOS (Apple Silicon and Intel), using the `.zip` or `.tar.gz` for your system. On other systems `bb update` tells you when a newer version exists and where to download it.

It never runs on its own. Nothing checks for updates in the background.

### `bb selftest`

Causes real slowdowns on your machine and checks that `bb why` names each one. This is how you can check for yourself whether to trust the explanations.

```
$ bb selftest --memory
SCENARIO          RANK    WHAT `bb why` SAID
control     PASS  -       no findings, as it should be
cpu_hog     PASS  1st     bb.exe (29 processes) was using a large share of the CPU
cpu_spike   PASS  1st     A short CPU spike around 03:43:31
disk_heavy  PASS  1st     Heavy disk activity
memory      PASS  1st     Memory pressure, the machine was short on RAM

Detected 4 of 4 induced slowdowns (4 as the top explanation). False alarms on a quiet machine: 0.
```

| Scenario | What it does |
|---|---|
| `control` | Does nothing for 25 s. Passes only if `bb why` finds nothing (the false-alarm check) |
| `cpu_hog` | Spins every core for 20 s |
| `cpu_spike` | Spins every core for 7 s inside a quiet 35 s, so the average hides it |
| `disk_heavy` | Forced disk writes for 15 s |
| `memory` | Holds all the free memory plus 1 GB for 15 s, so the OS has to page. Filling RAM alone isn't enough: Windows compresses memory and copes without paging, so that isn't a slowdown. **Off by default because the machine can lag or freeze briefly. Save your work first, then add `--memory`.** It refuses if it would need over 10 GB or there isn't 3 GB of free swap/pagefile to absorb it |

Each scenario runs through the real pipeline (sampler, storage, rules) with the load coming from child processes. `RANK` shows whether the right cause was the top explanation. Use `--only cpu_hog,control` to run some. If a recorder is running, its history will contain these test loads, so `bb stop` first for clean history.

What it **can't** cause from software, and so only has synthetic tests: heat throttling, battery and power-mode limits, GPU load or throttling, a slow or failing disk, and machine stalls.

### `bb feedback`

After a `bb why`, say whether it was right:

```
bb feedback right
bb feedback wrong --note "it was really the browser"
bb feedback --summary      # how often each kind of explanation was right
bb feedback --export       # everything as JSON, to share if you want to help tune the rules
```

Feedback is stored in your local database only and is never sent anywhere. The verdict counts against the top explanation of that answer. A kind of explanation that is often marked wrong is the one whose threshold needs tuning.

### `bb start` / `bb stop`

`bb start` records in the background with no terminal (it accepts the same options as `bb run`). `bb stop` stops it. Only one recorder runs per database.

### `bb heat test` / `bb heat`

Scores this machine's cooling from 0 to 100 with the same test on every machine: 30 s at rest, every CPU core flat out for 3 minutes, then a minute of cooling, sampled every second. Fans get loud; it takes about 4.5 minutes. Plug in first, since laptops limit power on battery.

| Part | Points | What it measures |
|---|---|---|
| Headroom under load | 40 | Temperature over the last minute of load, against the CPU's own limit (100 C for recent Intel Core chips) |
| Speed held | 30 | Share of rated speed the CPU kept while hot (Windows only) |
| Idle temperature | 15 | Temperature at rest. Hot at rest usually means dust or old thermal paste |
| Cooling down | 15 | How far it cooled in the minute after the load |

The result comes with one piece of advice for the weakest part, and is saved to `heat-tests.jsonl` beside the database. `bb heat` lists past results, so you can see whether cleaning the fans or a cooling pad helped. The desktop window's Heat screen shows the latest score.

The bands (Excellent, Good, Typical for a gaming laptop, Runs hot, Needs attention) are rough guides, not a ranking against other people's machines: blackbox doesn't collect anything. A shared leaderboard is on the [roadmap](ROADMAP.md).

### `bb bench`

Measures blackbox's own cost on **your** machine: time per sample, share of a core, memory used. It writes to a throwaway database that is deleted afterward.

| Option | Default | Meaning |
|---|---|---|
| `--secs <n>` | `15` | How long to measure |

### New in 0.5

The Windows installer and `bb update` include the desktop window. On Linux and macOS, build `bb-gui` from source.

| Command | What it does |
|---|---|
| `bb blame [--days 7]` | Which programs cost you the most heat, battery and CPU over your history, what got heavier lately, and which programs look like they are leaking memory (climbing steadily for an hour or more without coming back down). Needs a day or two of recording |
| `bb fix` | Proposes safe, reversible fixes, asks before each one, and measures the effect: lower a CPU hog's priority; when memory is 80%+ full, lower the memory priority of a big background program so Windows pages it out before the app you're using; leave Power saver; trim start-at-login entries with `--only startup`. `--dry-run` only shows them, and `--undo` reverses the last batch. It never "cleans" RAM: forcing memory out of programs only moves it to the slower pagefile |
| `bb-gui` | A desktop window laid out like a status page. Home says how the computer is doing right now, shows a 24-hour strip with slowdowns marked, and lists each slowdown as a card. Click one for the plain-English explanation, evidence, what you can do, and Yes/Partly/No feedback. The sidebar has a chart each for CPU, memory, disk, GPU and heat (with time spent over 80 and 90 C), plus Sensors. It follows the system light or dark mode. The installer adds Start-menu and desktop shortcuts |

### Failed commands

blackbox can also remember commands that failed, and explain them next to the machine's vitals.

| Command | What it does |
|---|---|
| `bb failures [-n 10]` | Lists the most recent failed commands: when, exit code, command |
| `bb watch <command...>` | Runs the command, shows its output as it arrives, and if it fails prints why (to stderr, so the command's stdout stays clean for pipes) and saves the failure with its output. Its exit code is always the command's own (127 if the program doesn't exist, 126 if it can't be run). Ctrl-C stops the command (after a short grace period) and prints no diagnosis. `--no-record` diagnoses without saving. Example: `bb watch cargo build` |
| `bb explain [FILE]` | Diagnoses error text you didn't capture: from a file, from stdin (`some-command 2>&1 \| bb explain`), or with `--clipboard`. `--exit N` adds the exit code as evidence. It uses the same rules and wording as `bb why`, says "nothing looks like an error" for ordinary text, and refuses empty or binary input instead of guessing. Reads UTF-16 files, which is what PowerShell 5.1 writes for `2> errors.txt` |
| `bb hook install <shell>` | Adds a few lines to your shell profile (`powershell`, `bash` or `zsh`) so that when a command fails, one line offering `bb why` is printed and the failure is recorded. It never runs a diagnosis or a fix for you |
| `bb hook uninstall <shell>` / `bb hook status` | Remove it, leaving the rest of your profile as it was; or show where it is installed |
| `bb why [WHEN]` | Unchanged, plus a "Failed commands in this window" section when any were recorded then. For each: what the error text says (when it was captured) and whether the machine was also struggling while it ran |

**The hook is built not to get in the way.** `bb hook install` saves your profile as `<profile>.bb-backup` the first time, puts everything in one block between `# >>> blackbox hook >>>` and `# <<< blackbox hook <<<`, and does nothing if the block is already there. Uninstalling removes exactly that block. A block someone has edited so a marker is missing is left alone with an error, and profiles that aren't UTF-8 are refused rather than rewritten. If `bb` is missing or its database can't be opened, the hook prints nothing and your shell carries on. On a successful command it costs well under a millisecond (measured on Windows PowerShell 5.1: about 0.05 ms per prompt); only a failure starts `bb`. Use `--profile <file>` to point at a different file.

PowerShell won't load any profile under the Restricted or AllSigned execution policy; `bb hook install` warns when that's your policy. The hook only sees exit codes, not output. A PowerShell error that isn't a program's exit code is recorded as exit 1. The zsh hook is written and unit-tested but has not been run in a real zsh yet.

### Letting an AI agent ask (`bb mcp serve`)

`bb mcp serve` is a [Model Context Protocol](https://modelcontextprotocol.io) server over stdio, so Claude Code, Claude Desktop and other MCP clients can ask blackbox why a build failed. It is **read-only**: it opens the database with SQLite's read-only flag, so it can't change your recording, and it never runs a fix. It sends nothing anywhere; the client talks to it over its own pipe.

| Tool | What it returns |
|---|---|
| `recent_failures` | The latest failed commands (`limit`, default 10) |
| `why` | A diagnosis of one failure (`failure_id`, or `latest_failure: true`), or of a moment (`when`, `span`, as in `bb why`) |
| `explain` | A diagnosis of error `text` the agent already has (optional `exit_code`) |
| `selftest_stats` | Detection accuracy and false-alarm rate from the last `bb selftest` |

Every tool returns readable text plus structured JSON. Claude Code:

```
claude mcp add blackbox -- bb mcp serve
```

Other clients: paste this into the client's MCP settings (`bb` must be on PATH, which the installer and winget do):

```json
{
  "mcpServers": {
    "blackbox": { "command": "bb", "args": ["mcp", "serve"] }
  }
}
```

It speaks the current protocol revision (2026-07-28, stateless, with `server/discover`) and the older `initialize` handshake that most clients still use. It has been tested against its own protocol tests and by hand over stdio; it has not yet been run inside a real MCP client. Use `bb --db <file> mcp serve` to point it at a different database.

`bb watch` reads the command's output through pipes so it can keep it, which means programs that only colour or animate their output on a real terminal print it plainly. It runs programs, not shell built-ins: for those, use `bb watch cmd /c ...` or `bb watch powershell -Command ...`. On Windows it finds `npm`, `yarn` and other `.cmd` programs the way the shell does. Ctrl-C handling is tested on Windows by setting the interrupt flag directly. A test that sends a real SIGINT exists for Linux and macOS but has not been run yet, and nobody has pressed a real Ctrl-C in a Windows terminal against it yet.

### Diagnose failed CI on pull requests (GitHub Action)

The `AnakinSkywalker0/blackbox` action reads the log of a failed workflow run and comments a plain-English diagnosis on its pull request. It posts **one comment per workflow** and updates it on re-runs, and if the workflow later passes it edits that comment to say so. If blackbox has nothing useful to say (it doesn't recognise the error, or there is no pull request), it posts nothing.

Copy [docs/ci/blackbox-diagnose.yml](docs/ci/blackbox-diagnose.yml) into your project's `.github/workflows/` and change `workflows: ["CI"]` to the name of the workflow you want diagnosed:

```yaml
name: blackbox diagnose
on:
  workflow_run:
    workflows: ["CI"]
    types: [completed]
permissions:
  actions: read
  pull-requests: write
jobs:
  diagnose:
    if: github.event.workflow_run.conclusion == 'failure' || github.event.workflow_run.conclusion == 'success'
    runs-on: ubuntu-latest
    steps:
      - uses: AnakinSkywalker0/blackbox@main
```

| Input | Default | What it does |
|---|---|---|
| `bb-version` | `latest` | `latest` or a version like `0.6.0`. It must be a release that includes `bb explain`; v0.5.1 does not, and the action warns and posts nothing |
| `bb-path` | | Use a `bb` you built yourself instead of downloading one |
| `dry-run` | `false` | `true` logs what would be posted (with the exact comment text) and posts nothing |
| `max-log-kb` | `256` | How much of the end of the failure log is read |

**Safe by design.** It is a separate `workflow_run` workflow, so it can comment on pull requests from forks without ever checking out or running their code; the log is only fed to `bb explain` as data. Log text only appears inside a code fence the log can't close, and only comments written by a bot and starting with the action's marker are ever edited. The download is checked against its published SHA-256. Every step is `continue-on-error`, the scripts always exit 0, and any problem (no `bb`, an unreadable log, a GitHub API error) posts nothing and leaves your build result alone. It does not comment on runs that have no pull request, such as pushes to a branch or runs from forks (GitHub doesn't link those to a PR).

**Checking it for real.** The script's decisions (create or update, same or changed, nothing to say, `bb` broken) are tested offline in `--print` mode. The calls to GitHub are not testable without GitHub, so the first time you use it: set `dry-run: "true"`, open a pull request that fails, and check the job log for `would CREATE a comment on PR #N` with a sensible diagnosis. Then remove `dry-run`, re-run the failed workflow, and confirm the same comment is updated rather than a second one added. This has not yet been done against a real repository.

The error diagnosis is pattern matching on the text, and says so: it names a cause only when it can point at the line that shows it, and otherwise says it doesn't recognise the error. Output is stored only for commands run through `bb watch`; a shell hook can record that a command failed but not what it printed. Stored output is cut to its last 64 KB.

---

## What `bb why` can explain

Each finding has a title, evidence, a confidence label (high / medium / low) and, when blackbox recognises the program, an actionable hint. Findings are ranked, most likely first.

| Cause | Triggers when | Notes |
|---|---|---|
| **A program hogging the CPU** | One program averaged **25%+** of total CPU | Up to two are reported. Programs with many processes are summed. |
| **CPU saturated by many programs** | Whole-machine CPU **85%+** and no single hog | Lists the top three contributors. |
| **Memory pressure** | Memory **90%+** full, or **80%+** full with **1 GB+** of swap in use **and the system actually paging memory out** | Names the largest memory user. Static swap size alone is not blamed: a machine can sit at 80% with swap allocated and be fine. Active paging is measured (Windows `Pages Output/sec`, Linux `pswpout`) and has to be 200+ pages/s for a few seconds. Where that can't be measured, the older memory-plus-swap test applies. |
| **CPU throttling** | CPU **60%+** busy while it runs at **75% or less** of its rated maximum speed | On Windows the speed is measured (the OS "% of Maximum Frequency" counter). Otherwise it is inferred from the best clock ever recorded. The cause is named when known: **heat** (85 C+), **Battery Saver**, or **battery power limits**, each with advice. |
| **Battery Saver / low battery** | Battery Saver on for half the window while the CPU was 30%+ busy, or a battery at 15% or less | Low confidence. Windows slows things down in both cases. |
| **Running very hot** | The hottest system sensor averaged **90 C+** and heat isn't already blamed for throttling | Low confidence. The sensor is a system thermal zone, which may not be the CPU core itself. |
| **GPU throttled** | GPU 50%+ busy and the driver reports a **heat**, **power cap** or hardware slowdown for half the window | NVIDIA only (needs the driver's NVML). Says whether it was heat or the power budget, and notes if you were on battery. |
| **GPU maxed out / very hot** | GPU load **90%+**, or GPU temperature **85 C+** | GPU load works on any GPU vendor on Windows. |
| **Short memory squeeze** | Memory **90%+** full for 10 seconds **with measured paging** while the whole window looked fine | Names the largest memory user then. Needs paging to be measured, so a machine that just sits nearly full without harm is not blamed. |
| **Heavy disk activity** | Total disk throughput **80 MB/s+**, **or** the disk busy **90%+** of the time for 5 seconds (what Task Manager shows as Disk %) | Names the program doing most of the I/O. The busy-time test means the same on a slow disk and a fast one, so a modest drive that is pinned still counts. |
| **Slow disk** | Disk requests averaged **50 ms+** (counting only seconds with disk use), or **4+** requests waiting | Catches a slow or failing disk that moves little data. Names the busiest program. |
| **Short CPU spike** | CPU averaged **95%+** for **5 consecutive seconds** while the whole window looked fine | Names the busiest program then, and the exact time to zoom in on. |
| **Brief disk stall** | A single disk request time of **300 ms+** that the average hides | Gives the time and the program doing the most I/O. |
| **Machine stalled** | A **5 to 60 second hole** in the recording | The recorder samples every second, so a hole means everything was stuck. A laptop that briefly slept looks the same. |

### Programs with specific advice

| Program | What blackbox says |
|---|---|
| `MsMpEng.exe` | Windows Defender real-time scanning. Add project/build folders under *Windows Security > Virus & threat protection > Exclusions*. |
| `SearchIndexer.exe` | Windows Search indexing. Usually settles on its own. |
| `TiWorker.exe` | Windows Update working in the background. |
| `OneDrive.exe` | OneDrive syncing. Pause it or move big working folders out. |
| `vmmem` | WSL2 or a virtual machine holding memory. Limit it in `.wslconfig`, or run `wsl --shutdown`. |

If nothing matches, `bb why` says so plainly instead of inventing a cause.

### Example

```
$ bb why "20s ago" --span 20s
Window: Thu 16:17:00 to Thu 16:17:20  (14 samples)

Most likely causes:

 1. [high] sh (3 processes) was using a large share of the CPU
      - averaged 64% of total CPU over the window
      - whole machine averaged 65% CPU
```

(That run was a deliberate test: a few busy loops started on a Linux machine to check that the recorder blames the right thing.)

A short burst that the whole window hides, found on Windows (also a deliberate test, 10 seconds of every core busy inside a quiet 2 minutes):

```
$ bb why now --span 2m
Most likely causes:

 1. [medium] A short CPU spike around 22:27:24
      - 22:27:22 to 22:27:26: CPU averaged 100%
      - the whole window averaged only 30%, so the burst is easy to miss
      - busiest then: powershell.exe (30 processes) at 80%
      > Run `bb why 22:27:24 --span 30s` to zoom in.
```

---

## Run it automatically at login

blackbox is only useful if it was running *before* the slowdown. One command sets everything up:

```
bb.exe install        (Windows)
./bb install          (Linux and macOS)
```

**Windows:** this copies `bb.exe` to `%LOCALAPPDATA%\blackbox\bin`, adds that folder to your PATH, starts recording in the background, and starts recording at every login. No admin rights needed. Open a new terminal afterwards and `bb` works anywhere.

| Command | What it does |
|---|---|
| `bb install` | Set up as above. `--no-autostart` skips start at login. `--no-start` leaves recording off until the next login (what the installer uses) |
| `bb start` / `bb stop` | Record in the background, or stop it |
| `bb uninstall` | Stop recording, remove start at login and the PATH entry. `--purge` also deletes your data |
| `bb update` | Install a newer release. See [`bb update`](#bb-update) |

Start at login uses the current user's `Run` registry entry, so it works on battery. A console window may flash for a moment at login while the recorder launches.

**Linux:** `bb install` copies `bb` to `~/.local/bin`, writes `~/.config/autostart/blackbox.desktop` (starts at the next desktop login), and starts recording. If `~/.local/bin` isn't on your PATH it tells you what to add. `bb uninstall` removes both. Headless servers have no desktop session to run the autostart entry; start it from your own service or `cron @reboot` with `bb start --quiet`.

**macOS:** `bb install` copies `bb` to `~/.local/bin`, writes a LaunchAgent to `~/Library/LaunchAgents/io.github.anakinskywalker0.blackbox.plist` that starts it at login, and starts recording. `bb uninstall` unloads and removes it.

---

## How much it costs

Measured by `bb bench` (your numbers will differ, so run `bb bench` yourself):

| Cost | Linux (small test machine) | Windows 11 laptop |
|---|---|---|
| Work per sample | about 2.7 ms average, 5 ms worst | about 20 ms average, 38 ms worst |
| CPU at 1 sample/second | about 0.3% of one core | about 2% of one core |
| Memory | about 5 MB resident | about 38 MB resident |

The Windows recorder runs at slightly above normal priority, so it keeps sampling while the CPU is pegged. That is exactly when the data matters most. It uses about 2% of one core, so other programs don't notice.

**Disk usage**, measured with a full day of synthetic data at the worst case of 24 program rows per sample:

| Data | Size |
|---|---|
| One day at full 1-second resolution | about 82 MB |
| One day after thinning to 1 sample per 10 s | about 10 MB |
| 7 days retained (1 full day + 6 thinned) | about 140 MB |

Data older than 24 hours is automatically thinned to one sample every 10 seconds, so older history is coarser but still answers "what happened Tuesday afternoon?". Real usage is typically lower than the worst case.

Thinning returns the space to the OS, so the file shrinks after the first day rather than staying at its peak.

---

## Where your data lives

| OS | Default database |
|---|---|
| Windows | `%LOCALAPPDATA%\blackbox\bb.db` |
| Linux | `$XDG_DATA_HOME/blackbox/bb.db`, or `~/.local/share/blackbox/bb.db` |

- Everything stays on your machine. blackbox makes **no network connections**, with one exception: `bb update`, which only runs when you type it. It asks GitHub for the latest release and downloads it. It sends no data about you or your machine (only a `bb/<version>` user agent).
- It records program **names** and resource numbers. It does not record window titles, file names, keystrokes or screen contents.
- If you use failed-command capture, it also stores the **command line**, the working folder, the exit code and (for `bb watch`) the tail of the command's output. **New in 0.6.0.** Before anything is saved, recognisable secrets are replaced with `[REDACTED]`: values of options and variables named like secrets (`--password`, `API_KEY=`, `$env:GITHUB_TOKEN = ...`), `Authorization`/`Cookie` headers, `curl -u user:pass`, passwords in URLs, private keys, and common token formats (GitHub, GitLab, Slack, OpenAI, Anthropic, Stripe, npm, PyPI, AWS, Google, Hugging Face, JWT). The same redaction applies to what `bb explain`, the MCP server and the GitHub Action show. It is pattern matching, so a secret with no recognisable name or shape can still be stored: treat the database as sensitive. Capture is off until you install the hook or run `bb watch`; `bb hook uninstall` turns it off again.
- To erase everything: delete the `bb.db` file (and the `bb.db-wal` / `bb.db-shm` files next to it) while `bb run` is stopped.

---

## Limits (read this)

blackbox is honest about what it can't see. Don't over-trust it.

- **Sensors vary by machine.** Run `bb sensors` to see what yours exposes. Anything unavailable is skipped, and a slowdown that needs it may come back as "no clear cause".
- **Temperature is one system sensor,** a thermal zone that Windows exposes without admin rights. On some machines that is not the CPU core, so real CPU heat can be missed. Reading the core temperature needs a kernel driver, which blackbox does not install.
- **GPU heat and throttle reasons are NVIDIA only** (via the driver's NVML). GPU load works on any vendor on Windows, but AMD and Intel GPUs get no temperature or throttle data yet. Only the first NVIDIA GPU is read.
- **Windows has the most sensors.** On Linux, battery, a thermal-zone temperature, swap-out rate and NVIDIA GPU load/temperature are read, but CPU speed percent and disk latency are not. On macOS only the basics are read (CPU, memory, disk throughput, programs), with no battery, temperature or GPU data. Rules that need a missing sensor simply don't fire.
- **Linux and macOS are newer.** They build, pass the tests, install and uninstall, and pass `bb selftest` on GitHub's real runners. The login autostart itself (the desktop entry and LaunchAgent) is created and checked, but has not been exercised by an actual desktop login. There is no macOS or Linux GPU/temperature coverage beyond what is listed above.
- **Throttling is measured on Windows** (the OS "% of Maximum Frequency" counter). Elsewhere it is inferred from clock speed against the best clock in your own recording, so a brand-new database has a weak baseline. The *cause* (heat, Battery Saver, battery limits) is a best guess from the other sensors.
- **Only top programs are stored** (top 5 per category per second). A slowdown caused by hundreds of tiny processes may not name a culprit.
- **Spikes need to last.** CPU bursts shorter than 5 seconds, and disk stalls that don't show up as a long request time, can still be averaged away. Use a shorter `--span`. Samples older than 24 hours are 10 seconds apart, so spike and stall detection only works on recent data.
- **Thresholds are educated guesses**, not tuned on lots of real machines. Expect some wrong or missing explanations at first. Run `bb selftest` to see how it does on yours, and use `bb feedback` to record when it's wrong.
- **Updates are checked against GitHub, not signed.** `bb update` verifies the download against the checksum published with the release, which catches corruption and tampering in transit. It does not prove who built the release: that rests on trusting the GitHub account. The Windows executable is not code-signed yet, so SmartScreen may warn on first run.
- **Without administrator rights**, Windows may hide details for some protected system processes. They can show lower numbers than reality.
- **Verified so far:** over 160 automated tests, and `bb selftest`, which causes real slowdowns. On a Windows 11 laptop it detected 4 of 4 induced slowdowns (CPU hog, CPU burst, heavy disk, memory pressure), with no false alarms, across repeated runs. Repeating it also exposed a flaw: a memory test that only filled RAM was sometimes missed, because Windows copes by compressing memory and nothing was actually slow. The test now forces real paging, and the rules gained a short-squeeze check that needs measured paging. On clean GitHub runners for Windows, Linux and macOS, it detected 3 of 3 (CPU hog, burst, disk). Its first run found a real flaw, a chronic false "memory pressure" on a machine that was merely at 81% with swap allocated, which is now fixed by requiring measured paging. **Not verified end to end:** heat, GPU throttle and battery causes (the sensors are read correctly, but no real slowdown of those kinds has been induced), a genuinely slow disk (a fast NVMe never got slow enough), and machine stalls.

---

## Troubleshooting

**`bb why` says "Nothing was recorded then."**
The recorder wasn't running at that time. Check with `bb status`; it shows the time range actually covered.

**`bb why` says "No clear cause."**
CPU, memory, disk, GPU, heat and power all looked normal in that window. Try a shorter or different `--span`, or the slowdown was something blackbox can't see yet (network, or a sensor that `bb sensors` shows as unavailable).

**`bb status` says the recorder doesn't seem to be running.**
The last sample is more than 30 seconds old. Start it with `bb start`.

**The build fails on Windows with a linker error.**
Install the Visual Studio Build Tools "Desktop development with C++" workload and open a new terminal.

**Clock speed shows 0 MHz.**
Some systems don't expose it. Throttling detection is silently skipped then.

**I want to use a different database.**
Pass `--db D:\somewhere\bb.db` to every command, including `run`.

---

## Project layout and tests

```
blackbox/
  Cargo.toml            workspace
  bb-core/              the engine (library)
    src/sampler.rs      reads CPU, memory, disk and per-program usage
    src/sensors.rs      battery, temperature, GPU and disk-latency readings
    src/store.rs        compact SQLite storage, pruning, thinning
    src/rules.rs        the "why" engine: data in, ranked causes out
    src/timeparse.rs    parses "15:40", "10m ago", ...
    src/blame.rs        long-term cost per program (heat, battery, CPU)
    src/model.rs        shared data types
  bb-cli/               the `bb` command-line program
    src/main.rs         commands
    src/install.rs      start/stop, install/uninstall
    src/update.rs       bb update (the only code that uses the network)
    src/selftest.rs     bb selftest: causes real slowdowns and checks the explanations
    src/fix.rs          bb fix: reversible fixes with before/after measurement
    src/blame.rs        bb blame output
  bb-gui/               the desktop window (egui)
    src/main.rs         tabs, charts and the background loader
    src/logic.rs        chart data and gap handling, unit-tested without a window
  install.ps1           one-line Windows installer script
  install.sh            one-line Linux/macOS installer script
  installer/            Inno Setup script for the Windows installer
  packaging/winget/     winget manifest generator and publishing notes
```

Run the tests:

```
cargo test
```

The rule engine is tested by feeding it synthetic slowdowns (a CPU hog, Defender scanning, memory exhaustion, throttling from heat or battery, a maxed-out or throttled GPU, a slow disk, short spikes and stalls, a healthy machine) and checking it names the right cause, and nothing on a healthy one.

Measure the storage footprint yourself:

```
cargo test --release -p bb-core size_of -- --ignored --nocapture
```

**Adding or tuning a rule:** the thresholds live in `Thresholds` in `bb-core/src/rules.rs`, and each rule is a pure function of a recorded window, so you can add a test that builds a fake slowdown and asserts what `analyze` reports.

---

## Roadmap

| Version | Planned |
|---|---|
| **v0.1** | Recorder, compact storage, `why`/`top`/`status`/`bench`, five causes, automated tests |
| **v0.2** | Battery and power, temperature, GPU, disk latency, short-spike and stall detection, one-command `install`, background `start`/`stop`, `bb sensors` |
| **v0.4** | `bb selftest` (causes real slowdowns, reports "detected N of M" and false alarms), measured paging for memory pressure, `bb feedback`, Linux and macOS install/update, macOS and Linux CI, one-line install scripts, fixed latest-download links |
| **v0.5** (now) | `bb blame`, `bb fix`, the desktop window redesigned as a status page |
| **Next** | See [ROADMAP.md](ROADMAP.md): Windows Event Log correlation, network and per-program GPU, an HTML report, tray notifications, winget and code signing |

---

## License

MIT



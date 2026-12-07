"""Build a synthetic blackbox recorder database for testing storage behaviour.

The schema matches bb-core/src/store.rs (user_version 5). Samples are written at the
recorder's real rate (one per second), and the recorder's thinning is applied once per
simulated hour: rows older than 24 h are cut to one every 10 s.

Scenarios:
  steady      a week of recording, thinned the way the recorder does it
  after-wipe  the same week, then everything but the newest hour deleted at once,
              which is what a large retention cut leaves behind

The data is made up. Process names are generic, so the file is safe to share.

Usage:
  python -I make_test_db.py OUT.db [--days 7] [--procs 9] [--vacuum none|incremental]
                                   [--scenario steady|after-wipe] [--seed 1]
"""

import argparse
import os
import random
import sqlite3
import time

FULL_RES_SECS = 24 * 3600   # same as bb-core/src/store.rs
THIN_STEP_SECS = 10         # same as bb-core/src/store.rs
START_TS = 1_794_000_000    # an arbitrary fixed start, so runs are repeatable

SCHEMA = """
CREATE TABLE samples (
    ts INTEGER PRIMARY KEY,
    cpu INTEGER NOT NULL, mem_used INTEGER NOT NULL, mem_total INTEGER NOT NULL,
    swap_used INTEGER NOT NULL, mhz INTEGER NOT NULL, disk INTEGER NOT NULL,
    ac INTEGER, batt INTEGER, saver INTEGER, temp INTEGER, fpct INTEGER, gpu INTEGER,
    gtemp INTEGER, gthr INTEGER, dq INTEGER, dlat INTEGER, pgo INTEGER, dbusy INTEGER,
    cpuw INTEGER
);
CREATE TABLE procs (
    ts INTEGER NOT NULL, name TEXT NOT NULL, n INTEGER NOT NULL, cpu INTEGER NOT NULL,
    disk INTEGER NOT NULL, mem INTEGER NOT NULL,
    PRIMARY KEY (ts, name)
) WITHOUT ROWID;
CREATE TABLE why_log (
    id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, from_ts INTEGER NOT NULL,
    to_ts INTEGER NOT NULL, titles TEXT NOT NULL, version TEXT NOT NULL,
    verdict TEXT, note TEXT
);
CREATE TABLE failures (
    id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, command TEXT NOT NULL,
    exit_code INTEGER NOT NULL, cwd TEXT, output TEXT, duration_ms INTEGER
);
CREATE INDEX failures_ts ON failures(ts);
PRAGMA user_version = 5;
"""

PROGRAMS = [
    "browser.exe", "editor.exe", "compiler.exe", "linker.exe", "terminal.exe",
    "svchost.exe", "explorer.exe", "search.exe", "antivirus.exe", "updater.exe",
    "music.exe", "chat.exe", "game.exe", "indexer.exe", "backup.exe", "dwm.exe",
]


def sample_row(ts, rng):
    busy = rng.random() < 0.1
    return (
        ts,
        rng.randint(400, 950) if busy else rng.randint(20, 300),  # cpu %x10
        rng.randint(7000, 15000), 16084, rng.randint(0, 6000),   # mem, total, swap MiB
        rng.randint(1800, 4700), rng.randint(0, 80000),           # mhz, disk KiB/s
        1, rng.randint(20, 100), 0, rng.randint(450, 900),        # ac, batt, saver, temp
        rng.randint(500, 1000), rng.randint(0, 1000), rng.randint(400, 850), 0,
        rng.randint(0, 5), rng.randint(1, 30), rng.randint(0, 50), rng.randint(0, 1000),
        rng.randint(50, 450),
    )


def proc_rows(ts, rng, count):
    for name in rng.sample(PROGRAMS, count):
        yield (ts, name, rng.randint(1, 30), rng.randint(0, 500),
               rng.randint(0, 20000), rng.randint(20, 3000))


def thin(conn, newest):
    thin_before = newest - FULL_RES_SECS
    conn.execute("DELETE FROM samples WHERE ts < ? AND ts % ? != 0", (thin_before, THIN_STEP_SECS))
    conn.execute("DELETE FROM procs WHERE ts < ? AND ts % ? != 0", (thin_before, THIN_STEP_SECS))


def build(path, days, procs, vacuum, scenario, seed):
    for suffix in ("", "-wal", "-shm"):
        if os.path.exists(path + suffix):
            os.remove(path + suffix)
    rng = random.Random(seed)
    conn = sqlite3.connect(path, isolation_level=None)
    # Order matters: auto_vacuum only sticks if it is set before any table exists.
    conn.execute(f"PRAGMA auto_vacuum = {'INCREMENTAL' if vacuum == 'incremental' else 'NONE'}")
    conn.execute("PRAGMA journal_mode = WAL")
    conn.execute("PRAGMA synchronous = NORMAL")
    conn.executescript(SCHEMA)

    end = START_TS + days * 86400
    hour = 3600
    for block in range(START_TS, end, hour):
        conn.execute("BEGIN")
        for ts in range(block, min(block + hour, end)):
            conn.execute("INSERT INTO samples VALUES (" + ",".join("?" * 20) + ")", sample_row(ts, rng))
            conn.executemany("INSERT INTO procs VALUES (?,?,?,?,?,?)", proc_rows(ts, rng, procs))
        thin(conn, min(block + hour, end) - 1)
        conn.execute("COMMIT")

    if scenario == "after-wipe":
        keep_from = end - hour
        conn.execute("DELETE FROM samples WHERE ts < ?", (keep_from,))
        conn.execute("DELETE FROM procs WHERE ts < ?", (keep_from,))

    conn.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    conn.close()


def report(path):
    conn = sqlite3.connect(path)
    q = lambda sql: conn.execute(sql).fetchone()[0]
    pages, free, size = q("PRAGMA page_count"), q("PRAGMA freelist_count"), q("PRAGMA page_size")
    print(f"{path}")
    print(f"  file {os.path.getsize(path) / 1e6:.1f} MB, auto_vacuum {q('PRAGMA auto_vacuum')}, "
          f"pages {pages}, free {free} ({100 * free / pages:.0f}%), page size {size}")
    print(f"  samples {q('SELECT COUNT(*) FROM samples')}, procs {q('SELECT COUNT(*) FROM procs')}")
    conn.close()


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("out")
    ap.add_argument("--days", type=int, default=7)
    ap.add_argument("--procs", type=int, default=9, help="programs stored per second")
    ap.add_argument("--vacuum", choices=["none", "incremental"], default="none")
    ap.add_argument("--scenario", choices=["steady", "after-wipe"], default="steady")
    ap.add_argument("--seed", type=int, default=1)
    a = ap.parse_args()
    t = time.perf_counter()
    build(a.out, a.days, a.procs, a.vacuum, a.scenario, a.seed)
    print(f"built in {time.perf_counter() - t:.0f} s")
    report(a.out)

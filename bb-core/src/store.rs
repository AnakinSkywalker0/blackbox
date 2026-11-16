//! Compact SQLite storage: insert, window queries, pruning and thinning.

use crate::failure::{tail_utf8, Failure, MAX_OUTPUT_BYTES};
use crate::model::{ProcRow, Sample, Sensors};
use crate::redact::redact;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};

/// Samples older than this are thinned to one per `THIN_STEP_SECS`.
pub const FULL_RES_SECS: i64 = 24 * 3600;
pub const THIN_STEP_SECS: i64 = 10;

/// Nullable columns added in schema v1. NULL means the sensor was unavailable.
/// Scaled integers keep rows small: temps, gpu and frequency x10, queue x100.
const SENSOR_COLUMNS: [&str; 13] =
    ["ac", "batt", "saver", "temp", "fpct", "gpu", "gtemp", "gthr", "dq", "dlat", "pgo", "dbusy", "cpuw"];

fn scaled(v: Option<f32>, k: f32) -> Option<i64> {
    v.map(|x| (x * k).round() as i64)
}

fn unscaled(v: Option<i64>, k: f32) -> Option<f32> {
    v.map(|x| x as f32 / k)
}

/// One recorded `bb why` answer and, once the user gives it, the verdict on it.
#[derive(Debug, Clone, PartialEq)]
pub struct WhyLog {
    pub id: i64,
    pub ts: i64,
    pub from_ts: i64,
    pub to_ts: i64,
    /// Finding titles, best first. Empty means "no clear cause".
    pub titles: Vec<String>,
    pub version: String,
    pub verdict: Option<String>,
    pub note: Option<String>,
}

pub struct Store {
    conn: Connection,
}

#[derive(Debug, Clone, Copy)]
pub struct Stats {
    pub samples: u64,
    pub first_ts: Option<i64>,
    pub last_ts: Option<i64>,
    pub best_mhz: u32,
}

/// Default database location for this OS.
pub fn default_db_path() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    };
    base.unwrap_or_else(|| PathBuf::from("."))
        .join("blackbox")
        .join("bb.db")
}

impl Store {
    pub fn open(path: &Path) -> rusqlite::Result<Store> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        Self::init(Connection::open(path)?)
    }

    /// Opens an existing database for reading only: nothing is created, migrated or
    /// written, and SQLite itself refuses writes. For tools (the MCP server) that must
    /// never change the recording. Fails if the file doesn't exist.
    pub fn open_read_only(path: &Path) -> rusqlite::Result<Store> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA query_only = ON")?;
        Ok(Store { conn })
    }

    /// SQLite's own consistency check: "ok" when the file is sound.
    pub fn integrity_check(&self) -> rusqlite::Result<String> {
        self.conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))
    }

    /// Whether this database has the failures table (databases written by older
    /// versions don't until a newer `bb` opens them).
    pub fn has_failures(&self) -> rusqlite::Result<bool> {
        self.conn
            .query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'failures'", [], |_| Ok(()))
            .optional()
            .map(|r| r.is_some())
    }

    pub fn open_in_memory() -> rusqlite::Result<Store> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> rusqlite::Result<Store> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        // Must come before the first write: it only takes effect on a brand-new database.
        conn.execute_batch("PRAGMA auto_vacuum=INCREMENTAL")?;
        // journal_mode returns a row, so query it rather than execute it.
        let _: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        conn.execute_batch(
            "PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS samples (
                 ts INTEGER PRIMARY KEY,
                 cpu INTEGER NOT NULL,      -- percent x10
                 mem_used INTEGER NOT NULL, -- MiB
                 mem_total INTEGER NOT NULL,-- MiB
                 swap_used INTEGER NOT NULL,-- MiB
                 mhz INTEGER NOT NULL,
                 disk INTEGER NOT NULL      -- KiB/s
             );
             CREATE TABLE IF NOT EXISTS procs (
                 ts INTEGER NOT NULL,
                 name TEXT NOT NULL,
                 n INTEGER NOT NULL,
                 cpu INTEGER NOT NULL,      -- percent x10
                 disk INTEGER NOT NULL,     -- KiB/s
                 mem INTEGER NOT NULL,      -- MiB
                 PRIMARY KEY (ts, name)
             ) WITHOUT ROWID;
             -- Every `bb why` result, so the user can say whether it was right.
             CREATE TABLE IF NOT EXISTS why_log (
                 id INTEGER PRIMARY KEY,
                 ts INTEGER NOT NULL,
                 from_ts INTEGER NOT NULL,
                 to_ts INTEGER NOT NULL,
                 titles TEXT NOT NULL,   -- one finding title per line, best first
                 version TEXT NOT NULL,
                 verdict TEXT,           -- right | partly | wrong
                 note TEXT
             );",
        )?;
        Self::migrate(&conn)?;
        Ok(Store { conn })
    }

    /// Adds sensor columns to databases created by older versions.
    fn migrate(conn: &Connection) -> rusqlite::Result<()> {
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < 4 {
            let have: Vec<String> = conn
                .prepare("SELECT name FROM pragma_table_info('samples')")?
                .query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            for col in SENSOR_COLUMNS {
                if !have.iter().any(|h| h == col) {
                    conn.execute_batch(&format!("ALTER TABLE samples ADD COLUMN {col} INTEGER"))?;
                }
            }
            conn.execute_batch("PRAGMA user_version = 4")?;
        }
        if version < 5 {
            // Failed commands, recorded by the shell hook and `bb watch`.
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS failures (
                     id INTEGER PRIMARY KEY,
                     ts INTEGER NOT NULL,
                     command TEXT NOT NULL,
                     exit_code INTEGER NOT NULL,
                     cwd TEXT,
                     output TEXT,           -- tail of what it printed, when captured
                     duration_ms INTEGER
                 );
                 CREATE INDEX IF NOT EXISTS failures_ts ON failures(ts);
                 PRAGMA user_version = 5;",
            )?;
        }
        Ok(())
    }

    /// Records a failed command and returns its id. The output is cut to its tail, and
    /// secrets in the command line and output are redacted before anything is written:
    /// this is the only way failures get into the database.
    pub fn insert_failure(&self, f: &Failure) -> rusqlite::Result<i64> {
        let command = redact(&f.command);
        let output = f.output.as_deref().map(|o| redact(tail_utf8(o, MAX_OUTPUT_BYTES)));
        self.conn.execute(
            "INSERT INTO failures (ts, command, exit_code, cwd, output, duration_ms) VALUES (?1,?2,?3,?4,?5,?6)",
            params![f.ts, command, f.exit_code, f.cwd, output, f.duration_ms],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    fn failure_from_row(r: &rusqlite::Row) -> rusqlite::Result<Failure> {
        Ok(Failure {
            id: r.get(0)?,
            ts: r.get(1)?,
            command: r.get(2)?,
            exit_code: r.get(3)?,
            cwd: r.get(4)?,
            output: r.get(5)?,
            duration_ms: r.get(6)?,
        })
    }

    const FAILURE_COLS: &'static str = "id, ts, command, exit_code, cwd, output, duration_ms";

    /// Failures with `from <= ts <= to`, oldest first.
    pub fn failures_between(&self, from: i64, to: i64) -> rusqlite::Result<Vec<Failure>> {
        let sql = format!("SELECT {} FROM failures WHERE ts BETWEEN ?1 AND ?2 ORDER BY ts, id", Self::FAILURE_COLS);
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([from, to], Self::failure_from_row)?;
        rows.collect()
    }

    pub fn failure(&self, id: i64) -> rusqlite::Result<Option<Failure>> {
        let sql = format!("SELECT {} FROM failures WHERE id = ?1", Self::FAILURE_COLS);
        self.conn.query_row(&sql, [id], Self::failure_from_row).optional()
    }

    /// The newest `limit` failures, newest first.
    pub fn recent_failures(&self, limit: u32) -> rusqlite::Result<Vec<Failure>> {
        let sql = format!("SELECT {} FROM failures ORDER BY ts DESC, id DESC LIMIT ?1", Self::FAILURE_COLS);
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([limit], Self::failure_from_row)?;
        rows.collect()
    }

    pub fn insert(&mut self, s: &Sample) -> rusqlite::Result<()> {
        self.insert_many(std::slice::from_ref(s))
    }

    /// Inserts several samples in one transaction.
    pub fn insert_many(&mut self, samples: &[Sample]) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        for s in samples {
            Self::insert_in(&tx, s)?;
        }
        tx.commit()
    }

    fn insert_in(tx: &rusqlite::Transaction, s: &Sample) -> rusqlite::Result<()> {
        const MIB: u64 = 1024 * 1024;
        let x = &s.sensors;
        tx.execute(
            "INSERT OR REPLACE INTO samples
             (ts,cpu,mem_used,mem_total,swap_used,mhz,disk,ac,batt,saver,temp,fpct,gpu,gtemp,gthr,dq,dlat,pgo,dbusy,cpuw)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20)",
            params![
                s.ts,
                (s.cpu_pct * 10.0).round() as i64,
                (s.mem_used / MIB) as i64,
                (s.mem_total / MIB) as i64,
                (s.swap_used / MIB) as i64,
                s.clock_mhz as i64,
                (s.disk_bps / 1024) as i64,
                x.on_ac.map(i64::from),
                x.battery_pct.map(i64::from),
                x.battery_saver.map(i64::from),
                scaled(x.temp_c, 10.0),
                scaled(x.freq_pct, 10.0),
                scaled(x.gpu_pct, 10.0),
                scaled(x.gpu_temp_c, 10.0),
                x.gpu_throttle.map(i64::from),
                scaled(x.disk_queue, 100.0),
                scaled(x.disk_latency_ms, 10.0),
                scaled(x.page_out, 1.0),
                scaled(x.disk_busy, 10.0),
                scaled(x.cpu_power_w, 10.0),
            ],
        )?;
        {
            let mut st = tx.prepare_cached(
                "INSERT OR REPLACE INTO procs VALUES (?1,?2,?3,?4,?5,?6)",
            )?;
            for p in &s.procs {
                st.execute(params![
                    s.ts,
                    p.name,
                    p.count as i64,
                    (p.cpu_pct * 10.0).round() as i64,
                    (p.disk_bps / 1024) as i64,
                    (p.mem_bytes / MIB) as i64
                ])?;
            }
        }
        Ok(())
    }

    /// All samples with `from <= ts <= to`, oldest first, with their programs.
    pub fn window(&self, from: i64, to: i64) -> rusqlite::Result<Vec<Sample>> {
        self.load(from, to, true)
    }

    /// Like `window`, but without the per-program rows. Much cheaper for long ranges that
    /// are only being charted; the rule engine can't name a culprit from these.
    pub fn window_light(&self, from: i64, to: i64) -> rusqlite::Result<Vec<Sample>> {
        self.load(from, to, false)
    }

    fn load(&self, from: i64, to: i64, with_procs: bool) -> rusqlite::Result<Vec<Sample>> {
        const MIB: u64 = 1024 * 1024;
        let mut st = self.conn.prepare_cached(
            "SELECT ts,cpu,mem_used,mem_total,swap_used,mhz,disk,
                    ac,batt,saver,temp,fpct,gpu,gtemp,gthr,dq,dlat,pgo,dbusy,cpuw FROM samples
             WHERE ts BETWEEN ?1 AND ?2 ORDER BY ts",
        )?;
        let mut out: Vec<Sample> = st
            .query_map(params![from, to], |r| {
                Ok(Sample {
                    ts: r.get(0)?,
                    cpu_pct: r.get::<_, i64>(1)? as f32 / 10.0,
                    mem_used: r.get::<_, i64>(2)? as u64 * MIB,
                    mem_total: r.get::<_, i64>(3)? as u64 * MIB,
                    swap_used: r.get::<_, i64>(4)? as u64 * MIB,
                    clock_mhz: r.get::<_, i64>(5)? as u32,
                    disk_bps: r.get::<_, i64>(6)? as u64 * 1024,
                    sensors: Sensors {
                        on_ac: r.get::<_, Option<i64>>(7)?.map(|v| v != 0),
                        battery_pct: r.get::<_, Option<i64>>(8)?.map(|v| v as u8),
                        battery_saver: r.get::<_, Option<i64>>(9)?.map(|v| v != 0),
                        temp_c: unscaled(r.get(10)?, 10.0),
                        freq_pct: unscaled(r.get(11)?, 10.0),
                        gpu_pct: unscaled(r.get(12)?, 10.0),
                        gpu_temp_c: unscaled(r.get(13)?, 10.0),
                        gpu_throttle: r.get::<_, Option<i64>>(14)?.map(|v| v as u8),
                        disk_queue: unscaled(r.get(15)?, 100.0),
                        disk_latency_ms: unscaled(r.get(16)?, 10.0),
                        page_out: unscaled(r.get(17)?, 1.0),
                        disk_busy: unscaled(r.get(18)?, 10.0),
                        cpu_power_w: unscaled(r.get(19)?, 10.0),
                    },
                    procs: Vec::new(),
                })
            })?
            .collect::<Result<_, _>>()?;
        if !with_procs {
            return Ok(out);
        }

        let mut ps = self.conn.prepare_cached(
            "SELECT ts,name,n,cpu,disk,mem FROM procs WHERE ts BETWEEN ?1 AND ?2 ORDER BY ts",
        )?;
        let mut rows = ps.query(params![from, to])?;
        let mut i = 0;
        while let Some(r) = rows.next()? {
            let ts: i64 = r.get(0)?;
            while i < out.len() && out[i].ts < ts {
                i += 1;
            }
            if i < out.len() && out[i].ts == ts {
                out[i].procs.push(ProcRow {
                    name: r.get(1)?,
                    count: r.get::<_, i64>(2)? as u32,
                    cpu_pct: r.get::<_, i64>(3)? as f32 / 10.0,
                    disk_bps: r.get::<_, i64>(4)? as u64 * 1024,
                    mem_bytes: r.get::<_, i64>(5)? as u64 * MIB,
                });
            }
        }
        Ok(out)
    }

    pub fn log_why(&self, ts: i64, from: i64, to: i64, titles: &[String], version: &str) -> rusqlite::Result<i64> {
        self.conn.execute(
            "INSERT INTO why_log (ts, from_ts, to_ts, titles, version) VALUES (?1,?2,?3,?4,?5)",
            params![ts, from, to, titles.join("\n"), version],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Records a verdict on the most recent `bb why`. Returns it, or None if there is none.
    pub fn set_verdict(&self, verdict: &str, note: Option<&str>) -> rusqlite::Result<Option<WhyLog>> {
        let id: Option<i64> = self.conn.query_row("SELECT MAX(id) FROM why_log", [], |r| r.get(0))?;
        let Some(id) = id else { return Ok(None) };
        self.conn.execute("UPDATE why_log SET verdict=?1, note=?2 WHERE id=?3", params![verdict, note, id])?;
        Ok(self.why_log()?.into_iter().find(|w| w.id == id))
    }

    pub fn why_log(&self) -> rusqlite::Result<Vec<WhyLog>> {
        let mut st = self.conn.prepare("SELECT id,ts,from_ts,to_ts,titles,version,verdict,note FROM why_log ORDER BY id")?;
        let rows = st.query_map([], |r| {
            let titles: String = r.get(4)?;
            Ok(WhyLog {
                id: r.get(0)?,
                ts: r.get(1)?,
                from_ts: r.get(2)?,
                to_ts: r.get(3)?,
                titles: titles.lines().map(str::to_string).collect(),
                version: r.get(5)?,
                verdict: r.get(6)?,
                note: r.get(7)?,
            })
        })?;
        rows.collect()
    }

    /// Highest clock speed ever recorded, the baseline for throttling detection.
    pub fn best_mhz(&self) -> rusqlite::Result<u32> {
        let v: Option<i64> = self
            .conn
            .query_row("SELECT MAX(mhz) FROM samples", [], |r| r.get(0))
            .optional()?
            .flatten();
        Ok(v.unwrap_or(0) as u32)
    }

    pub fn stats(&self) -> rusqlite::Result<Stats> {
        let (n, first, last): (i64, Option<i64>, Option<i64>) = self.conn.query_row(
            "SELECT COUNT(*), MIN(ts), MAX(ts) FROM samples",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        Ok(Stats {
            samples: n as u64,
            first_ts: first,
            last_ts: last,
            best_mhz: self.best_mhz()?,
        })
    }

    /// Deletes data older than `retention_days`, and thins data older than 24h.
    /// Returns the number of samples removed.
    ///
    /// Both limits count back from the newest *recorded* sample (never from after
    /// `now`), not from the wall clock. A machine that was off for 8 days must not
    /// lose its history the moment the recorder starts again.
    pub fn maintain(&mut self, now: i64, retention_days: u32) -> rusqlite::Result<usize> {
        let tx = self.conn.transaction()?;
        // Failures keep the same rule, counted from the newest failure, so a quiet spell
        // never empties them.
        tx.execute(
            "DELETE FROM failures WHERE ts < (SELECT MAX(ts) FROM failures) - ?1",
            [retention_days as i64 * 86400],
        )?;
        let newest: Option<i64> = tx.query_row("SELECT MAX(ts) FROM samples", [], |r| r.get(0))?;
        let Some(newest) = newest else {
            tx.commit()?;
            return Ok(0);
        };
        let anchor = newest.min(now);
        let cutoff = anchor - retention_days as i64 * 86400;
        let thin_before = anchor - FULL_RES_SECS;
        let mut removed = 0;
        removed += tx.execute("DELETE FROM samples WHERE ts < ?1", [cutoff])?;
        tx.execute("DELETE FROM procs WHERE ts < ?1", [cutoff])?;
        removed += tx.execute(
            "DELETE FROM samples WHERE ts < ?1 AND ts % ?2 != 0",
            params![thin_before, THIN_STEP_SECS],
        )?;
        tx.execute(
            "DELETE FROM procs WHERE ts < ?1 AND ts % ?2 != 0",
            params![thin_before, THIN_STEP_SECS],
        )?;
        tx.commit()?;
        if removed > 0 {
            // Hand deleted pages back to the OS so the file really shrinks.
            // Each step frees a page, so the rows have to be consumed.
            let mut st = self.conn.prepare("PRAGMA incremental_vacuum")?;
            let mut rows = st.query([])?;
            while rows.next()?.is_some() {}
        }
        Ok(removed)
    }

    /// Checkpoints the WAL into the main file. Call when idle or shutting down.
    pub fn compact(&self) -> rusqlite::Result<()> {
        self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_in_failed_commands_and_their_output_never_reach_the_database() {
        let s = Store::open_in_memory().unwrap();
        let f = Failure {
            id: 0,
            ts: 1,
            command: "curl -H \"Authorization: Bearer s3cr3t-value\" https://bob:pw123@example.com".into(),
            exit_code: 22,
            cwd: None,
            output: Some("using token ghp_16C7e42F292c6912E7710c838347Ae178B4a
error: 401 Unauthorized
".into()),
            duration_ms: None,
        };
        let id = s.insert_failure(&f).unwrap();
        let raw: (String, String) = s.conn.query_row("SELECT command, output FROM failures WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        for secret in ["s3cr3t-value", "pw123", "ghp_16C7e42F"] {
            assert!(!raw.0.contains(secret) && !raw.1.contains(secret), "{secret} was stored: {raw:?}");
        }
        assert!(raw.0.starts_with("curl -H") && raw.1.contains("401 Unauthorized"), "the rest is kept: {raw:?}");
    }

    fn sample(ts: i64) -> Sample {
        Sample {
            ts,
            cpu_pct: 42.5,
            mem_used: 8 << 30,
            mem_total: 16 << 30,
            swap_used: 512 << 20,
            clock_mhz: 3200,
            disk_bps: 5 << 20,
            sensors: Sensors {
                on_ac: Some(false),
                battery_pct: Some(61),
                battery_saver: Some(true),
                temp_c: Some(71.5),
                freq_pct: Some(63.0),
                gpu_pct: Some(88.5),
                gpu_temp_c: Some(79.0),
                gpu_throttle: Some(3),
                disk_queue: Some(1.25),
                disk_latency_ms: Some(12.5),
                page_out: Some(1200.0),
                disk_busy: Some(87.5),
                cpu_power_w: Some(54.5),
            },
            procs: vec![ProcRow {
                name: "chrome.exe".into(),
                count: 30,
                cpu_pct: 20.0,
                disk_bps: 1 << 20,
                mem_bytes: 2 << 30,
            }],
        }
    }

    #[test]
    fn roundtrip() {
        let mut s = Store::open_in_memory().unwrap();
        s.insert(&sample(1000)).unwrap();
        s.insert(&sample(1001)).unwrap();
        let w = s.window(1000, 1001).unwrap();
        assert_eq!(w.len(), 2);
        assert_eq!(w[0], sample(1000));
        assert_eq!(s.best_mhz().unwrap(), 3200);
        let st = s.stats().unwrap();
        assert_eq!((st.samples, st.first_ts, st.last_ts), (2, Some(1000), Some(1001)));
    }

    #[test]
    fn light_window_has_samples_but_no_programs() {
        let mut s = Store::open_in_memory().unwrap();
        s.insert(&sample(10)).unwrap();
        let light = s.window_light(10, 10).unwrap();
        let full = s.window(10, 10).unwrap();
        assert_eq!(light.len(), 1);
        assert!(light[0].procs.is_empty());
        assert_eq!(full[0].procs.len(), 1);
        assert_eq!((light[0].cpu_pct, light[0].sensors.clone()), (full[0].cpu_pct, full[0].sensors.clone()));
    }

    #[test]
    fn window_bounds() {
        let mut s = Store::open_in_memory().unwrap();
        for t in 0..10 {
            s.insert(&sample(t)).unwrap();
        }
        assert_eq!(s.window(3, 5).unwrap().len(), 3);
        assert!(s.window(100, 200).unwrap().is_empty());
    }

    #[test]
    fn prune_and_thin() {
        let mut s = Store::open_in_memory().unwrap();
        let now = 10 * 86400;
        // Day 1 old: 100 consecutive samples. Fresh: 100 samples. Expired: 20.
        for t in 0..100 {
            s.insert(&sample(now - 2 * 86400 + t)).unwrap();
            s.insert(&sample(now - 100 + t)).unwrap();
        }
        for t in 0..20 {
            s.insert(&sample(now - 9 * 86400 + t)).unwrap();
        }
        s.maintain(now, 7).unwrap();
        // Expired gone, old thinned to every 10th (10 left), fresh intact.
        assert_eq!(s.window(now - 9 * 86400, now - 9 * 86400 + 20).unwrap().len(), 0);
        assert_eq!(s.window(now - 2 * 86400, now - 2 * 86400 + 100).unwrap().len(), 10);
        assert_eq!(s.window(now - 100, now).unwrap().len(), 100);
        // Programs are thinned along with their samples.
        let old = s.window(now - 2 * 86400, now - 2 * 86400 + 100).unwrap();
        assert!(old.iter().all(|x| x.procs.len() == 1));
    }

    #[test]
    fn upgrades_a_v2_database_by_adding_only_the_missing_column() {
        let path = std::env::temp_dir().join(format!("bb-migrate-v2-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE samples (ts INTEGER PRIMARY KEY, cpu INTEGER NOT NULL, mem_used INTEGER NOT NULL,
                    mem_total INTEGER NOT NULL, swap_used INTEGER NOT NULL, mhz INTEGER NOT NULL, disk INTEGER NOT NULL,
                    ac INTEGER, batt INTEGER, saver INTEGER, temp INTEGER, fpct INTEGER, gpu INTEGER, gtemp INTEGER,
                    gthr INTEGER, dq INTEGER, dlat INTEGER, pgo INTEGER);
                 INSERT INTO samples (ts,cpu,mem_used,mem_total,swap_used,mhz,disk,pgo) VALUES (7, 100, 1, 2, 0, 3000, 0, 55);
                 PRAGMA user_version = 2;",
            )
            .unwrap();
        }
        let st = Store::open(&path).unwrap();
        let w = st.window(7, 7).unwrap().remove(0);
        assert_eq!(w.sensors.page_out, Some(55.0));
        assert_eq!(w.sensors.disk_busy, None);
        drop(st);
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
        }
    }

    #[test]
    fn why_log_roundtrip_and_verdict_goes_to_the_latest() {
        let st = Store::open_in_memory().unwrap();
        assert_eq!(st.set_verdict("right", None).unwrap(), None);
        let a = st.log_why(100, 40, 100, &["A was slow".into(), "B too".into()], "0.4.0").unwrap();
        let b = st.log_why(200, 140, 200, &[], "0.4.0").unwrap();
        assert!(b > a);
        let got = st.set_verdict("wrong", Some("it was the browser")).unwrap().unwrap();
        assert_eq!((got.id, got.verdict.as_deref(), got.note.as_deref()), (b, Some("wrong"), Some("it was the browser")));
        let all = st.why_log().unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].titles, vec!["A was slow".to_string(), "B too".to_string()]);
        assert_eq!(all[0].verdict, None);
        assert!(all[1].titles.is_empty());
    }

    #[test]
    fn missing_sensors_stay_none() {
        let mut s = Store::open_in_memory().unwrap();
        let mut smp = sample(5);
        smp.sensors = Sensors::default();
        s.insert(&smp).unwrap();
        let got = s.window(5, 5).unwrap().remove(0);
        assert_eq!(got.sensors, Sensors::default());
    }

    #[test]
    fn upgrades_a_v0_database_without_losing_data() {
        let dir = std::env::temp_dir().join(format!("bb-migrate-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&dir);
        {
            // The schema shipped before sensors existed.
            let c = Connection::open(&dir).unwrap();
            c.execute_batch(
                "CREATE TABLE samples (ts INTEGER PRIMARY KEY, cpu INTEGER NOT NULL, mem_used INTEGER NOT NULL,
                    mem_total INTEGER NOT NULL, swap_used INTEGER NOT NULL, mhz INTEGER NOT NULL, disk INTEGER NOT NULL);
                 INSERT INTO samples VALUES (100, 555, 4096, 16384, 0, 3000, 2048);",
            )
            .unwrap();
        }
        let mut s = Store::open(&dir).unwrap();
        let old = s.window(100, 100).unwrap().remove(0);
        assert_eq!(old.cpu_pct, 55.5);
        assert_eq!(old.sensors, Sensors::default());
        s.insert(&sample(101)).unwrap();
        assert_eq!(s.window(101, 101).unwrap()[0], sample(101));
        drop(s);
        // Opening again must not try to re-add columns.
        assert_eq!(Store::open(&dir).unwrap().stats().unwrap().samples, 2);
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{}", dir.display(), ext));
        }
    }

    /// Measures the on-disk footprint with a full day of worst-case synthetic data.
    /// Run: cargo test --release -p bb-core size_of -- --ignored --nocapture
    #[test]
    #[ignore]
    fn size_of_a_day_of_data() {
        let path = std::env::temp_dir().join(format!("bb-size-{}.db", std::process::id()));
        let size = |p: &Path| -> u64 {
            ["", "-wal", "-shm"].iter().filter_map(|e| std::fs::metadata(format!("{}{e}", p.display())).ok()).map(|m| m.len()).sum()
        };
        let mut st = Store::open(&path).unwrap();
        let now = 100 * 86400;
        let day: Vec<Sample> = (0..86400)
            .map(|i| {
                let mut s = sample(now - 86400 + i);
                // 24 distinct program rows with moving numbers: the worst case.
                s.procs = (0..24)
                    .map(|p| ProcRow {
                        name: format!("program{p}.exe"),
                        count: 1 + (i % 7) as u32,
                        cpu_pct: ((i + p) % 90) as f32 / 3.0,
                        disk_bps: ((i * 7 + p) % 5000) as u64 * 1024,
                        mem_bytes: (100 + (i + p) % 900) as u64 * 1024 * 1024,
                    })
                    .collect();
                s.sensors.temp_c = Some(50.0 + (i % 400) as f32 / 10.0);
                s.sensors.gpu_pct = Some((i % 100) as f32);
                s
            })
            .collect();
        for chunk in day.chunks(5000) {
            st.insert_many(chunk).unwrap();
        }
        st.compact().unwrap();
        let full = size(&path) as f64 / 1e6;
        println!("one day at 1 s resolution: {full:.1} MB");
        // Age that day by 24 h so it gets thinned.
        st.maintain(now + 86400 + 60, 7).unwrap();
        st.compact().unwrap();
        let thinned = size(&path) as f64 / 1e6;
        println!("same day after thinning to 1 per {THIN_STEP_SECS} s: {thinned:.1} MB");
        assert!(thinned < 0.3 * full, "file did not shrink after thinning");
        drop(st);
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
        }
    }

    #[test]
    fn a_long_gap_does_not_wipe_history() {
        // The machine recorded for 2 days, was off for 10, then the recorder restarts.
        let mut s = Store::open_in_memory().unwrap();
        let last = 1_000_000_000;
        for t in 0..60 {
            s.insert(&sample(last - 86400 + t)).unwrap();
        }
        for t in 0..60 {
            s.insert(&sample(last - 8 * 3600 + t)).unwrap();
        }
        let before = s.stats().unwrap().samples;
        let removed = s.maintain(last + 10 * 86400, 7).unwrap();
        assert_eq!(removed, 0, "nothing is older than 7 days of recorded time");
        assert_eq!(s.stats().unwrap().samples, before);
        assert_eq!(s.window(last - 86400, last - 86400 + 60).unwrap().len(), 60);
    }

    #[test]
    fn retention_still_prunes_relative_to_the_newest_sample_after_a_gap() {
        let mut s = Store::open_in_memory().unwrap();
        let last = 1_000_000_000;
        // 9 days of recorded time before the newest sample is beyond the 7-day limit.
        for t in 0..10 {
            s.insert(&sample(last - 9 * 86400 + t)).unwrap();
        }
        s.insert(&sample(last)).unwrap();
        s.maintain(last + 20 * 86400, 7).unwrap();
        assert_eq!(s.window(last - 9 * 86400, last - 9 * 86400 + 10).unwrap().len(), 0);
        assert_eq!(s.window(last, last).unwrap().len(), 1);
    }

    #[test]
    fn maintain_on_an_empty_database_is_a_noop() {
        let mut s = Store::open_in_memory().unwrap();
        assert_eq!(s.maintain(1_000_000_000, 7).unwrap(), 0);
    }

    fn failure(ts: i64, cmd: &str) -> Failure {
        Failure { id: 0, ts, command: cmd.into(), exit_code: 1, cwd: Some("C:\\work".into()), output: None, duration_ms: Some(1500) }
    }

    #[test]
    fn failures_roundtrip_in_time_order() {
        let s = Store::open_in_memory().unwrap();
        let a = s.insert_failure(&failure(100, "cargo build")).unwrap();
        let b = s.insert_failure(&Failure { output: Some("boom".into()), ..failure(200, "npm test") }).unwrap();
        assert!(b > a);
        let all = s.failures_between(0, 1000).unwrap();
        assert_eq!(all.iter().map(|f| f.command.as_str()).collect::<Vec<_>>(), ["cargo build", "npm test"]);
        assert_eq!(all[1].output.as_deref(), Some("boom"));
        assert_eq!(all[0].output, None);
        assert_eq!(s.failures_between(150, 1000).unwrap().len(), 1);
        let recent = s.recent_failures(1).unwrap();
        assert_eq!(recent[0].command, "npm test");
    }

    #[test]
    fn stored_output_is_cut_to_its_tail() {
        let s = Store::open_in_memory().unwrap();
        let big = format!("{}END", "x".repeat(MAX_OUTPUT_BYTES * 2));
        s.insert_failure(&Failure { output: Some(big), ..failure(1, "x") }).unwrap();
        let got = s.recent_failures(1).unwrap().remove(0).output.unwrap();
        assert!(got.len() <= MAX_OUTPUT_BYTES && got.ends_with("END"));
    }

    #[test]
    fn a_v4_database_gains_the_failures_table_and_keeps_its_data() {
        let dir = temp_path("v4");
        let path = dir.join("bb.db");
        {
            let mut s = Store::open(&path).unwrap();
            s.insert(&sample(5)).unwrap();
            s.conn.execute_batch("DROP TABLE failures; PRAGMA user_version = 4").unwrap();
        }
        let s = Store::open(&path).unwrap();
        assert_eq!(s.window(5, 5).unwrap()[0], sample(5));
        s.insert_failure(&failure(6, "x")).unwrap();
        let v: i64 = s.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, 5);
        drop(s);
        // Reopening is a no-op and keeps the failure.
        assert_eq!(Store::open(&path).unwrap().recent_failures(5).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reopening_a_v5_database_keeps_its_failures() {
        // An older release's migration is only the `version < 4` block, so it passes a
        // v5 database through unchanged. That path is the one exercised here (reopening
        // at 5); the older binary itself can't be run from this test.
        let dir = temp_path("v5");
        let path = dir.join("bb.db");
        {
            let s = Store::open(&path).unwrap();
            s.insert_failure(&failure(9, "kept")).unwrap();
        }
        let s = Store::open(&path).unwrap();
        assert_eq!(s.recent_failures(5).unwrap()[0].command, "kept");
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failures_are_pruned_relative_to_the_newest_failure_not_the_clock() {
        let mut s = Store::open_in_memory().unwrap();
        let last = 1_000_000_000;
        s.insert_failure(&failure(last - 9 * 86400, "old")).unwrap();
        s.insert_failure(&failure(last, "new")).unwrap();
        // No samples at all, and the clock is far ahead: only the 9-day-older one goes.
        s.maintain(last + 30 * 86400, 7).unwrap();
        let left = s.recent_failures(10).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].command, "new");
    }

    #[test]
    fn a_read_only_store_reads_but_refuses_every_write() {
        let dir = temp_path("ro");
        let path = dir.join("bb.db");
        {
            let mut s = Store::open(&path).unwrap();
            s.insert(&sample(5)).unwrap();
            s.insert_failure(&failure(6, "x")).unwrap();
        }
        let mut ro = Store::open_read_only(&path).unwrap();
        assert_eq!(ro.window(5, 5).unwrap().len(), 1);
        assert_eq!(ro.recent_failures(5).unwrap().len(), 1);
        assert_eq!(ro.failure(1).unwrap().unwrap().command, "x");
        assert!(ro.failure(99).unwrap().is_none());
        assert!(ro.has_failures().unwrap());
        assert!(ro.insert(&sample(7)).is_err());
        assert!(ro.insert_failure(&failure(8, "y")).is_err());
        assert!(ro.maintain(1_000_000_000, 7).is_err());
        assert!(ro.log_why(1, 0, 1, &[], "x").is_err());
        assert_eq!(ro.stats().unwrap().samples, 1);
        drop(ro);
        // It never creates a database that isn't there.
        let missing = dir.join("nope.db");
        assert!(Store::open_read_only(&missing).is_err());
        assert!(!missing.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_read_only_store_copes_with_a_database_older_than_the_failures_table() {
        let dir = temp_path("ro-old");
        let path = dir.join("bb.db");
        {
            let s = Store::open(&path).unwrap();
            s.conn.execute_batch("DROP TABLE failures; PRAGMA user_version = 4").unwrap();
        }
        let ro = Store::open_read_only(&path).unwrap();
        assert!(!ro.has_failures().unwrap());
        drop(ro);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_path(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bb-store-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_file_that_is_not_a_database_is_an_error_and_is_left_alone() {
        let dir = temp_path("garbage");
        let path = dir.join("bb.db");
        let junk = b"this is not a sqlite database, just text that is long enough to look like one".repeat(20);
        std::fs::write(&path, &junk).unwrap();
        assert!(Store::open(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), junk, "a failed open must not overwrite the file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_directory_in_place_of_the_database_is_an_error() {
        let dir = temp_path("isdir");
        assert!(Store::open(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failing_batch_inserts_nothing() {
        let mut s = Store::open_in_memory().unwrap();
        s.conn
            .execute_batch(
                "CREATE TRIGGER refuse BEFORE INSERT ON samples WHEN NEW.ts = 502
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;",
            )
            .unwrap();
        let batch = [sample(500), sample(501), sample(502), sample(503)];
        assert!(s.insert_many(&batch).is_err());
        assert_eq!(s.stats().unwrap().samples, 0, "the transaction must roll back as a whole");
        // The store is still usable afterwards.
        s.insert(&sample(600)).unwrap();
        assert_eq!(s.stats().unwrap().samples, 1);
    }

    #[test]
    fn a_failing_maintain_keeps_every_sample() {
        let mut s = Store::open_in_memory().unwrap();
        let last = 1_000_000_000;
        for t in 0..20 {
            s.insert(&sample(last - 9 * 86400 + t)).unwrap();
        }
        s.insert(&sample(last)).unwrap();
        s.conn
            .execute_batch(
                "CREATE TRIGGER no_delete BEFORE DELETE ON samples
                 BEGIN SELECT RAISE(ABORT, 'refused'); END;",
            )
            .unwrap();
        assert!(s.maintain(last, 7).is_err());
        assert_eq!(s.stats().unwrap().samples, 21, "a half-finished prune must be rolled back");
    }

    #[test]
    fn a_damaged_database_reports_errors_instead_of_panicking() {
        let mut s = Store::open_in_memory().unwrap();
        s.insert(&sample(1)).unwrap();
        s.conn.execute_batch("DROP TABLE samples; DROP TABLE why_log;").unwrap();
        assert!(s.window(0, 10).is_err());
        assert!(s.window_light(0, 10).is_err());
        assert!(s.stats().is_err());
        assert!(s.best_mhz().is_err());
        assert!(s.insert(&sample(2)).is_err());
        assert!(s.maintain(100, 7).is_err());
        assert!(s.why_log().is_err());
        assert!(s.log_why(1, 0, 1, &[], "x").is_err());
        assert!(s.set_verdict("right", None).is_err());
    }

    #[test]
    fn a_database_from_a_newer_version_is_opened_without_downgrading_it() {
        let dir = temp_path("newer");
        let path = dir.join("bb.db");
        {
            let mut s = Store::open(&path).unwrap();
            s.insert(&sample(7)).unwrap();
            s.conn.execute_batch("PRAGMA user_version = 99").unwrap();
        }
        let s = Store::open(&path).unwrap();
        let v: i64 = s.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, 99);
        assert_eq!(s.window(7, 7).unwrap()[0], sample(7));
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }
}




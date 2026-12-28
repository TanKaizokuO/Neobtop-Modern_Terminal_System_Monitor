//! History on disk. Snapshots go into hourly files; one-minute summaries go into
//! `minutes.log`, so a week-long timeline opens without reading everything.
//!
//! Every record is a 4-byte length and its data. A record cut short by a crash is
//! skipped, and each run starts a new file, so damage never spreads.
use crate::config::History as Settings;
use crate::model::Snapshot;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const HOUR_MS: i64 = 3_600_000;
const MAX_RECORD: u32 = 32 << 20;
/// Raised when the saved format changes; older files are then ignored.
const FORMAT: &str = "v1";

/// One minute at a glance, for the timeline.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Minute {
    pub ts: i64,
    pub cpu: f32,
    pub cpu_max: f32,
    pub mem: f32,
    pub gpu_max: Option<f32>,
    pub vram: Option<f32>,
    /// The highest use of each GPU.
    pub gpus: Vec<Option<f32>>,
    /// How full the fullest disk is.
    pub disk: Option<f32>,
}

impl Minute {
    pub fn of(s: &Snapshot) -> Minute {
        Minute {
            ts: s.ts,
            cpu: s.cpu.percent,
            cpu_max: s.cpu.percent,
            mem: s.mem.percent(),
            gpu_max: s.gpu_max(),
            vram: s.vram_max(),
            gpus: s.gpus.iter().map(|g| g.percent).collect(),
            disk: s.fullest().map(|d| d.percent()),
        }
    }

    /// Keeps the higher of each figure. `cpu` is an average, so the caller sets that one.
    pub fn raise(&mut self, m: &Minute) {
        let max = |a: Option<f32>, b: Option<f32>| a.into_iter().chain(b).reduce(f32::max);
        self.cpu_max = self.cpu_max.max(m.cpu_max);
        self.mem = self.mem.max(m.mem);
        self.gpu_max = max(self.gpu_max, m.gpu_max);
        self.vram = max(self.vram, m.vram);
        self.disk = max(self.disk, m.disk);
        self.gpus.resize(self.gpus.len().max(m.gpus.len()), None);
        for (a, b) in self.gpus.iter_mut().zip(&m.gpus) {
            *a = max(*a, *b);
        }
    }
}

/// Minutes as saved before each GPU and the disk were included.
#[derive(Deserialize)]
struct ShortMinute {
    ts: i64,
    cpu: f32,
    cpu_max: f32,
    mem: f32,
    gpu_max: Option<f32>,
    vram: Option<f32>,
}

fn minute(b: &[u8]) -> postcard::Result<Minute> {
    postcard::from_bytes(b).or_else(|_| {
        let m: ShortMinute = postcard::from_bytes(b)?;
        Ok(Minute { ts: m.ts, cpu: m.cpu, cpu_max: m.cpu_max, mem: m.mem, gpu_max: m.gpu_max, vram: m.vram, ..Default::default() })
    })
}

/// Text that repeats in every snapshot, stored once per file.
#[derive(Clone, Serialize, Deserialize)]
struct Words {
    name: Arc<str>,
    app: Arc<str>,
    label: Arc<str>,
    cmd: Arc<str>,
    user: Arc<str>,
    container: Option<Arc<str>>,
    service: Option<Arc<str>>,
}

#[derive(Serialize, Deserialize)]
struct Row {
    words: u32,
    pid: u32,
    ppid: u32,
    start: u64,
    /// CPU and GPU in tenths of a percent, sizes in KB, to stay small.
    cpu: u16,
    gpu: u16,
    mem: u64,
    shared: u64,
    vram: u64,
    read: u64,
    write: u64,
    state: char,
}

#[derive(Serialize, Deserialize)]
enum Record {
    Words(Words),
    Frame(Box<Snapshot>, Vec<Row>),
    /// Which GPU each row of the next frame uses. Only saved when there are several.
    Cards(Vec<Option<u8>>),
}

fn private_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("could not create {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn open_private(p: &Path) -> std::io::Result<File> {
    let mut o = OpenOptions::new();
    // Windows only locks files that are also open for reading.
    o.create(true).read(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(p)
}

fn put<T: Serialize>(w: &mut impl Write, v: &T) -> Result<()> {
    let b = postcard::to_stdvec(v)?;
    w.write_all(&(b.len() as u32).to_le_bytes())?;
    w.write_all(&b)?;
    Ok(())
}

fn read_all<T: DeserializeOwned>(p: &Path) -> Vec<T> {
    read_with(p, |b| postcard::from_bytes(b))
}

fn read_with<T>(p: &Path, read: impl Fn(&[u8]) -> postcard::Result<T>) -> Vec<T> {
    let mut out = Vec::new();
    let Ok(f) = File::open(p) else { return out };
    let mut r = BufReader::new(f);
    let mut len = [0u8; 4];
    let mut buf = Vec::new();
    while r.read_exact(&mut len).is_ok() {
        let n = u32::from_le_bytes(len);
        if n > MAX_RECORD {
            break;
        }
        buf.resize(n as usize, 0);
        if r.read_exact(&mut buf).is_err() {
            break;
        }
        match read(&buf) {
            Ok(v) => out.push(v),
            Err(_) => break,
        }
    }
    out
}

/// Saves history. Only one program writes at a time; `open` returns `None` if another already is.
pub struct Writer {
    dir: PathBuf,
    settings: Settings,
    _lock: File,
    file: Option<(BufWriter<File>, i64)>,
    words: HashMap<(u32, u64, Arc<str>), u32>,
    /// The busiest snapshot since the last save, so short spikes aren't missed.
    peak: Option<Snapshot>,
    last_save: i64,
    minute: Vec<Minute>,
}

impl Writer {
    pub fn open(dir: &Path, settings: &Settings) -> Result<Option<Writer>> {
        private_dir(dir)?;
        let lock = open_private(&dir.join("writer.lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(e)) => return Err(e).context("could not lock the history"),
        }
        let w = Writer {
            dir: dir.into(),
            settings: settings.clone(),
            _lock: lock,
            file: None,
            words: HashMap::new(),
            peak: None,
            last_save: 0,
            minute: Vec::new(),
        };
        w.prune(crate::util::now_ms())?;
        Ok(Some(w))
    }

    pub fn add(&mut self, s: &Snapshot) -> Result<()> {
        self.add_minute(s)?;
        if self.peak.as_ref().is_none_or(|p| load(s) > load(p)) {
            self.peak = Some(s.for_history());
        }
        if s.ts - self.last_save >= self.settings.every_secs as i64 * 1000 - 100 {
            self.last_save = s.ts;
            if let Some(p) = self.peak.take() {
                self.save(p)?;
            }
        }
        Ok(())
    }

    fn add_minute(&mut self, s: &Snapshot) -> Result<()> {
        if self.minute.first().is_some_and(|f| f.ts / 60_000 != s.ts / 60_000) {
            self.flush_minute()?;
        }
        self.minute.push(Minute::of(s));
        Ok(())
    }

    fn flush_minute(&mut self) -> Result<()> {
        let v = std::mem::take(&mut self.minute);
        let Some(mut m) = v.first().cloned() else { return Ok(()) };
        v.iter().for_each(|x| m.raise(x));
        m.cpu = v.iter().map(|m| m.cpu).sum::<f32>() / v.len() as f32;
        let mut f = open_private(&self.dir.join(format!("minutes-{FORMAT}.log")))?;
        // One write, so a reader never sees half a record from us.
        let mut b = Vec::new();
        put(&mut b, &m)?;
        f.write_all(&b)?;
        Ok(())
    }

    fn save(&mut self, mut s: Snapshot) -> Result<()> {
        if self.file.as_ref().is_none_or(|(_, start)| s.ts - start >= HOUR_MS) {
            self.prune(s.ts)?;
            let f = open_private(&self.dir.join(format!("{}-{FORMAT}.seg", s.ts)))?;
            self.file = Some((BufWriter::new(f), s.ts));
            self.words.clear();
        }
        let (out, _) = self.file.as_mut().expect("opened above");
        let mut rows = Vec::with_capacity(s.procs.len());
        if s.gpus.len() > 1 {
            put(out, &Record::Cards(s.procs.iter().map(|p| p.card).collect()))?;
        }
        for p in std::mem::take(&mut s.procs) {
            let next = self.words.len() as u32;
            // The label is part of the key because it can change, e.g. once a container's name is known.
            let words = match self.words.entry((p.pid, p.start, p.label.clone())) {
                std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    let cmd = if self.settings.save_commands { crate::mask::mask(&p.cmd).as_ref().into() } else { p.name.clone() };
                    let w = Words { name: p.name, app: p.app, label: p.label, cmd, user: p.user, container: p.container, service: p.service };
                    put(out, &Record::Words(w))?;
                    *e.insert(next)
                }
            };
            rows.push(Row {
                words,
                pid: p.pid,
                ppid: p.ppid,
                start: p.start,
                cpu: (p.cpu * 10.0) as u16,
                gpu: (p.gpu * 10.0) as u16,
                mem: p.mem >> 10,
                shared: p.mem_shared >> 10,
                vram: p.vram >> 10,
                read: p.read_bps >> 10,
                write: p.write_bps >> 10,
                state: p.state,
            });
        }
        put(out, &Record::Frame(Box::new(s), rows))?;
        out.flush()?;
        Ok(())
    }

    /// Removes files that are too old, then the oldest ones until under the size limit.
    fn prune(&self, now: i64) -> Result<()> {
        let oldest = now - self.settings.days as i64 * 24 * HOUR_MS;
        let mut segs = segments(&self.dir);
        segs.retain(|(start, p)| {
            let expired = start + HOUR_MS < oldest;
            if expired {
                fs::remove_file(p).ok();
            }
            !expired
        });
        let size = |p: &Path| fs::metadata(p).map_or(0, |m| m.len());
        let mut total: u64 = segs.iter().map(|(_, p)| size(p)).sum();
        for (_, p) in &segs {
            if total <= self.settings.max_mb << 20 {
                break;
            }
            total -= size(p);
            fs::remove_file(p).ok();
        }
        let log = self.dir.join(format!("minutes-{FORMAT}.log"));
        let all = read_with(&log, minute);
        if all.first().is_some_and(|m| m.ts < oldest) {
            let tmp = self.dir.join("minutes.tmp");
            fs::remove_file(&tmp).ok();
            let mut w = BufWriter::new(open_private(&tmp)?);
            for m in all.iter().filter(|m| m.ts >= oldest) {
                put(&mut w, m)?;
            }
            w.flush()?;
            fs::rename(tmp, log)?;
        }
        Ok(())
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if let Some(p) = self.peak.take() {
            self.save(p).ok();
        }
        self.flush_minute().ok();
    }
}

fn load(s: &Snapshot) -> f32 {
    s.cpu.percent.max(s.gpu_max().unwrap_or(0.0))
}

fn segments(dir: &Path) -> Vec<(i64, PathBuf)> {
    let suffix = format!("-{FORMAT}.seg");
    let mut v: Vec<(i64, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.file_name().to_str()?.strip_suffix(&suffix)?.parse().ok()?, e.path())))
        .collect();
    v.sort();
    v
}

fn read_segment(p: &Path) -> Vec<Arc<Snapshot>> {
    let mut words: Vec<Words> = Vec::new();
    let mut cards: Vec<Option<u8>> = Vec::new();
    let mut out = Vec::new();
    for r in read_all::<Record>(p) {
        match r {
            Record::Words(w) => words.push(w),
            Record::Cards(c) => cards = c,
            Record::Frame(mut s, rows) => {
                let cards = std::mem::take(&mut cards);
                s.procs = rows
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, r)| {
                        let w = words.get(r.words as usize)?.clone();
                        Some(crate::model::Proc {
                            pid: r.pid,
                            ppid: r.ppid,
                            start: r.start,
                            name: w.name,
                            app: w.app,
                            label: w.label,
                            cmd: w.cmd,
                            user: w.user,
                            cpu: r.cpu as f32 / 10.0,
                            gpu: r.gpu as f32 / 10.0,
                            mem: r.mem << 10,
                            mem_shared: r.shared << 10,
                            vram: r.vram << 10,
                            // With one GPU there is only one it can be.
                            card: cards.get(i).copied().unwrap_or((r.gpu > 0 || r.vram > 0).then_some(0)),
                            read_bps: r.read << 10,
                            write_bps: r.write << 10,
                            state: r.state,
                            container: w.container,
                            service: w.service,
                        })
                    })
                    .collect();
                out.push(Arc::new(*s));
            }
        }
    }
    out
}

/// Reads saved history. Works while another program is writing it.
pub struct Reader {
    dir: PathBuf,
    cache: Vec<(PathBuf, u64, Vec<Arc<Snapshot>>)>,
}

impl Reader {
    pub fn new(dir: &Path) -> Reader {
        Reader { dir: dir.into(), cache: Vec::new() }
    }

    pub fn minutes(&self) -> Vec<Minute> {
        let mut v = read_with(&self.dir.join(format!("minutes-{FORMAT}.log")), minute);
        v.sort_by_key(|m| m.ts);
        v
    }

    fn segment(&mut self, p: &Path) -> &[Arc<Snapshot>] {
        let len = fs::metadata(p).map_or(0, |m| m.len());
        if let Some(i) = self.cache.iter().position(|(q, l, _)| q == p && *l == len) {
            let hit = self.cache.remove(i);
            self.cache.push(hit);
        } else {
            self.cache.retain(|(q, ..)| q != p);
            if self.cache.len() >= 3 {
                self.cache.remove(0);
            }
            self.cache.push((p.into(), len, read_segment(p)));
        }
        &self.cache.last().expect("just added").2
    }

    /// Snapshots between two times, oldest first.
    pub fn range(&mut self, from: i64, to: i64) -> Vec<Arc<Snapshot>> {
        let mut out = Vec::new();
        for (start, p) in segments(&self.dir) {
            if start <= to && start + HOUR_MS + 60_000 >= from {
                out.extend(self.segment(&p).iter().filter(|s| s.ts >= from && s.ts <= to).cloned());
            }
        }
        out.sort_by_key(|s| s.ts);
        out
    }

    /// The snapshot closest to a time, within `slack` milliseconds.
    pub fn at(&mut self, ts: i64, slack: i64) -> Option<Arc<Snapshot>> {
        self.range(ts - slack, ts + slack).into_iter().min_by_key(|s| (s.ts - ts).abs())
    }

    /// Number of files, total bytes, and the oldest saved time.
    pub fn stats(&self) -> (usize, u64, Option<i64>) {
        let s = segments(&self.dir);
        (s.len(), s.iter().map(|(_, p)| fs::metadata(p).map_or(0, |m| m.len())).sum(), s.first().map(|x| x.0))
    }
}

/// Deletes saved history. Refuses while something is recording.
pub fn clear(dir: &Path) -> Result<usize> {
    if !dir.exists() {
        return Ok(0);
    }
    let lock = open_private(&dir.join("writer.lock"))?;
    anyhow::ensure!(lock.try_lock().is_ok(), "neobtop is recording right now; close it or turn the recorder off first");
    let mut files: Vec<PathBuf> = segments(dir).into_iter().map(|s| s.1).collect();
    files.push(dir.join(format!("minutes-{FORMAT}.log")));
    Ok(files.iter().filter(|p| fs::remove_file(p).is_ok()).count())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Proc;

    fn snap(ts: i64, cpu: f32) -> Snapshot {
        let mut s = Snapshot { ts, ..Default::default() };
        s.cpu.percent = cpu;
        s.procs = vec![
            Proc { pid: 7, start: 1, name: "srv".into(), app: "srv".into(), cmd: "srv --password hunter2".into(), cpu, mem: 200 << 20, ..Default::default() },
            Proc { pid: 8, start: 1, name: "tiny".into(), app: "tiny".into(), mem: 1 << 20, ..Default::default() },
        ];
        s
    }

    fn settings() -> Settings {
        Settings { every_secs: 5, ..Default::default() }
    }

    #[test]
    fn saves_and_reads_back() {
        let t = tempfile::tempdir().unwrap();
        let now = crate::util::now_ms();
        let mut w = Writer::open(t.path(), &settings()).unwrap().unwrap();
        assert!(Writer::open(t.path(), &settings()).unwrap().is_none(), "only one writer at a time");
        for i in 0..20 {
            // A one-second spike must survive being saved every five seconds.
            w.add(&snap(now + i * 1000, if i == 8 { 97.0 } else { 3.0 })).unwrap();
        }
        drop(w);
        let mut r = Reader::new(t.path());
        let all = r.range(now, now + 60_000);
        assert!((3..=6).contains(&all.len()), "{}", all.len());
        let spike = all.iter().find(|s| s.cpu.percent == 97.0).expect("spike kept");
        assert_eq!(spike.procs[0].cpu, 97.0);
        assert_eq!(&*spike.procs[0].cmd, "srv --password ***");
        assert_eq!(&*spike.procs[1].app, "small processes");
        assert_eq!(r.minutes().iter().map(|m| m.cpu_max).fold(0.0, f32::max), 97.0);
    }

    #[test]
    fn keeps_each_gpu_apart() {
        let t = tempfile::tempdir().unwrap();
        let now = crate::util::now_ms() / 60_000 * 60_000;
        let mut w = Writer::open(t.path(), &settings()).unwrap().unwrap();
        for (i, p) in [20.0, 60.0].into_iter().enumerate() {
            let mut s = snap(now + i as i64 * 5000, 3.0);
            s.gpus = [p, 90.0 - p].map(|p| crate::model::Gpu { percent: Some(p), ..Default::default() }).into();
            s.procs[0].card = Some(1);
            w.add(&s).unwrap();
        }
        drop(w);
        let mut r = Reader::new(t.path());
        assert_eq!(r.minutes()[0].gpus, [Some(60.0), Some(70.0)]);
        let s = r.at(now, 1000).unwrap();
        assert_eq!((s.procs[0].card, s.procs[1].card), (Some(1), None));
    }

    #[test]
    fn reads_minutes_saved_by_older_versions() {
        let t = tempfile::tempdir().unwrap();
        let log = t.path().join(format!("minutes-{FORMAT}.log"));
        let mut b = Vec::new();
        for ts in [60_000i64, 120_000] {
            put(&mut b, &(ts, 1.0f32, 2.0f32, 3.0f32, Some(4.0f32), None::<f32>)).unwrap();
        }
        put(&mut b, &Minute { ts: 180_000, gpus: vec![Some(5.0)], disk: Some(6.0), ..Default::default() }).unwrap();
        fs::write(log, b).unwrap();
        let m = Reader::new(t.path()).minutes();
        assert_eq!((m.len(), m[1].gpu_max, m[1].gpus.len(), m[2].disk), (3, Some(4.0), 0, Some(6.0)));
    }

    #[test]
    fn no_secret_reaches_the_disk() {
        let t = tempfile::tempdir().unwrap();
        let mut w = Writer::open(t.path(), &settings()).unwrap().unwrap();
        w.add(&snap(crate::util::now_ms(), 1.0)).unwrap();
        drop(w);
        for e in fs::read_dir(t.path()).unwrap().flatten() {
            let b = fs::read(e.path()).unwrap();
            assert!(!b.windows(7).any(|w| w == b"hunter2"), "{:?}", e.path());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(e.metadata().unwrap().permissions().mode() & 0o077, 0, "{:?} is readable by others", e.path());
            }
        }
    }

    #[test]
    fn survives_a_cut_off_file() {
        let t = tempfile::tempdir().unwrap();
        let now = crate::util::now_ms();
        let mut w = Writer::open(t.path(), &settings()).unwrap().unwrap();
        for i in 0..4 {
            w.add(&snap(now + i * 5000, 1.0)).unwrap();
        }
        drop(w);
        let (_, p) = segments(t.path()).pop().unwrap();
        let f = OpenOptions::new().write(true).open(&p).unwrap();
        f.set_len(f.metadata().unwrap().len() - 5).unwrap();
        let n = Reader::new(t.path()).range(0, i64::MAX / 2).len();
        assert!(n >= 2, "{n}");
    }

    #[test]
    fn old_and_oversized_history_is_removed() {
        let t = tempfile::tempdir().unwrap();
        let now = crate::util::now_ms();
        let name = |ts: i64| t.path().join(format!("{ts}-{FORMAT}.seg"));
        fs::write(name(now - 9 * 24 * HOUR_MS), b"old").unwrap();
        for h in 1..4 {
            fs::write(name(now - h * HOUR_MS), vec![0u8; 700 << 10]).unwrap();
        }
        let s = Settings { max_mb: 1, ..settings() };
        drop(Writer::open(t.path(), &s).unwrap());
        let left: Vec<i64> = segments(t.path()).iter().map(|s| s.0).collect();
        assert_eq!(left, [now - HOUR_MS]);
    }
}

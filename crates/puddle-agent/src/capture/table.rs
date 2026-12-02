// SPDX-License-Identifier: AGPL-3.0-or-later
//! The stand-in table: which name a stand-in address stands for.
//!
//! A client that resolves a name through the stub gets an address from `198.18.0.0/15`, and the
//! guest's network rules send its connection to the agent, which reads the address it was aimed
//! at and finds the name here. So the table has to be:
//!
//! - **stable**: a name keeps its address for the sandbox's life (clients cache addresses for as
//!   long as they like), also across an agent restart (the table is kept in a file);
//! - **bounded**: `/15` has about 131,000 addresses; when all are taken, the least recently used
//!   one is given to the new name, unless it was used within [`MIN_AGE`] (a client may still
//!   hold the address in its cache). An address with a live connection on it ([`Hold`]) is never
//!   given away.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The first address of the stand-in range, `198.18.0.0/15` (the benchmarking block, which no
/// real network routes).
pub const POOL_BASE: u32 = 0xC612_0000;
/// Addresses in the range.
const POOL_SIZE: u32 = 1 << 17;
/// The stub DNS server's own address, `198.18.0.1`: never a stand-in.
pub const STUB_ADDR: Ipv4Addr = Ipv4Addr::new(198, 18, 0, 1);
/// Offsets handed out: not the network address (0), the stub (1) or the broadcast address.
const FIRST: u32 = 2;
const LAST: u32 = POOL_SIZE - 2;
/// The most names the table holds.
pub const CAPACITY: usize = (LAST - FIRST + 1) as usize;
/// Longest table file read at start.
const MAX_FILE: u64 = 16 << 20;
/// How long an address is kept for its name after its last use: the longest time a guest may
/// cache an answer (`GUEST_TTL_CAP` in `dns.rs`, 60 s) plus a margin.
pub const MIN_AGE: Duration = Duration::from_secs(120);
/// Shortest wait before a lost table file is opened again.
const REOPEN_AFTER: Duration = Duration::from_secs(30);

/// Whether `ip` is in the stand-in range (including the stub's own address): what the capture
/// rules redirect.
#[must_use]
pub fn in_range(ip: Ipv4Addr) -> bool {
    u32::from(ip) & !(POOL_SIZE - 1) == POOL_BASE
}

/// Every address is taken and has a live connection or was used too recently, so none can be
/// reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("every stand-in address is in use by a live connection or was used recently")]
pub struct Exhausted;

#[derive(Debug)]
struct Entry {
    name: Arc<str>,
    tick: u64,
    used: Instant,
    holds: u32,
}

#[derive(Debug)]
struct Inner {
    by_name: HashMap<Arc<str>, u32>,
    slots: Vec<Option<Entry>>,
    /// Entries by last use, oldest first.
    lru: BTreeMap<u64, u32>,
    /// Where the search for an unused offset starts.
    cursor: u32,
    tick: u64,
    limit: u32,
    min_age: Duration,
    /// The table file, and when it may be opened again after it was lost.
    path: Option<PathBuf>,
    reopen_at: Instant,
    log: Option<Log>,
    /// Set while the file is being compacted off the lock: what was appended since the snapshot.
    pending: Option<Pending>,
    /// A compaction the caller of [`Inner::address_for`] has yet to start: the file and the
    /// snapshot to write.
    job: Option<(PathBuf, String)>,
}

#[derive(Debug)]
struct Pending {
    path: PathBuf,
    since: String,
}

#[derive(Debug)]
struct Log {
    path: PathBuf,
    file: File,
    lines: usize,
}

/// The table, shared by the stub and the transparent listener that maps a redirected connection back to its name.
#[derive(Debug, Clone)]
pub struct StandIns {
    inner: Arc<Mutex<Inner>>,
}

/// A name with an address that must stay as it is while the guard lives (a connection is open on
/// it).
#[derive(Debug)]
pub struct Hold {
    table: StandIns,
    offset: u32,
    name: Arc<str>,
}

impl Hold {
    /// The name the address stands for.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut inner = self.table.lock();
        if let Some(Some(entry)) = inner.slots.get_mut(slot(self.offset)) {
            entry.holds = entry.holds.saturating_sub(1);
        }
    }
}

fn slot(offset: u32) -> usize {
    usize::try_from(offset).unwrap_or(usize::MAX)
}

fn address(offset: u32) -> Ipv4Addr {
    Ipv4Addr::from(POOL_BASE + offset)
}

fn offset_of(ip: Ipv4Addr) -> Option<u32> {
    let offset = u32::from(ip).checked_sub(POOL_BASE)?;
    (FIRST..=LAST).contains(&offset).then_some(offset)
}

impl StandIns {
    /// A table with no file: nothing survives a restart.
    #[must_use]
    pub fn in_memory() -> Self {
        Self::build(None, CAPACITY, MIN_AGE)
    }

    /// A table kept in `path`: its lines are read now, and each new mapping is appended. A file
    /// that can't be read or written costs only persistence, never the lookups.
    #[must_use]
    pub fn open(path: &Path) -> Self {
        Self::build(Some(path), CAPACITY, MIN_AGE)
    }

    /// [`StandIns::open`] with room for `limit` names, whose addresses may be reused at once
    /// (tests).
    #[must_use]
    pub fn open_with_capacity(path: Option<&Path>, limit: usize) -> Self {
        Self::build(path, limit.min(CAPACITY), Duration::ZERO)
    }

    /// [`StandIns::open_with_capacity`] with an address kept for `min_age` after its last use
    /// (tests).
    #[must_use]
    pub fn open_with_min_age(path: Option<&Path>, limit: usize, min_age: Duration) -> Self {
        Self::build(path, limit.min(CAPACITY), min_age)
    }

    fn build(path: Option<&Path>, limit: usize, min_age: Duration) -> Self {
        let mut inner = Inner {
            by_name: HashMap::new(),
            slots: Vec::new(),
            lru: BTreeMap::new(),
            cursor: FIRST,
            tick: 0,
            limit: u32::try_from(limit).unwrap_or(u32::MAX),
            min_age,
            path: path.map(Path::to_owned),
            reopen_at: Instant::now(),
            log: None,
            pending: None,
            job: None,
        };
        if let Some(path) = path {
            let compact = inner.load(path);
            if inner.by_name.is_empty() {
                // Nothing came back (no file, an unreadable one or a lost one), but clients of a
                // restarted agent may still hold addresses from the old table: start somewhere
                // else, so they are not given to other names at once.
                inner.cursor = random_start(inner.limit);
            }
            inner.open_log(path, compact);
        }
        Self {
            inner: Arc::new(Mutex::new(inner)),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The address standing for `name` (a plain name: lower case, no trailing dot): its own if it
    /// has one, else the next free or least recently used one. Counts as a use.
    ///
    /// # Errors
    ///
    /// [`Exhausted`] when every address is held by a live connection or was used within
    /// [`MIN_AGE`].
    pub fn address_for(&self, name: &str) -> Result<Ipv4Addr, Exhausted> {
        let (offset, job) = {
            let mut inner = self.lock();
            let offset = inner.address_for(name);
            (offset, inner.job.take())
        };
        if let Some((path, text)) = job {
            self.compact(path, text);
        }
        offset.map(address)
    }

    /// Writes `text` over `path` on the blocking pool (inline when there is no runtime), then
    /// reopens the log: the DNS path never waits for the disk.
    fn compact(&self, path: PathBuf, text: String) {
        let table = self.clone();
        let work = move || {
            let result = write_table(&path, &text);
            table.lock().finish_compaction(result);
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn_blocking(work);
            }
            Err(_) => work(),
        }
    }

    /// The name `ip` stands for, if it is a stand-in in use. Counts as a use.
    #[must_use]
    pub fn name_for(&self, ip: Ipv4Addr) -> Option<Arc<str>> {
        let offset = offset_of(ip)?;
        let mut inner = self.lock();
        let name = inner.slots.get(slot(offset))?.as_ref()?.name.clone();
        inner.touch(offset);
        Some(name)
    }

    /// Like [`StandIns::name_for`], and keeps the address from being given to another name until
    /// the [`Hold`] is dropped: for a connection that is open on it.
    #[must_use]
    pub fn hold(&self, ip: Ipv4Addr) -> Option<Hold> {
        let offset = offset_of(ip)?;
        let mut inner = self.lock();
        let entry = inner.slots.get_mut(slot(offset))?.as_mut()?;
        entry.holds += 1;
        let name = entry.name.clone();
        inner.touch(offset);
        Some(Hold {
            table: self.clone(),
            offset,
            name,
        })
    }

    /// How many names the table holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().by_name.len()
    }

    /// Whether the table holds no names.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Inner {
    fn touch(&mut self, offset: u32) {
        self.tick += 1;
        let tick = self.tick;
        if let Some(Some(entry)) = self.slots.get_mut(slot(offset)) {
            self.lru.remove(&entry.tick);
            entry.tick = tick;
            entry.used = Instant::now();
            self.lru.insert(tick, offset);
        }
    }

    fn address_for(&mut self, name: &str) -> Result<u32, Exhausted> {
        if let Some(&offset) = self.by_name.get(name) {
            self.touch(offset);
            return Ok(offset);
        }
        let offset = self.take_offset()?;
        let name: Arc<str> = Arc::from(name);
        self.place(offset, name.clone());
        self.append(offset, &name);
        Ok(offset)
    }

    /// An offset for a new name: an unused one, else the least recently used entry that has no
    /// live connection and is older than `min_age` (its name is forgotten).
    fn take_offset(&mut self) -> Result<u32, Exhausted> {
        if self.by_name.len() < slot(self.limit) {
            // Some offset of the ring `FIRST..FIRST + limit` is unused.
            let mut offset = self.cursor;
            while matches!(self.slots.get(slot(offset)), Some(Some(_))) {
                offset = self.step(offset);
            }
            self.cursor = self.step(offset);
            return Ok(offset);
        }
        let victim = self
            .lru
            .values()
            .copied()
            .find(|&o| matches!(self.slots.get(slot(o)), Some(Some(e)) if e.holds == 0))
            .ok_or(Exhausted)?;
        // The oldest entry without a hold is too fresh, so every other one is too.
        if matches!(self.slots.get(slot(victim)), Some(Some(e)) if e.used.elapsed() < self.min_age)
        {
            return Err(Exhausted);
        }
        self.clear(victim);
        Ok(victim)
    }

    fn step(&self, offset: u32) -> u32 {
        let next = offset + 1;
        if next >= FIRST + self.limit || next > LAST {
            FIRST
        } else {
            next
        }
    }

    /// Empties `offset`, forgetting its name.
    fn clear(&mut self, offset: u32) {
        if let Some(entry) = self.slots.get_mut(slot(offset)).and_then(Option::take) {
            self.lru.remove(&entry.tick);
            self.by_name.remove(&entry.name);
        }
    }

    fn place(&mut self, offset: u32, name: Arc<str>) {
        if self.slots.len() <= slot(offset) {
            self.slots.resize_with(slot(offset) + 1, || None);
        }
        self.tick += 1;
        let tick = self.tick;
        if let Some(cell) = self.slots.get_mut(slot(offset)) {
            *cell = Some(Entry {
                name: name.clone(),
                tick,
                used: Instant::now(),
                holds: 0,
            });
        }
        self.lru.insert(tick, offset);
        self.by_name.insert(name, offset);
    }

    /// Reads a table file: later lines override earlier ones; bad lines are skipped, and so is a
    /// last line without a newline (a torn append reads as another name). A file over the size
    /// cap is not read at all. Returns whether the file should be rewritten (it is long, torn or
    /// over the cap).
    fn load(&mut self, path: &Path) -> bool {
        let text = match File::open(path).and_then(|f| {
            use std::io::Read as _;
            if f.metadata()?.len() > MAX_FILE {
                return Ok(None);
            }
            let mut text = String::new();
            f.take(MAX_FILE).read_to_string(&mut text)?;
            Ok(Some(text))
        }) {
            Ok(Some(text)) => text,
            Ok(None) => {
                tracing::warn!(path = %path.display(), cap = MAX_FILE, "stand-in table is over its size cap and is not loaded; starting empty, and the next rewrite replaces it");
                return true;
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => return false,
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "stand-in table not read; starting empty");
                return false;
            }
        };
        let mut lines = 0;
        let mut torn = false;
        for line in text.split_inclusive('\n') {
            lines += 1;
            let Some(line) = line.strip_suffix('\n') else {
                torn = true;
                continue;
            };
            let Some((ip, name)) = line.split_once(' ') else {
                continue;
            };
            let Some(offset) = ip.parse().ok().and_then(offset_of) else {
                continue;
            };
            if !super::names::is_plain(name) || offset >= FIRST + self.limit {
                continue;
            }
            self.clear(offset);
            if let Some(&old) = self.by_name.get(name) {
                self.clear(old);
            }
            self.place(offset, Arc::from(name));
        }
        tracing::info!(path = %path.display(), names = self.by_name.len(), "stand-in table loaded");
        torn || lines > 2 * self.by_name.len() + 1024
    }

    /// Opens the file for appending (after rewriting it first when `compact`).
    fn open_log(&mut self, path: &Path, compact: bool) {
        if let Some(dir) = path.parent()
            && let Err(err) = fs::create_dir_all(dir)
        {
            tracing::warn!(path = %path.display(), error = %err, "stand-in table folder not created; names are not kept across restarts");
            return;
        }
        if compact {
            match write_table(path, &self.snapshot()) {
                Ok(()) => {}
                Err(err) => {
                    tracing::warn!(path = %path.display(), error = %err, "stand-in table not compacted");
                }
            }
        }
        match OpenOptions::new().create(true).append(true).open(path) {
            Ok(file) => {
                self.log = Some(Log {
                    path: path.to_owned(),
                    file,
                    lines: self.by_name.len(),
                });
            }
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "stand-in table not writable; names are not kept across restarts");
            }
        }
    }

    /// The whole table as file text, oldest use first.
    fn snapshot(&self) -> String {
        self.lru
            .values()
            .filter_map(|&offset| {
                let entry = self.slots.get(slot(offset))?.as_ref()?;
                Some(format!("{} {}\n", address(offset), entry.name))
            })
            .collect()
    }

    /// Ends a compaction: the lines appended since the snapshot go after it, and appending goes
    /// on. A failed rewrite leaves the old file, which then gets those lines too.
    fn finish_compaction(&mut self, result: io::Result<()>) {
        let Some(Pending { path, since }) = self.pending.take() else {
            return;
        };
        if let Err(err) = result {
            tracing::warn!(path = %path.display(), error = %err, "stand-in table not compacted");
        }
        match OpenOptions::new().create(true).append(true).open(&path) {
            Ok(mut file) => {
                if let Err(err) = file.write_all(since.as_bytes()) {
                    tracing::warn!(path = %path.display(), error = %err, "stand-in table not written; names are not kept across restarts");
                    return;
                }
                self.log = Some(Log {
                    path,
                    file,
                    lines: self.by_name.len(),
                });
            }
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "stand-in table not writable; names are not kept across restarts");
            }
        }
    }

    /// Opens a lost table file again, at most once per [`REOPEN_AFTER`]: the file is rewritten
    /// from memory first (off the lock, like any compaction), so it holds the names given out
    /// while it was lost.
    fn reopen_log(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        if Instant::now() < self.reopen_at {
            return;
        }
        self.reopen_at = Instant::now() + REOPEN_AFTER;
        self.start_compaction(path);
    }

    /// Takes the snapshot for a compaction; the caller of [`Inner::address_for`] writes it.
    fn start_compaction(&mut self, path: PathBuf) {
        self.log = None;
        self.pending = Some(Pending {
            path: path.clone(),
            since: String::new(),
        });
        self.job = Some((path, self.snapshot()));
    }

    fn append(&mut self, offset: u32, name: &str) {
        let line = format!("{} {name}\n", address(offset));
        if let Some(pending) = self.pending.as_mut() {
            pending.since.push_str(&line);
            return;
        }
        if self.log.is_none() {
            self.reopen_log();
            return;
        }
        let Some(log) = self.log.as_mut() else {
            return;
        };
        if let Err(err) = log.file.write_all(line.as_bytes()) {
            tracing::warn!(path = %log.path.display(), error = %err, "stand-in table not written; names are not kept across restarts");
            self.log = None;
            self.reopen_at = Instant::now() + REOPEN_AFTER;
            return;
        }
        log.lines += 1;
        if log.lines > 2 * self.by_name.len() + 1024 {
            let path = log.path.clone();
            self.start_compaction(path);
        }
    }
}

/// Writes `text` to a temporary file and moves it over `path`.
///
/// Not synced: the table is a cache (its appended lines are not synced either), so a crash that
/// loses it costs only the old names.
fn write_table(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    // A leftover of a crash or of a failed rename goes first: the owner-only create refuses an
    // existing file.
    let _ = fs::remove_file(&tmp);
    puddle_fs::private::create_file(&tmp)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .and_then(|()| fs::rename(&tmp, path))
}

/// A random offset of the ring (the first one when the system has no randomness).
fn random_start(limit: u32) -> u32 {
    let mut bytes = [0u8; 4];
    if getrandom::fill(&mut bytes).is_err() {
        return FIRST;
    }
    FIRST + u32::from_ne_bytes(bytes) % limit.clamp(1, CAPACITY_U32)
}

const CAPACITY_U32: u32 = LAST - FIRST + 1;

#[cfg(test)]
mod tests;

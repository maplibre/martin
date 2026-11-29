//! The records between the phases: per-worker buffers spill sorted runs of `(SortKey, record)` pairs to
//! temp files or memory, and a loser-tree merge streams all runs back in key order, grouped by tile.

#[forbid(unsafe_code)]
mod group;
#[forbid(unsafe_code)]
mod key;
#[forbid(unsafe_code)]
mod merge;
#[forbid(unsafe_code)]
pub(crate) mod record;
mod run;

use std::mem;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use rayon::iter::{IndexedParallelIterator as _, IntoParallelIterator as _, ParallelIterator as _};
use run::{Run, RunWriter, SpillFile};

use crate::progress::{Progress, Stage};
#[cfg(feature = "internals")]
pub use crate::sort::group::LayerRecordRef;
pub use crate::sort::group::{TileBatches, TileGrouper, TileRecords};
pub use crate::sort::key::{LayerId, Seq, SortKey};
pub use crate::sort::merge::Merger;
use crate::{TileGenError, TileGenResult};

#[derive(Clone, Debug)]
pub struct SortConfig {
    pub temp_dirs: Vec<PathBuf>,
    /// Bytes one [`SortBuffer`] holds (records plus index) before it spills a run; at most 4 GiB.
    pub buffer_bytes: usize,
    /// Most runs merged at once; beyond that, groups are first merged into intermediate runs.
    pub max_fan_in: usize,
}

impl SortConfig {
    /// The index is counted twice: the radix sort needs a scratch copy of it.
    const fn index_bytes(entries: usize) -> usize {
        entries * 2 * size_of::<Entry>()
    }

    const fn max_entries(&self) -> usize {
        self.buffer_bytes.div_ceil(Self::index_bytes(1))
    }
}

/// Shared by all workers; each worker sorts into its own [`SortBuffer`].
pub struct Sorter {
    spill: Spill,
    runs: Mutex<Vec<Run>>,
    next_run: AtomicU32,
    /// Bytes of every run spilled so far.
    spilled_bytes: AtomicU64,
}

/// Where full buffers spill their sorted runs.
enum Spill {
    Disk(SortConfig),
    /// For renders small enough to need no temp files: buffers grow as records arrive, and a spilled
    /// buffer becomes a run as it is.
    Memory,
}

impl Sorter {
    pub fn new(config: SortConfig) -> TileGenResult<Self> {
        if config.temp_dirs.is_empty() {
            return Err(TileGenError::InvalidSortConfig(
                "at least one temp directory is required",
            ));
        }
        if config.max_fan_in < 2 {
            return Err(TileGenError::InvalidSortConfig("max fan-in must be at least 2"));
        }
        if config.buffer_bytes > u32::MAX as usize {
            return Err(TileGenError::InvalidSortConfig("buffer must be at most 4 GiB"));
        }
        Ok(Self {
            spill: Spill::Disk(config),
            runs: Mutex::default(),
            next_run: AtomicU32::default(),
            spilled_bytes: AtomicU64::default(),
        })
    }

    /// A sorter that keeps every run in memory.
    #[must_use]
    pub fn in_memory() -> Self {
        Self {
            spill: Spill::Memory,
            runs: Mutex::default(),
            next_run: AtomicU32::default(),
            spilled_bytes: AtomicU64::default(),
        }
    }

    #[must_use]
    pub fn buffer(&self) -> SortBuffer<'_> {
        SortBuffer::new(self)
    }

    /// Runs spilled so far, and their bytes.
    #[must_use]
    pub fn spilled(&self) -> (u64, u64) {
        (
            u64::from(self.next_run.load(Ordering::Relaxed)),
            self.spilled_bytes.load(Ordering::Relaxed),
        )
    }

    /// Call after every [`SortBuffer`] was finished. Temp files are first merged down to
    /// `max_fan_in` runs, counting the records combined in `progress`; runs in memory are all merged at once.
    pub fn merge(mut self, progress: &Progress) -> TileGenResult<Merger> {
        let mut runs = mem::take(self.runs.get_mut().unwrap_or_else(PoisonError::into_inner));
        runs.sort_unstable_by_key(|run| run.index);
        let Spill::Disk(config) = &self.spill else {
            return Merger::new(runs);
        };
        let fan_in = config.max_fan_in;
        while let Some(span) = cheapest_span(&runs, fan_in) {
            progress.enter(Stage::Combine);
            progress.add_combine_records(runs[span.clone()].iter().map(Run::records).sum());
            let merged = runs
                .drain(span.clone())
                .collect::<Vec<_>>()
                .into_par_iter()
                .chunks(fan_in)
                .map(|group| merge_group(config, group, progress))
                .collect::<TileGenResult<Vec<_>>>()?;
            runs.splice(span.start..span.start, merged);
        }
        Merger::new(runs)
    }

    /// Call after every [`SortBuffer`] was finished: the tiles, in batches of `batch_tiles`.
    /// Records combined into longer runs first are counted in `progress`.
    pub fn into_tiles(self, batch_tiles: usize, progress: &Progress) -> TileGenResult<TileBatches> {
        Ok(TileBatches::new(TileGrouper::new(self.merge(progress)?), batch_tiles))
    }
}

/// Records a combining merge takes before counting them in the progress.
const COMBINE_REPORT_RECORDS: u64 = 1 << 16;

/// Merges `group` into one new temp file, counting its records in `progress`.
fn merge_group(config: &SortConfig, group: Vec<Run>, progress: &Progress) -> TileGenResult<Run> {
    let mut out = RunWriter::append(temp_file(config, group[0].index)?, group[0].index)?;
    let mut merger = Merger::new(group)?;
    let mut reported = 0;
    while let Some((key, record)) = merger.peek() {
        out.write(key, record)?;
        merger.advance()?;
        if merger.merged() - reported >= COMBINE_REPORT_RECORDS {
            progress.add_combined_records(merger.merged() - reported);
            reported = merger.merged();
        }
    }
    progress.add_combined_records(merger.merged() - reported);
    out.finish()
}

/// A new temp file starting with run `index`, spread over the configured directories.
fn temp_file(config: &SortConfig, index: u32) -> TileGenResult<Arc<SpillFile>> {
    let dirs = &config.temp_dirs;
    let dir = dirs
        .get((index as usize).checked_rem(dirs.len()).unwrap_or_default())
        .ok_or(TileGenError::InvalidSortConfig(
            "at least one temp directory is required",
        ))?;
    let file = tempfile::tempfile_in(dir)?;
    Ok(Arc::new(SpillFile::new(file)))
}

/// The adjacent runs to merge next, in groups of `fan_in`: the fewest bytes that leave `fan_in` runs.
/// Adjacent, so ties between runs still break in push order. Past `fan_in²` runs it is every run.
fn cheapest_span(runs: &[Run], fan_in: usize) -> Option<Range<usize>> {
    let excess = runs.len().checked_sub(fan_in).filter(|&excess| excess > 0)?;
    let width = (excess + excess.div_ceil(fan_in - 1)).min(runs.len());
    let (start, _) = runs
        .windows(width)
        .map(|span| span.iter().map(|run| run.bytes).sum::<u64>())
        .enumerate()
        .min_by_key(|&(_, bytes)| bytes)?;
    Some(start..start + width)
}

/// A worker's in-memory batch. Records stay where they were encoded; only the index is sorted.
/// Spilling to disk, both vectors are allocated at their ceiling, so the buffer never outgrows its
/// budget by regrowing, and every run is appended to one temp file.
pub struct SortBuffer<'a> {
    sorter: &'a Sorter,
    file: Option<Arc<SpillFile>>,
    limit: usize,
    data: Vec<u8>,
    entries: Vec<Entry>,
    seq_sorted: bool,
}

impl<'a> SortBuffer<'a> {
    fn new(sorter: &'a Sorter) -> Self {
        let (limit, data, entries) = match &sorter.spill {
            Spill::Disk(config) => (
                config.buffer_bytes,
                Vec::with_capacity(config.buffer_bytes),
                Vec::with_capacity(config.max_entries()),
            ),
            Spill::Memory => (u32::MAX as usize, Vec::new(), Vec::new()),
        };
        Self {
            sorter,
            file: None,
            limit,
            data,
            entries,
            seq_sorted: true,
        }
    }

    #[cfg(any(test, feature = "internals"))]
    pub fn push(&mut self, key: SortKey, record: &[u8]) -> TileGenResult<()> {
        self.push_with(key, |data| data.extend_from_slice(record))
    }

    pub fn push_with(&mut self, key: SortKey, encode: impl FnOnce(&mut Vec<u8>)) -> TileGenResult<()> {
        let offset = self.data.len();
        encode(&mut self.data);
        let len = self.data.len() - offset;
        let len32 = u32::try_from(len).map_err(|_too_large| TileGenError::RecordTooLarge(len))?;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "spilling keeps data below the buffer's limit, at most 4 GiB"
        )]
        let entry = Entry {
            key,
            offset: offset as u32,
            len: len32,
        };
        if let Some(last) = self.entries.last() {
            self.seq_sorted &= last.key.seq() <= key.seq();
        }
        self.entries.push(entry);
        if self.footprint() >= self.limit {
            self.spill()?;
        }
        Ok(())
    }

    pub fn finish(mut self) -> TileGenResult<()> {
        if self.entries.is_empty() { Ok(()) } else { self.spill() }
    }

    fn footprint(&self) -> usize {
        self.data.len() + SortConfig::index_bytes(self.entries.len())
    }

    fn spill(&mut self) -> TileGenResult<()> {
        if self.seq_sorted {
            radsort::sort_by_key(&mut self.entries, |entry| entry.key.words().0);
        } else {
            radsort::sort_by_key(&mut self.entries, |entry| entry.key.words());
        }
        let sorter = self.sorter;
        let index = sorter.next_run.fetch_add(1, Ordering::Relaxed);
        let run = match &sorter.spill {
            Spill::Disk(config) => {
                let file = match &self.file {
                    Some(file) => Arc::clone(file),
                    None => Arc::clone(self.file.insert(temp_file(config, index)?)),
                };
                let mut out = RunWriter::append(file, index)?;
                for entry in &self.entries {
                    out.write(entry.key, &self.data[entry.offset as usize..][..entry.len as usize])?;
                }
                self.data.clear();
                self.entries.clear();
                out.finish()?
            }
            Spill::Memory => Run::in_memory(index, mem::take(&mut self.data), mem::take(&mut self.entries)),
        };
        sorter.spilled_bytes.fetch_add(run.bytes, Ordering::Relaxed);
        sorter.runs.lock().unwrap_or_else(PoisonError::into_inner).push(run);
        self.seq_sorted = true;
        Ok(())
    }
}

/// 24 bytes, since [`SortKey`] is two words and carries no `u128` alignment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Entry {
    key: SortKey,
    offset: u32,
    len: u32,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tile::pyramid_base;
    use crate::{MAX_ZOOM, TileId};

    pub(crate) fn random_keys(n: usize, spread: u64) -> impl Iterator<Item = SortKey> {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        std::iter::repeat_with(move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let tile = TileId::new((state >> 8) % spread.min(pyramid_base(MAX_ZOOM + 1))).unwrap();
            let layer = LayerId::new(u8::try_from(state >> 62).unwrap());
            SortKey::new(tile, layer, Seq::new(0, state & 0xff).unwrap())
        })
        .take(n)
    }

    fn sorter(dir: &tempfile::TempDir, buffer_bytes: usize, max_fan_in: usize) -> Sorter {
        Sorter::new(SortConfig {
            temp_dirs: vec![dir.path().to_path_buf()],
            buffer_bytes,
            max_fan_in,
        })
        .unwrap()
    }

    fn drain(mut merger: Merger) -> Vec<(SortKey, Vec<u8>)> {
        let mut out = Vec::new();
        while let Some((key, record)) = merger.peek() {
            out.push((key, record.to_vec()));
            merger.advance().unwrap();
        }
        out
    }

    fn records(n: usize) -> Vec<(SortKey, Vec<u8>)> {
        random_keys(n, 50)
            .enumerate()
            .map(|(i, key)| (key, format!("{i}").into_bytes()))
            .collect()
    }

    #[test]
    fn equals_stable_in_memory_sort() {
        let dir = tempfile::tempdir().unwrap();
        for (buffer_bytes, fan_in) in [(1 << 26, 64), (2000, 3), (2000, 40), (300, 2)] {
            let input = records(3000);
            let sorter = sorter(&dir, buffer_bytes, fan_in);
            let mut buffer = sorter.buffer();
            for (key, record) in &input {
                buffer.push(*key, record).unwrap();
            }
            buffer.finish().unwrap();
            let mut expected = input;
            expected.sort_by_key(|(key, _)| *key);
            assert_eq!(
                drain(sorter.merge(&Progress::default()).unwrap()),
                expected,
                "buffer={buffer_bytes} fan_in={fan_in}"
            );
        }
    }

    #[test]
    fn keeps_each_workers_push_order_across_threads() {
        let dir = tempfile::tempdir().unwrap();
        let sorter = sorter(&dir, 500, 4);
        let workers: Vec<Vec<_>> = (0..4)
            .map(|w| {
                records(800)
                    .into_iter()
                    .map(|(k, record)| {
                        let seq = Seq::new(w, k.seq().row()).unwrap();
                        (SortKey::new(k.tile_id(), k.layer(), seq), record)
                    })
                    .collect()
            })
            .collect();
        std::thread::scope(|scope| {
            for input in &workers {
                let mut buffer = sorter.buffer();
                scope.spawn(move || {
                    for (key, record) in input {
                        buffer.push(*key, record).unwrap();
                    }
                    buffer.finish().unwrap();
                });
            }
        });
        let mut expected = workers.concat();
        expected.sort_by_key(|(key, _)| *key);
        assert_eq!(drain(sorter.merge(&Progress::default()).unwrap()), expected);
    }

    #[test]
    fn merges_runs_of_uneven_size_in_push_order() {
        let dir = tempfile::tempdir().unwrap();
        let sorter = sorter(&dir, 1000, 7);
        let input: Vec<_> = random_keys(80, 5)
            .enumerate()
            .map(|(i, key)| (key, format!("{i:052}").into_bytes()))
            .collect();
        for batch in [&input[..35], &input[35..50], &input[50..]] {
            let mut buffer = sorter.buffer();
            for (key, record) in batch {
                buffer.push(*key, record).unwrap();
            }
            buffer.finish().unwrap();
        }
        let mut expected = input;
        expected.sort_by_key(|(key, _)| *key);
        assert_eq!(drain(sorter.merge(&Progress::default()).unwrap()), expected);
    }

    #[cfg(unix)]
    #[test]
    fn merges_more_runs_at_once_than_files_may_be_open() {
        use rustix::process::{Resource, getrlimit, setrlimit};
        let mut limit = getrlimit(Resource::Nofile);
        limit.current = Some(256);
        setrlimit(Resource::Nofile, limit).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let sorter = sorter(&dir, 1, 4096);
        let input = records(1000);
        let mut buffer = sorter.buffer();
        for (key, record) in &input {
            buffer.push(*key, record).unwrap();
        }
        buffer.finish().unwrap();
        let mut expected = input;
        expected.sort_by_key(|(key, _)| *key);
        assert_eq!(drain(sorter.merge(&Progress::default()).unwrap()), expected);
    }

    #[test]
    fn empty_input() {
        let dir = tempfile::tempdir().unwrap();
        let sorter = sorter(&dir, 1000, 2);
        sorter.buffer().finish().unwrap();
        assert_eq!(drain(sorter.merge(&Progress::default()).unwrap()), Vec::new());
    }

    #[test]
    fn a_memory_sorter_keeps_each_workers_push_order_across_threads() {
        let sorter = Sorter::in_memory();
        let workers: Vec<Vec<_>> = (0..4)
            .map(|w| {
                records(800)
                    .into_iter()
                    .map(|(k, record)| {
                        let seq = Seq::new(w, k.seq().row()).unwrap();
                        (SortKey::new(k.tile_id(), k.layer(), seq), record)
                    })
                    .collect()
            })
            .collect();
        std::thread::scope(|scope| {
            for input in &workers {
                let mut buffer = sorter.buffer();
                scope.spawn(move || {
                    for (key, record) in input {
                        buffer.push(*key, record).unwrap();
                    }
                    buffer.finish().unwrap();
                });
            }
        });
        let mut expected = workers.concat();
        expected.sort_by_key(|(key, _)| *key);
        assert_eq!(drain(sorter.merge(&Progress::default()).unwrap()), expected);
    }

    #[test]
    fn a_memory_sorter_merges_every_finished_buffer_in_push_order() {
        let sorter = Sorter::in_memory();
        let input: Vec<_> = random_keys(80, 5)
            .enumerate()
            .map(|(i, key)| (key, format!("{i:052}").into_bytes()))
            .collect();
        for batch in [&input[..35], &input[35..50], &input[50..]] {
            let mut buffer = sorter.buffer();
            for (key, record) in batch {
                buffer.push(*key, record).unwrap();
            }
            buffer.finish().unwrap();
        }
        let mut expected = input;
        expected.sort_by_key(|(key, _)| *key);
        assert_eq!(drain(sorter.merge(&Progress::default()).unwrap()), expected);
    }

    #[test]
    fn an_empty_memory_sorter_yields_nothing() {
        let sorter = Sorter::in_memory();
        sorter.buffer().finish().unwrap();
        assert_eq!(drain(sorter.merge(&Progress::default()).unwrap()), Vec::new());
    }

    #[test]
    fn rejects_invalid_config() {
        let config = SortConfig {
            temp_dirs: Vec::new(),
            buffer_bytes: 1,
            max_fan_in: 2,
        };
        assert!(matches!(Sorter::new(config), Err(TileGenError::InvalidSortConfig(_))));
    }
}

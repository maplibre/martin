//! Several sources read as one: their tables and partitions numbered one source after another.

use std::fmt;
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use crate::plan::{Plan, PlanError, TableDef};
use crate::props::KeyInterner;
use crate::source::{FeatureBatch, FeatureReader, FeatureSource, SourceError, SourceResult};

/// Sources read as one, under one plan of all their tables. The tables and the partitions of each source come after
/// those of the sources before it, so a source's layers and its features follow those of the sources before it.
pub struct SourceChain {
    plan: Plan,
    parts: Vec<Part>,
    partitions: u32,
}

/// One source of a chain, and where its tables and partitions start in the chain's numbering.
struct Part {
    source: Box<dyn FeatureSource + Send>,
    /// The plan's number of the source's first table.
    first_table: usize,
    /// How many tables the source reads.
    tables: usize,
    /// The chain's number of the source's first partition.
    first_partition: u32,
}

impl SourceChain {
    /// Chains `sources` in the order given, each with the tables it was made to read, in its own order.
    ///
    /// # Errors
    /// If the tables of all sources together are not a valid plan, e.g. when two have a layer of the same name.
    pub fn new(sources: Vec<(Box<dyn FeatureSource + Send>, Vec<TableDef>)>) -> Result<Self, PlanError> {
        let mut defs = Vec::new();
        let mut parts = Vec::with_capacity(sources.len());
        let mut partitions = 0u32;
        for (source, tables) in sources {
            parts.push(Part {
                first_table: defs.len(),
                tables: tables.len(),
                first_partition: partitions,
                source,
            });
            partitions = partitions
                .checked_add(parts.last().map_or(0, |part| part.source.partitions()))
                .expect("fewer than 2^32 partitions");
            defs.extend(tables);
        }
        Ok(Self {
            plan: Plan::new(defs)?,
            parts,
            partitions,
        })
    }

    /// The plan of every source's tables, which the chain's batches are numbered for.
    #[must_use]
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// The position of the part that reads `partition`.
    fn part_of(&self, partition: u32) -> SourceResult<usize> {
        if partition >= self.partitions {
            return Err(SourceError::UnknownPartition(partition));
        }
        Ok(self.parts.partition_point(|part| part.first_partition <= partition) - 1)
    }
}

impl Part {
    /// Reads the chain's `partition` through `reader`, or the source itself without one, renumbering its batches.
    fn read(
        &self,
        reader: Option<&mut (dyn FeatureReader + '_)>,
        partition: u32,
        keys: &[KeyInterner],
        emit: &mut dyn FnMut(FeatureBatch) -> SourceResult<()>,
    ) -> SourceResult<()> {
        let keys = keys
            .get(self.first_table..self.first_table + self.tables)
            .ok_or_else(|| SourceError::Other("the chain has fewer key sets than tables".into()))?;
        let mut renumbered = |mut batch: FeatureBatch| {
            batch.table = u16::try_from(self.first_table + usize::from(batch.table))
                .map_err(|error| SourceError::Other(Box::new(error)))?;
            batch.partition = partition;
            emit(batch)
        };
        let own = partition - self.first_partition;
        match reader {
            Some(reader) => reader.read(own, keys, &mut renumbered),
            None => self.source.read(own, keys, &mut renumbered),
        }
    }
}

impl FeatureSource for SourceChain {
    fn partitions(&self) -> u32 {
        self.partitions
    }

    /// The sum of every source's estimate, if each has one.
    fn estimated_features(&self) -> Option<u64> {
        self.parts.iter().map(|part| part.source.estimated_features()).sum()
    }

    fn read(
        &self,
        partition: u32,
        keys: &[KeyInterner],
        emit: &mut dyn FnMut(FeatureBatch) -> SourceResult<()>,
    ) -> SourceResult<()> {
        self.parts[self.part_of(partition)?].read(None, partition, keys, emit)
    }

    /// As many readers as the source with partitions that opens the most. They share the readers of every source:
    /// a partition is read through a free reader of its source, waiting for one, so a source that opened fewer
    /// readers still reads every partition through them, from one consistent state. A source that opened none is
    /// read through [`FeatureSource::read`].
    fn open_readers(&self, count: usize) -> SourceResult<Vec<Box<dyn FeatureReader + '_>>> {
        let mut pools = Vec::with_capacity(self.parts.len());
        for part in &self.parts {
            let readers = if part.source.partitions() == 0 {
                Vec::new()
            } else {
                part.source.open_readers(count)?
            };
            pools.push(ReaderPool {
                opened: readers.len(),
                free: Mutex::new(readers),
                returned: Condvar::new(),
            });
        }
        let most = pools.iter().map(|pool| pool.opened).max().unwrap_or(0).max(1);
        let pools: Arc<[ReaderPool<'_>]> = pools.into();
        Ok((0..most)
            .map(|_| {
                Box::new(ChainReader {
                    chain: self,
                    pools: Arc::clone(&pools),
                }) as Box<dyn FeatureReader + '_>
            })
            .collect())
    }

    /// Finishes every source, in order, failing on the first that fails.
    fn finish(&self) -> SourceResult<()> {
        self.parts.iter().try_for_each(|part| part.source.finish())
    }
}

/// The readers one source opened, shared by the chain's readers.
struct ReaderPool<'a> {
    /// How many readers the source opened.
    opened: usize,
    /// The readers no chain reader is reading through.
    free: Mutex<Vec<Box<dyn FeatureReader + 'a>>>,
    /// Signalled when a reader is put back into `free`.
    returned: Condvar,
}

impl<'a> ReaderPool<'a> {
    /// A free reader, waiting until one is put back; `None` if the source opened none.
    fn take(&self) -> Option<Box<dyn FeatureReader + 'a>> {
        if self.opened == 0 {
            return None;
        }
        let mut free = self.free.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(reader) = free.pop() {
                return Some(reader);
            }
            free = self.returned.wait(free).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Puts `reader` back for the next partition of its source.
    fn put_back(&self, reader: Box<dyn FeatureReader + 'a>) {
        self.free.lock().unwrap_or_else(PoisonError::into_inner).push(reader);
        self.returned.notify_one();
    }
}

/// One reader thread of a chain, reading each partition through a reader of its source.
struct ChainReader<'a> {
    chain: &'a SourceChain,
    pools: Arc<[ReaderPool<'a>]>,
}

impl FeatureReader for ChainReader<'_> {
    fn read(
        &mut self,
        partition: u32,
        keys: &[KeyInterner],
        emit: &mut dyn FnMut(FeatureBatch) -> SourceResult<()>,
    ) -> SourceResult<()> {
        let index = self.chain.part_of(partition)?;
        let pool = &self.pools[index];
        let mut reader = pool.take();
        let result = self.chain.parts[index].read(reader.as_deref_mut(), partition, keys, emit);
        if let Some(reader) = reader {
            pool.put_back(reader);
        }
        result
    }
}

impl fmt::Debug for SourceChain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SourceChain")
            .field("sources", &self.parts.len())
            .field("partitions", &self.partitions)
            .finish_non_exhaustive()
    }
}

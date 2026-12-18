//! Owned sample storage. Payload allocation and cache management run only on
//! the session owner; the process callback only moves prepared buffers.
use crossbeam_queue::ArrayQueue;
use std::{
    ops::{Deref, DerefMut},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

pub(super) const SAMPLE_BUFFER_COUNT: usize = 3;
// Compatibility for fixtures: this is callback spare capacity, not retention.
#[cfg(test)]
pub(super) const NDARRAY_SAMPLE_BUFFER_COUNT: usize = SAMPLE_BUFFER_COUNT;
pub(in crate::pipewire_worker) const MAX_SAMPLE_BYTE_COUNT: usize = 128 * 1024 * 1024;
const MAX_SAMPLE_POOL_BYTES: usize = 512 * 1024 * 1024;
// Besides the byte bound, bound bookkeeping for very small sample formats.
const MAX_SAMPLE_ALLOCATIONS: usize = 4096;
const MAX_PREPARED_SAMPLES: usize = 25;
// Leave room for acquisition boundaries in the 14-entry callback queue.
pub(super) const TELEMETRY_BATCH: usize = 8;

pub(super) fn prepared_sample_target(selection_mask: u16, collect_group: bool) -> usize {
    let selectors = (selection_mask & 0x1ff).count_ones() as usize;
    if selectors == 0 && !collect_group {
        return 0;
    }
    // Replacement plus the requested latest selections. Coherent collection
    // additionally admits four historical exposures, an older published tuple,
    // and a consumer poll overlapping publication.
    let history = if collect_group { 6 } else { 0 };
    (2 * selectors + 1 + history).max(SAMPLE_BUFFER_COUNT)
}
static SAMPLE_MEMORY: LazyLock<Arc<SampleMemory>> =
    LazyLock::new(|| SampleMemory::new(MAX_SAMPLE_POOL_BYTES, MAX_SAMPLE_ALLOCATIONS));

/// Actual payload capacities, including prepared and retired generations.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SampleMemoryStats {
    pub allocated_bytes: usize,
    pub in_use_bytes: usize,
    pub recycled_bytes: usize,
    pub high_water_bytes: usize,
    pub allocation_count: usize,
}

pub fn sample_memory_stats() -> SampleMemoryStats {
    SAMPLE_MEMORY.stats()
}

#[derive(Debug)]
struct SampleMemory {
    byte_limit: usize,
    allocation_limit: usize,
    // Every allocated Vec owns one of allocation_limit slots. A returning Vec
    // cannot overflow this queue: it itself occupies a slot outside the queue.
    recycled: ArrayQueue<Vec<u8>>,
    // Never touched by process callbacks or SampleBytes::drop.
    administration: Mutex<()>,
    allocated: AtomicUsize,
    in_use: AtomicUsize,
    recycled_bytes: AtomicUsize,
    high_water: AtomicUsize,
    allocations: AtomicUsize,
}

impl SampleMemory {
    fn new(byte_limit: usize, allocation_limit: usize) -> Arc<Self> {
        Arc::new(Self {
            byte_limit,
            allocation_limit,
            recycled: ArrayQueue::new(allocation_limit),
            administration: Mutex::new(()),
            allocated: AtomicUsize::new(0),
            in_use: AtomicUsize::new(0),
            recycled_bytes: AtomicUsize::new(0),
            high_water: AtomicUsize::new(0),
            allocations: AtomicUsize::new(0),
        })
    }

    fn stats(&self) -> SampleMemoryStats {
        SampleMemoryStats {
            allocated_bytes: self.allocated.load(Ordering::Relaxed),
            in_use_bytes: self.in_use.load(Ordering::Relaxed),
            recycled_bytes: self.recycled_bytes.load(Ordering::Relaxed),
            high_water_bytes: self.high_water.load(Ordering::Relaxed),
            allocation_count: self.allocations.load(Ordering::Relaxed),
        }
    }

    fn recycle(&self, bytes: Vec<u8>) {
        let capacity = bytes.capacity();
        self.recycled_bytes.fetch_add(capacity, Ordering::Relaxed);
        if let Err(bytes) = self.recycled.push(bytes) {
            // Impossible under the allocation-slot invariant. Preserve the
            // callback's no-payload-deallocation guarantee even on corruption.
            std::mem::forget(bytes);
            debug_assert!(false, "sample allocation slot accounting violated");
        }
    }

    fn pop_recycled(&self) -> Option<Vec<u8>> {
        let bytes = self.recycled.pop()?;
        self.recycled_bytes
            .fetch_sub(bytes.capacity(), Ordering::Relaxed);
        Some(bytes)
    }

    fn release(&self, bytes: Vec<u8>) {
        let capacity = bytes.capacity();
        // Off-callback only. Drop before releasing admission.
        drop(bytes);
        self.allocated.fetch_sub(capacity, Ordering::Relaxed);
        self.allocations.fetch_sub(1, Ordering::Relaxed);
    }

    fn prepare(self: &Arc<Self>, byte_count: usize) -> Option<SampleBytes> {
        let _guard = self
            .administration
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        // Reuse equal capacities across streams and formats. Discard other
        // capacities off-callback: oversized allocations must not strand small
        // sources, and undersized allocations cannot satisfy this format.
        for _ in 0..self.allocation_limit {
            let Some(mut bytes) = self.pop_recycled() else {
                break;
            };
            if bytes.capacity() == byte_count {
                bytes.resize(byte_count, 0);
                return Some(SampleBytes {
                    bytes,
                    memory: Some(Arc::clone(self)),
                    checked_out: false,
                    pool_count: None,
                    pool_in_use: None,
                });
            }
            self.release(bytes);
        }
        let current = self.allocated.load(Ordering::Relaxed);
        if byte_count > self.byte_limit.saturating_sub(current)
            || self.allocations.load(Ordering::Relaxed) >= self.allocation_limit
        {
            return None;
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(byte_count).ok()?;
        let capacity = bytes.capacity();
        if capacity > self.byte_limit.saturating_sub(current) {
            return None;
        }
        bytes.resize(byte_count, 0);
        let total = self.allocated.fetch_add(capacity, Ordering::Relaxed) + capacity;
        self.allocations.fetch_add(1, Ordering::Relaxed);
        self.high_water.fetch_max(total, Ordering::Relaxed);
        Some(SampleBytes {
            bytes,
            memory: Some(Arc::clone(self)),
            checked_out: false,
            pool_count: None,
            pool_in_use: None,
        })
    }

    fn trim_recycled(&self) {
        let _guard = self
            .administration
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        for _ in 0..self.allocation_limit {
            let Some(bytes) = self.pop_recycled() else {
                break;
            };
            self.release(bytes);
        }
    }
}

/// Drop returns a payload to the shared bounded queue without allocating,
/// resizing, locking, or freeing it. Native PipeWire leases are never stored.
#[derive(Debug, Default)]
pub(super) struct SampleBytes {
    bytes: Vec<u8>,
    memory: Option<Arc<SampleMemory>>,
    checked_out: bool,
    pool_count: Option<Arc<AtomicUsize>>,
    pool_in_use: Option<Arc<AtomicUsize>>,
}

impl SampleBytes {
    fn set_checked_out(&mut self, checked_out: bool) {
        if self.checked_out == checked_out {
            return;
        }
        if let Some(memory) = &self.memory {
            if checked_out {
                memory
                    .in_use
                    .fetch_add(self.bytes.capacity(), Ordering::Relaxed);
            } else {
                memory
                    .in_use
                    .fetch_sub(self.bytes.capacity(), Ordering::Relaxed);
            }
        }
        if let Some(in_use) = &self.pool_in_use {
            if checked_out {
                in_use.fetch_add(1, Ordering::Relaxed);
            } else {
                in_use.fetch_sub(1, Ordering::Relaxed);
            }
        }
        self.checked_out = checked_out;
    }
}

impl Deref for SampleBytes {
    type Target = [u8];
    fn deref(&self) -> &Self::Target {
        &self.bytes
    }
}
impl DerefMut for SampleBytes {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.bytes
    }
}
#[cfg(any(test, feature = "test-support"))]
impl From<Vec<u8>> for SampleBytes {
    fn from(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            memory: None,
            checked_out: false,
            pool_count: None,
            pool_in_use: None,
        }
    }
}
impl Drop for SampleBytes {
    fn drop(&mut self) {
        self.set_checked_out(false);
        if let Some(memory) = &self.memory {
            memory.recycle(std::mem::take(&mut self.bytes));
        }
        // Publish global availability before releasing local admission. The
        // owner may then replenish from this cache instead of allocating an
        // extra payload while the returning allocation is still in transit.
        if let Some(count) = self.pool_count.take() {
            count.fetch_sub(1, Ordering::Release);
        }
    }
}

#[derive(Debug)]
pub struct ReusableBytes {
    pub(super) bytes: SampleBytes,
    pub(super) pool: Option<Arc<SampleBufferPool>>,
}
#[cfg(any(test, feature = "test-support"))]
impl ReusableBytes {
    pub fn for_test(bytes: Vec<u8>) -> Self {
        Self {
            bytes: bytes.into(),
            pool: None,
        }
    }
}
impl Deref for ReusableBytes {
    type Target = [u8];
    fn deref(&self) -> &Self::Target {
        &self.bytes
    }
}
impl Drop for ReusableBytes {
    fn drop(&mut self) {
        if let Some(pool) = &self.pool {
            pool.recycle(std::mem::take(&mut self.bytes));
        }
    }
}

#[derive(Debug)]
pub(super) struct SampleBufferPool {
    pub(super) telemetry: bool,
    pub(super) byte_count: usize,
    pub(super) available: ArrayQueue<SampleBytes>,
    memory: Arc<SampleMemory>,
    admitted: Arc<AtomicUsize>,
    in_use: Arc<AtomicUsize>,
    retired: AtomicBool,
}
impl SampleBufferPool {
    #[cfg(test)]
    pub(super) fn new(byte_count: usize) -> Result<Arc<Self>, String> {
        Self::with_byte_limit(byte_count, MAX_SAMPLE_BYTE_COUNT)
    }
    #[cfg(test)]
    pub(super) fn with_byte_limit(
        byte_count: usize,
        byte_limit: usize,
    ) -> Result<Arc<Self>, String> {
        Self::with_buffer_count(byte_count, byte_limit, SAMPLE_BUFFER_COUNT)
    }
    #[cfg(test)]
    pub(super) fn with_buffer_count(
        byte_count: usize,
        byte_limit: usize,
        count: usize,
    ) -> Result<Arc<Self>, String> {
        Self::with_memory(byte_count, byte_limit, count, Arc::clone(&SAMPLE_MEMORY))
    }
    pub(super) fn with_prepared_limit(
        byte_count: usize,
        byte_limit: usize,
        telemetry: bool,
    ) -> Result<Arc<Self>, String> {
        let pool = Self::allocate(
            byte_count,
            byte_limit,
            MAX_PREPARED_SAMPLES,
            Arc::clone(&SAMPLE_MEMORY),
            telemetry,
        )?;
        pool.maintain(1, false);
        Ok(pool)
    }
    #[cfg(test)]
    fn with_memory(
        byte_count: usize,
        byte_limit: usize,
        count: usize,
        memory: Arc<SampleMemory>,
    ) -> Result<Arc<Self>, String> {
        let pool = Self::create(byte_count, byte_limit, count, memory)?;
        pool.replenish();
        Ok(pool)
    }
    #[cfg(test)]
    fn create(
        byte_count: usize,
        byte_limit: usize,
        count: usize,
        memory: Arc<SampleMemory>,
    ) -> Result<Arc<Self>, String> {
        Self::allocate(byte_count, byte_limit, count, memory, false)
    }
    fn allocate(
        byte_count: usize,
        byte_limit: usize,
        count: usize,
        memory: Arc<SampleMemory>,
        telemetry: bool,
    ) -> Result<Arc<Self>, String> {
        validate_sample_byte_limit(byte_limit)?;
        if byte_count == 0 || byte_count > byte_limit {
            return Err(format!(
                "sample byte count {byte_count} is outside the GUI observation limit of {byte_limit}"
            ));
        }
        if count == 0 || count > MAX_SAMPLE_ALLOCATIONS {
            return Err("sample spare buffer count is outside the bounded range".into());
        }
        let pool = Arc::new(Self {
            telemetry,
            byte_count,
            available: ArrayQueue::new(count),
            memory,
            admitted: Arc::new(AtomicUsize::new(0)),
            in_use: Arc::new(AtomicUsize::new(0)),
            retired: AtomicBool::new(false),
        });
        // Memory pressure is ordinary sample loss. Keep the format healthy so
        // subsequent owner polls can recover after outstanding snapshots drop.
        Ok(pool)
    }
    #[cfg(test)]
    pub(super) fn replenish(&self) {
        self.replenish_to(self.available.capacity());
    }
    /// Keep enough prepared payloads for the current callback's winner union.
    /// The maximum includes overlap with retained snapshots; unused overlap
    /// admission is released instead of eagerly reserving another stream's
    /// replacement capacity.
    pub(super) fn maintain(&self, selection_mask: u16, collect_group: bool) {
        let maximum = prepared_sample_target(selection_mask, collect_group);
        if self.telemetry && selection_mask == 1 {
            self.replenish_to(maximum + TELEMETRY_BATCH - 1);
            return;
        }
        let selectors = (selection_mask & 0x1ff).count_ones() as usize;
        let spares = if maximum == 0 { 0 } else { selectors.max(1) };
        let target = self
            .in_use
            .load(Ordering::Relaxed)
            .saturating_add(spares)
            .min(maximum);
        self.replenish_to(target);
    }

    pub(super) fn replenish_to(&self, target_total: usize) {
        if self.retired.load(Ordering::SeqCst) {
            return;
        }
        let target = target_total.min(self.available.capacity());
        // Admission counts prepared and checked-out allocations together, so a
        // callback returning a sample cannot make the owner overfill its target.
        // Only the owner creates admission; final snapshot drops release it.
        for _ in 0..self.available.capacity() {
            if self.admitted.load(Ordering::Acquire) <= target {
                break;
            }
            let Some(bytes) = self.available.pop() else {
                break;
            };
            drop(bytes);
        }
        for _ in 0..target {
            if self.retired.load(Ordering::SeqCst) {
                break;
            }
            if self.admitted.load(Ordering::Acquire) >= target {
                break;
            }
            let Some(mut bytes) = self.memory.prepare(self.byte_count) else {
                break;
            };
            self.admitted.fetch_add(1, Ordering::Relaxed);
            bytes.pool_count = Some(Arc::clone(&self.admitted));
            bytes.pool_in_use = Some(Arc::clone(&self.in_use));
            if let Err(bytes) = self.available.push(bytes) {
                drop(bytes);
                break;
            }
            if self.retired.load(Ordering::SeqCst) {
                self.drain_prepared();
                break;
            }
        }
    }

    /// Release replacement storage when a format or stream retires, even if
    /// old snapshots still retain this pool to return their own payload later.
    /// Draining transfers payloads to global recycling; it never frees them.
    pub(super) fn retire(&self) {
        self.retired.store(true, Ordering::SeqCst);
        self.drain_prepared();
    }

    fn drain_prepared(&self) {
        for _ in 0..self.available.capacity() {
            let Some(bytes) = self.available.pop() else {
                break;
            };
            drop(bytes);
        }
    }

    pub(super) fn acquire(&self) -> Option<SampleBytes> {
        if self.retired.load(Ordering::SeqCst) {
            return None;
        }
        let mut bytes = self.available.pop()?;
        if self.retired.load(Ordering::SeqCst) {
            return None;
        }
        bytes.set_checked_out(true);
        Some(bytes)
    }
    pub(super) fn recycle(&self, mut bytes: SampleBytes) {
        bytes.set_checked_out(false);
        if bytes.len() == self.byte_count && !self.retired.load(Ordering::SeqCst) {
            // A full local queue returns the extra payload to the global queue.
            let _ = self.available.push(bytes);
            // Retirement can race the first check and this publication. The
            // publisher also drains after observing closure, so no late return
            // can leave prepared payloads pinned by a retired snapshot's Arc.
            if self.retired.load(Ordering::SeqCst) {
                self.drain_prepared();
            }
        }
    }
}

/// Owner-only cache release after observations retire. Checked-out and prepared
/// allocations remain admitted; another stream's spares cannot be reclaimed.
pub(super) fn trim_recycled_samples() {
    SAMPLE_MEMORY.trim_recycled();
}

pub(super) fn validate_sample_byte_limit(byte_limit: usize) -> Result<(), String> {
    if !(1..=MAX_SAMPLE_BYTE_COUNT).contains(&byte_limit) {
        return Err(format!(
            "sample byte limit must be between 1 and {MAX_SAMPLE_BYTE_COUNT}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(memory: &Arc<SampleMemory>, size: usize, count: usize) -> Arc<SampleBufferPool> {
        SampleBufferPool::with_memory(size, MAX_SAMPLE_BYTE_COUNT, count, Arc::clone(memory))
            .unwrap()
    }

    #[test]
    fn shared_capacity_bound_includes_retired_generations_and_recovers() {
        let memory = SampleMemory::new(24, 8);
        let old = pool(&memory, 4, 3);
        let retained = ReusableBytes {
            bytes: old.acquire().unwrap(),
            pool: Some(Arc::clone(&old)),
        };
        let replacement = pool(&memory, 4, 3);
        assert_eq!(memory.stats().allocated_bytes, 24);
        drop(old);
        let waiting = pool(&memory, 4, 3);
        assert!(waiting.acquire().is_none());
        assert_eq!(memory.stats().in_use_bytes, 4);
        drop(retained);
        waiting.replenish();
        assert_eq!(waiting.available.len(), 3);
        assert_eq!(memory.stats().allocated_bytes, 24);
        drop((waiting, replacement));
        memory.trim_recycled();
        assert_eq!(memory.stats().allocated_bytes, 0);
        assert_eq!(memory.stats().allocation_count, 0);
        assert_eq!(memory.stats().high_water_bytes, 24);
    }

    #[test]
    fn explicit_retirement_reclaims_spares_while_one_old_payload_remains_owned() {
        let memory = SampleMemory::new(24, 16);
        let old = pool(&memory, 4, 3);
        let snapshot = Arc::new(ReusableBytes {
            bytes: old.acquire().unwrap(),
            pool: Some(Arc::clone(&old)),
        });
        let retired = Arc::downgrade(&old);
        old.retire();
        assert!(old.acquire().is_none());
        old.replenish();
        assert_eq!(old.available.len(), 0);
        drop(old);
        memory.trim_recycled();
        assert_eq!(memory.stats().allocated_bytes, 4);
        assert_eq!(memory.stats().in_use_bytes, 4);
        assert!(retired.upgrade().is_some());
        let replacement = pool(&memory, 8, 2);
        assert_eq!(replacement.available.len(), 2);
        assert_eq!(memory.stats().allocated_bytes, 20);
        assert_eq!(snapshot.len(), 4);
        drop(snapshot);
        assert!(retired.upgrade().is_none());
        memory.trim_recycled();
        assert_eq!(memory.stats().allocated_bytes, 16);
        drop(replacement);
        memory.trim_recycled();
        assert_eq!(memory.stats().allocated_bytes, 0);
    }

    #[test]
    fn retirement_and_concurrent_returns_leave_no_prepared_payloads_pinned() {
        let memory = SampleMemory::new(256, 64);
        let pool = pool(&memory, 4, 64);
        let held = (0..64).map(|_| pool.acquire().unwrap()).collect::<Vec<_>>();
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for (index, bytes) in held.into_iter().enumerate() {
                    if index == 32 {
                        barrier.wait();
                    }
                    pool.recycle(bytes);
                }
            });
            barrier.wait();
            pool.retire();
            pool.replenish();
        });
        assert_eq!(pool.available.len(), 0);
        assert!(pool.acquire().is_none());
        assert_eq!(memory.stats().in_use_bytes, 0);
        assert_eq!(memory.stats().recycled_bytes, 256);
        memory.trim_recycled();
        assert_eq!(memory.stats().allocated_bytes, 0);
    }

    #[test]
    fn matching_capacities_reuse_storage_and_size_changes_release_old_capacity() {
        let memory = SampleMemory::new(32, 8);
        let large = pool(&memory, 8, 3);
        let pointers = (0..3).map(|_| large.acquire().unwrap()).collect::<Vec<_>>();
        let expected = pointers
            .iter()
            .map(|bytes| bytes.bytes.as_ptr() as usize)
            .collect::<Vec<_>>();
        drop(pointers);
        drop(large);
        let same_size = pool(&memory, 8, 3);
        let sample = same_size.acquire().unwrap();
        assert!(expected.contains(&(sample.bytes.as_ptr() as usize)));
        assert_eq!(memory.stats().allocated_bytes, 24);
        assert_eq!(memory.stats().in_use_bytes, 8);
        drop(sample);
        drop(same_size);
        let small = pool(&memory, 4, 3);
        assert_eq!(memory.stats().allocated_bytes, 12);
        assert_eq!(memory.stats().allocation_count, 3);
        let sample = small.acquire().unwrap();
        assert_eq!(sample.len(), 4);
        assert_eq!(sample.bytes.capacity(), 4);
        assert_eq!(memory.stats().in_use_bytes, 4);
        drop(sample);
        drop(small);
        memory.trim_recycled();
        assert_eq!(memory.stats().allocated_bytes, 0);
    }

    #[test]
    fn demand_target_counts_checked_out_storage_and_reclaims_surplus() {
        let memory = SampleMemory::new(128, 32);
        let pool = pool(&memory, 4, 16);
        pool.replenish_to(3);
        assert_eq!(pool.available.len(), 3);
        memory.trim_recycled();
        assert_eq!(memory.stats().allocated_bytes, 12);
        let snapshot = pool.acquire().unwrap();
        for _ in 0..10 {
            pool.replenish_to(3);
        }
        assert_eq!(pool.available.len(), 2);
        assert_eq!(memory.stats().allocated_bytes, 12);
        pool.replenish_to(9);
        assert_eq!(pool.available.len(), 8);
        assert_eq!(memory.stats().allocated_bytes, 36);
        pool.replenish_to(3);
        memory.trim_recycled();
        assert_eq!(pool.available.len(), 2);
        assert_eq!(memory.stats().allocated_bytes, 12);
        drop(snapshot);
        pool.replenish_to(3);
        assert_eq!(pool.available.len(), 3);
        assert_eq!(memory.stats().allocated_bytes, 12);
    }

    #[test]
    fn coherent_history_with_overlapping_publication_keeps_a_replacement() {
        let memory = SampleMemory::new(100, 25);
        let pool = pool(&memory, 4, 25);
        let target = prepared_sample_target(0, true);
        assert_eq!(target, 7);
        pool.replenish_to(target);
        let held = (0..6).map(|_| pool.acquire().unwrap()).collect::<Vec<_>>();
        pool.replenish_to(target);
        let mut fresh = pool.acquire().unwrap();
        fresh.copy_from_slice(&[9, 8, 7, 6]);
        assert_eq!(&*fresh, &[9, 8, 7, 6]);
        assert!(pool.acquire().is_none());
        drop(held);
        drop(fresh);
        pool.replenish_to(target);
        assert_eq!(pool.available.len(), target);
        pool.replenish_to(prepared_sample_target(0, false));
        assert_eq!(pool.available.len(), 0);
        assert_eq!(prepared_sample_target(1, false), 3);
        assert_eq!(prepared_sample_target(0x1ff, true), 25);
    }

    fn captured(pool: &Arc<SampleBufferPool>, revision: u8) -> Arc<ReusableBytes> {
        let mut bytes = pool.acquire().unwrap();
        bytes.fill(revision);
        Arc::new(ReusableBytes {
            bytes,
            pool: Some(Arc::clone(pool)),
        })
    }

    #[test]
    fn two_large_streams_keep_replacements_and_recover_after_reader_pressure() {
        // Scale 128 MiB payloads and the 512 MiB process limit down by 2²⁵.
        let memory = SampleMemory::new(16, 8);
        let first = SampleBufferPool::create(4, 4, 25, Arc::clone(&memory)).unwrap();
        let second = SampleBufferPool::create(4, 4, 25, Arc::clone(&memory)).unwrap();
        first.maintain(1, false);
        second.maintain(1, false);
        assert_eq!(first.available.len(), 1);
        assert_eq!(second.available.len(), 1);
        let mut first_latest = captured(&first, 1);
        let mut second_latest = captured(&second, 1);
        assert_eq!(first_latest[0], 1);
        assert_eq!(second_latest[0], 1);
        first.maintain(1, false);
        second.maintain(1, false);
        assert_eq!(memory.stats().allocated_bytes, 16);
        for revision in 2..20 {
            first_latest = captured(&first, revision);
            second_latest = captured(&second, revision);
            first.maintain(1, false);
            second.maintain(1, false);
            assert_eq!(first.available.len(), 1);
            assert_eq!(second.available.len(), 1);
            assert_eq!(first_latest[0], revision);
            assert_eq!(second_latest[0], revision);
        }
        let reader = Arc::clone(&first_latest);
        first_latest = captured(&first, 20);
        assert_eq!(first_latest[0], 20);
        first.maintain(1, false);
        assert!(
            first.acquire().is_none(),
            "held reader exhausts available replacement capacity"
        );
        second_latest = captured(&second, 20);
        second.maintain(1, false);
        assert_eq!(second_latest[0], 20);
        drop(reader);
        first.maintain(1, false);
        first_latest = captured(&first, 21);
        assert_eq!(first_latest[0], 21);
        assert_eq!(memory.stats().allocation_count, 4);
        assert_eq!(memory.stats().high_water_bytes, 16);
    }

    #[test]
    fn oversized_retired_storage_cannot_starve_three_smaller_streams() {
        let memory = SampleMemory::new(16, 16);
        let large = pool(&memory, 4, 4);
        drop(large);
        assert_eq!(memory.stats().recycled_bytes, 16);
        let small = (0..3)
            .map(|_| {
                let pool = SampleBufferPool::create(1, 1, 25, Arc::clone(&memory)).unwrap();
                pool.maintain(1, false);
                pool
            })
            .collect::<Vec<_>>();
        let mut latest = small
            .iter()
            .map(|pool| captured(pool, 1))
            .collect::<Vec<_>>();
        for pool in &small {
            pool.maintain(1, false);
        }
        assert_eq!(memory.stats().allocated_bytes, 6);
        for revision in 2..20 {
            for (pool, latest) in small.iter().zip(&mut latest) {
                *latest = captured(pool, revision);
                pool.maintain(1, false);
                assert_eq!(pool.available.len(), 1);
                assert_eq!(latest[0], revision);
            }
        }
        assert_eq!(memory.stats().allocated_bytes, 6);
    }

    #[test]
    fn retired_large_storage_is_reclaimed_while_a_small_stream_stays_active() {
        let memory = SampleMemory::new(32, 16);
        let large = pool(&memory, 8, 3);
        let large_reader = captured(&large, 1);
        let small = SampleBufferPool::create(1, 1, 25, Arc::clone(&memory)).unwrap();
        small.maintain(1, false);
        let mut latest = captured(&small, 1);
        small.maintain(1, false);
        drop(large);
        memory.trim_recycled();
        assert_eq!(
            memory.stats().allocated_bytes,
            26,
            "retained reader keeps its retired allocation generation admitted"
        );
        drop(large_reader);
        // Mirrors owner maintenance after all current streams replenish. A
        // stream's own prepared replacement is never in the global cache.
        small.maintain(1, false);
        memory.trim_recycled();
        assert_eq!(memory.stats().allocated_bytes, 2);
        assert_eq!(memory.stats().allocation_count, 2);
        assert_eq!(small.available.len(), 1);
        assert_eq!(latest[0], 1);
        latest = captured(&small, 2);
        small.maintain(1, false);
        memory.trim_recycled();
        assert_eq!(latest[0], 2);
        assert_eq!(memory.stats().allocated_bytes, 2);
        assert_eq!(small.available.len(), 1);
    }

    #[test]
    fn overlap_capacity_grows_on_demand_then_returns_to_other_streams() {
        let memory = SampleMemory::new(32, 16);
        let pool = SampleBufferPool::create(4, 4, 25, Arc::clone(&memory)).unwrap();
        pool.maintain(1, false);
        assert_eq!(pool.admitted.load(Ordering::Acquire), 1);
        let mut latest = captured(&pool, 1);
        pool.maintain(1, false);
        assert_eq!(pool.admitted.load(Ordering::Acquire), 2);
        let reader = Arc::clone(&latest);
        latest = captured(&pool, 2);
        pool.maintain(1, false);
        assert_eq!(pool.admitted.load(Ordering::Acquire), 3);
        assert_eq!(pool.available.len(), 1);
        drop(reader);
        pool.maintain(1, false);
        assert_eq!(pool.admitted.load(Ordering::Acquire), 2);
        assert_eq!(pool.available.len(), 1);
        assert_eq!(memory.stats().recycled_bytes, 4);
        let other = SampleBufferPool::create(4, 4, 25, Arc::clone(&memory)).unwrap();
        other.maintain(1, false);
        assert_eq!(other.available.len(), 1);
        assert_eq!(
            memory.stats().allocation_count,
            3,
            "other stream reuses released overlap storage"
        );
        assert_eq!(latest[0], 2);
    }

    #[test]
    fn multiple_selectors_prepare_the_full_winner_union_and_trim_after_overlap() {
        let memory = SampleMemory::new(128, 32);
        let pool = SampleBufferPool::create(4, 4, 25, Arc::clone(&memory)).unwrap();
        pool.maintain(0x1ff, false);
        assert_eq!(pool.available.len(), 9);
        let old = (0..9).map(|_| captured(&pool, 1)).collect::<Vec<_>>();
        pool.maintain(0x1ff, false);
        assert_eq!(pool.available.len(), 9);
        let latest = (0..9).map(|_| captured(&pool, 2)).collect::<Vec<_>>();
        pool.maintain(0x1ff, false);
        assert_eq!(pool.admitted.load(Ordering::Acquire), 19);
        assert_eq!(pool.available.len(), 1);
        drop(old);
        pool.maintain(0x1ff, false);
        assert_eq!(pool.admitted.load(Ordering::Acquire), 18);
        assert_eq!(pool.available.len(), 9);
        assert!(latest.iter().all(|sample| sample[0] == 2));
    }

    #[test]
    fn allocation_slot_bound_prevents_recycle_overflow_for_tiny_samples() {
        let memory = SampleMemory::new(100, 4);
        let pool = pool(&memory, 1, 8);
        assert_eq!(pool.available.len(), 4);
        let held = (0..4).map(|_| pool.acquire().unwrap()).collect::<Vec<_>>();
        pool.replenish();
        assert!(pool.acquire().is_none());
        drop(held);
        assert_eq!(memory.recycled.len(), 4);
        assert_eq!(memory.stats().allocation_count, 4);
        pool.replenish();
        assert_eq!(pool.available.len(), 4);
    }

    #[test]
    fn insufficient_budget_is_nonfatal_and_a_larger_format_can_recover() {
        let memory = SampleMemory::new(24, 8);
        let small = pool(&memory, 4, 3);
        let held = (0..3).map(|_| small.acquire().unwrap()).collect::<Vec<_>>();
        let large = pool(&memory, 16, 3);
        assert!(large.acquire().is_none());
        drop(small);
        drop(held);
        large.replenish();
        let bytes = large.acquire().unwrap();
        assert_eq!(bytes.len(), 16);
        assert_eq!(memory.stats().allocated_bytes, 16);
        assert!(memory.stats().high_water_bytes <= 24);
    }

    #[test]
    fn concurrent_snapshot_recycling_preserves_allocation_and_byte_bounds() {
        let memory = SampleMemory::new(4096, 128);
        let pool = pool(&memory, 32, 128);
        let held = (0..128)
            .map(|_| pool.acquire().unwrap())
            .collect::<Vec<_>>();
        std::thread::scope(|scope| {
            for bytes in held {
                scope.spawn(move || drop(bytes));
            }
            for _ in 0..128 {
                pool.replenish();
            }
        });
        pool.replenish();
        assert_eq!(pool.available.len(), 128);
        assert_eq!(memory.stats().in_use_bytes, 0);
        assert_eq!(memory.stats().allocated_bytes, 4096);
        assert_eq!(memory.stats().allocation_count, 128);
    }

    #[test]
    fn concurrent_callback_returns_cannot_overfill_the_prepared_target() {
        let memory = SampleMemory::new(128, 32);
        let pool = SampleBufferPool::create(4, 4, 25, Arc::clone(&memory)).unwrap();
        pool.replenish_to(3);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for _ in 0..10000 {
                    if let Some(mut bytes) = pool.acquire() {
                        bytes.copy_from_slice(&[1, 2, 3, 4]);
                        pool.recycle(bytes);
                    }
                }
            });
            for _ in 0..10000 {
                pool.replenish_to(3);
                assert!(pool.admitted.load(Ordering::Acquire) <= 3);
            }
        });
        assert_eq!(pool.available.len(), 3);
        assert_eq!(memory.stats().allocated_bytes, 12);
        assert_eq!(memory.stats().allocation_count, 3);
    }

    #[test]
    fn warm_callback_operations_keep_payload_pointer_and_capacity() {
        let memory = SampleMemory::new(12, 8);
        let pool = pool(&memory, 4, 3);
        let pointers = (0..3).map(|_| pool.acquire().unwrap()).collect::<Vec<_>>();
        let expected = pointers
            .iter()
            .map(|b| (b.bytes.as_ptr() as usize, b.bytes.capacity()))
            .collect::<Vec<_>>();
        for bytes in pointers {
            pool.recycle(bytes);
        }
        for _ in 0..1000 {
            let mut bytes = pool.acquire().unwrap();
            bytes.copy_from_slice(&[1, 2, 3, 4]);
            assert!(expected.contains(&(bytes.bytes.as_ptr() as usize, bytes.bytes.capacity())));
            pool.recycle(bytes);
        }
        assert_eq!(memory.stats().allocated_bytes, 12);
        assert_eq!(memory.stats().allocation_count, 3);
        assert_eq!(memory.stats().recycled_bytes, 0);
    }
}

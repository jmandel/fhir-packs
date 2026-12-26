//! Where memory comes from, and how much of it is in use. A program has this if it says so:
//!
//! ```
//! #[global_allocator]
//! static MEMORY: fhir_validator::memory::PerThread = fhir_validator::memory::PerThread;
//! ```
//!
//! It is needed with musl, whose own allocator has one lock for all threads: with six of them, validation takes several
//! times as long as with other C libraries. It also counts, so that a [`Room`](crate::library::Room) can keep a server within
//! a limit without guessing what its definitions take.
//!
//! Each thread keeps the small blocks that it frees, by size, and uses them again without a lock. When it has too many,
//! it hands some of them to all others: in a server, one thread often frees what another one allocated. Whatever is larger
//! than [`LARGEST`] goes to the system. Small blocks come from chunks, each for one size, and stay for the next who needs
//! that size until [`give_back`] looks for chunks of which nothing is in use. A thread that ends leaves everything to the others.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::UnsafeCell;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering::Relaxed};
use std::sync::Mutex;

/// Sizes are rounded up to a multiple of this, and every block begins at one.
const STEP: usize = 16;
const LARGEST: usize = 1024;
/// How much is taken from the system at a time.
const CHUNK: usize = 256 << 10;

/// Blocks change hands in chains of about this many bytes.
const HANDFUL: usize = 32 << 10;
const CLASSES: usize = LARGEST / STEP;
/// The beginning of each chunk, for [`Chunk`].
const HEAD: usize = 64;

/// What a thread may take or free before the others see it in the sums.
const UNCOUNTED: isize = 64 << 10;
/// Threads whose use can be told apart.
const THREADS: usize = 1024;

pub struct PerThread;

/// What all threads have taken and not freed, but for up to [`UNCOUNTED`] each.
static USED: AtomicIsize = AtomicIsize::new(0);
/// Whether [`PerThread`] is what this program uses. No program is without small blocks.
static COUNTS: AtomicBool = AtomicBool::new(false);
static USED_BY: [AtomicIsize; THREADS] = [const { AtomicIsize::new(0) }; THREADS];

/// The bytes in use, if this program counts them: what was asked for and not freed. The memory of the process is more
/// by what is free inside the allocators, stacks, and the program itself.
pub fn used() -> Option<usize> {
    // While little is in use, what is not counted yet can make the sum less than nothing.
    COUNTS.load(Relaxed).then(|| USED.load(Relaxed).max(0) as usize)
}

#[cfg(feature = "gaps")]
thread_local! {
    /// The most that this thread had taken since [`from_here`].
    static HIGHEST: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
}

/// The most that this thread had taken since the last call, and from now on what it has.
#[cfg(feature = "gaps")]
pub fn from_here() -> isize {
    let now = Thread::current().taken();
    HIGHEST.replace(now).max(now)
}

/// A thread, to see from others how much it has taken.
#[derive(Clone, Copy)]
pub struct Thread(usize);

impl Thread {
    pub fn current() -> Thread {
        BLOCKS.with(|b| {
            // SAFETY: only this thread uses it.
            unsafe { begin(b.get()) };
            Thread(unsafe { (*b.get()).number })
        })
    }

    /// The bytes that it has taken, less those that it has freed, whoever had taken them.
    pub fn taken(self) -> isize {
        USED_BY[self.0].load(Relaxed)
    }
}

/// The memory of this process as the system counts it, where it says so.
pub fn resident() -> Option<usize> {
    status("VmRSS:")
}

/// The same without files that it only reads, whose memory the system can take back at any time.
pub fn own() -> Option<usize> {
    status("RssAnon:")
}

fn status(name: &str) -> Option<usize> {
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix(name))?;
    Some(line.trim().strip_suffix("kB")?.trim().parse::<usize>().ok()? << 10)
}

/// The bytes in small blocks that are free for all threads.
pub fn spare() -> usize {
    SPARE_BYTES.load(Relaxed)
}

/// Returns to the system what is free, as far as it can. This takes up to a second for a few gigabytes, but other threads
/// go on. At a time, one thread does it.
pub fn give_back() {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    for class in 0..CLASSES {
        // SAFETY: only one thread is here, and nothing in there allocates.
        BLOCKS.with(|b| unsafe { (*b.get()).sweep(class) });
    }
    // Only this C library keeps much of the larger blocks when they are free, and has a function for that.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        extern "C" {
            fn malloc_trim(rest: usize) -> i32;
        }
        // SAFETY: this is the function's type in C. It can be called at any time.
        unsafe { malloc_trim(0) };
    }
}

/// Has large blocks go back to the system as soon as they are free. Only one C library needs to be told: it would keep up to 64 MB for each
/// thread that has used them, and [`give_back`] leaves that.
pub fn keep_no_large_blocks() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        extern "C" {
            fn mallopt(what: i32, value: i32) -> i32;
        }
        const M_TRIM_THRESHOLD: i32 = -1;
        const M_MMAP_THRESHOLD: i32 = -3;
        // SAFETY: this is the function's type in C. It can be called at any time.
        unsafe {
            mallopt(M_MMAP_THRESHOLD, 1 << 20);
            mallopt(M_TRIM_THRESHOLD, 4 << 20);
        }
    }
}

/// Ends this program, as a failure, if it holds more memory of its own than this, where the system says how much that is. It looks ten times
/// a second. The system could do this itself, but it counts what is reserved, such as stacks, and that is several times as much.
pub fn limit(bytes: usize) {
    let is_above = move || own().is_some_and(|o| o > bytes);
    std::thread::spawn(move || loop {
        if is_above() {
            give_back();
            if is_above() {
                // Own text: Java ends with an OutOfMemoryError.
                eprintln!("This needs more than {} MB of memory, and ends", bytes >> 20);
                std::process::exit(1);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    });
}

/// What is free for everyone, for one size.
struct Spare {
    /// Chains of free blocks. The first block of a chain has the address of the next chain behind that of its next block.
    chains: *mut u8,
    /// Blocks of threads that have ended, fewer than a chain has.
    loose: *mut u8,
    count: u32,
    /// Ends of chunks that nobody has used yet, also from such threads. Each begins with the address of the next one, and the number of its blocks.
    rests: *mut u8,
}

impl Spare {
    /// # Safety
    /// The chain is one that `cut` gave, for this size.
    unsafe fn push(&mut self, chain: *mut u8, class: usize) {
        SPARE_BYTES.fetch_add(bytes_in_handful(class), Relaxed);
        // SAFETY: a block has room for two addresses.
        unsafe { chain.cast::<*mut u8>().add(1).write(self.chains) };
        self.chains = chain;
    }
}

// SAFETY: free blocks belong to whoever has the lock.
unsafe impl Send for Spare {}

static SPARE: [Mutex<Spare>; CLASSES] =
    [const { Mutex::new(Spare { chains: null_mut(), loose: null_mut(), count: 0, rests: null_mut() }) }; CLASSES];
static SPARE_BYTES: AtomicUsize = AtomicUsize::new(0);

/// What is at the beginning of a chunk. Only [`Blocks::sweep`] uses it.
struct Chunk {
    /// Free blocks that were found, and how many.
    free: *mut u8,
    count: u32,
    /// Another chunk with free blocks.
    next: *mut Chunk,
}

const CHUNK_LAYOUT: Layout = match Layout::from_size_align(CHUNK, CHUNK) {
    Ok(layout) => layout,
    Err(_) => panic!(),
};

/// How many blocks a chunk has.
const fn blocks_in_chunk(class: usize) -> u32 {
    ((CHUNK - HEAD) / ((class + 1) * STEP)) as u32
}

/// How many blocks a chain has.
const fn handful(class: usize) -> u32 {
    (HANDFUL / ((class + 1) * STEP)) as u32
}

const fn bytes_in_handful(class: usize) -> usize {
    handful(class) as usize * (class + 1) * STEP
}

/// The memory of one thread.
struct Blocks {
    /// The first free block of each size. Each free block begins with the address of the next one.
    free: [*mut u8; CLASSES],
    /// How many there are of each.
    count: [u32; CLASSES],
    /// The part of the last chunk of each size that has not been used yet, and the number of blocks in it.
    rest: [*mut u8; CLASSES],
    left: [u32; CLASSES],
    /// What this thread has taken, less what it freed, and [`USED`] does not know yet.
    uncounted: isize,
    /// Its place in [`USED_BY`]. 0 if it is new, or has ended.
    number: usize,
    has_ended: bool,
}

thread_local! {
    // A constant without a destructor: using it needs no memory, and works until the thread has ended. `END` has the destructor.
    static BLOCKS: UnsafeCell<Blocks> =
        const { UnsafeCell::new(Blocks { free: [null_mut(); CLASSES], count: [0; CLASSES], rest: [null_mut(); CLASSES], left: [0; CLASSES], uncounted: 0, number: 0, has_ended: false }) };
    static END: End = const { End };
}

/// Leaves what a thread has to the others when it ends.
struct End;

impl Drop for End {
    fn drop(&mut self) {
        // SAFETY: only this thread uses it, and nothing in here allocates.
        BLOCKS.with(|b| unsafe {
            let b = &mut *b.get();
            b.leave();
            (b.number, b.has_ended) = (0, true);
        });
    }
}

/// Gives a new thread its number, and sees to it that it leaves its blocks when it ends.
///
/// # Safety
/// These are the blocks of this thread, and nobody has a reference to them: this may allocate.
#[cold]
unsafe fn begin(blocks: *mut Blocks) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    // SAFETY: as above.
    unsafe {
        if (*blocks).number == 0 && !(*blocks).has_ended {
            // If there are ever more, some are taken for one. The first number is for those that nobody asks about.
            (*blocks).number = 1 + NEXT.fetch_add(1, Relaxed) % (THREADS - 1);
            let _ = END.try_with(|_| ());
        }
    }
}

/// Does something with the blocks of this thread. It may still need some while it ends, after `End`, and leaves them each time.
fn with_blocks<T>(work: impl FnOnce(&mut Blocks) -> T) -> T {
    BLOCKS.with(|b| {
        let b = b.get();
        // SAFETY: only this thread uses it, and nothing in `work` allocates.
        unsafe {
            if (*b).number == 0 {
                begin(b);
                if (*b).has_ended {
                    let result = work(&mut *b);
                    (*b).leave();
                    return result;
                }
            }
            work(&mut *b)
        }
    })
}

/// The place of a layout in `Blocks::free`, unless the system takes care of it. It depends on nothing else, so a
/// block is freed as it was allocated.
fn class(layout: Layout) -> Option<usize> {
    (layout.size() <= LARGEST && layout.align() <= STEP).then(|| layout.size().max(1).div_ceil(STEP) - 1)
}

impl Blocks {
    fn count(&mut self, change: isize) {
        self.uncounted += change;
        if self.uncounted.abs() >= UNCOUNTED {
            USED.fetch_add(self.uncounted, Relaxed);
            let _before = USED_BY[self.number].fetch_add(self.uncounted, Relaxed);
            if self.uncounted > 0 {
                crate::budget::has_taken(self.uncounted as usize);
            }
            #[cfg(feature = "gaps")]
            HIGHEST.set(HIGHEST.get().max(_before + self.uncounted));
            self.uncounted = 0;
        }
    }

    /// # Safety
    /// `class` has to be one of those that [`class`] gives.
    unsafe fn take(&mut self, class: usize) -> *mut u8 {
        self.count(((class + 1) * STEP) as isize);
        let mut block = self.free[class];
        if block.is_null() {
            block = unsafe { self.fetch(class) };
        }
        if !block.is_null() {
            self.count[class] -= 1;
            // SAFETY: free blocks are at least STEP long and aligned, and `give` wrote this address.
            self.free[class] = unsafe { block.cast::<*mut u8>().read() };
            return block;
        }
        if self.left[class] == 0 {
            // SAFETY: the layout is valid and not empty.
            let chunk = unsafe { System.alloc(CHUNK_LAYOUT) };
            COUNTS.store(true, Relaxed);
            if chunk.is_null() {
                return chunk;
            }
            // SAFETY: the head is smaller than the chunk, and has room for this.
            unsafe { chunk.cast::<Chunk>().write(Chunk { free: null_mut(), count: 0, next: null_mut() }) };
            (self.rest[class], self.left[class]) = (unsafe { chunk.add(HEAD) }, blocks_in_chunk(class));
        }
        let block = self.rest[class];
        // SAFETY: at least one block of the chunk is left.
        self.rest[class] = unsafe { block.add((class + 1) * STEP) };
        self.left[class] -= 1;
        block
    }

    /// # Safety
    /// The block has to be one that `take` gave for this class, perhaps in another thread, and not in use.
    unsafe fn give(&mut self, class: usize, block: *mut u8) {
        self.count(-(((class + 1) * STEP) as isize));
        unsafe { self.keep(class, block) };
        if self.count[class] >= 2 * handful(class) {
            // SAFETY: there are as many.
            unsafe {
                let chain = self.cut(class);
                SPARE[class].lock().unwrap_or_else(|e| e.into_inner()).push(chain, class);
            }
        }
    }

    /// Takes a chain that others have left, if there is one, and returns its first block.
    ///
    /// # Safety
    /// There are no free blocks of this class.
    unsafe fn fetch(&mut self, class: usize) -> *mut u8 {
        // The lock of the standard library needs no memory. Nothing in here can panic.
        let mut spare = SPARE[class].lock().unwrap_or_else(|e| e.into_inner());
        let first = spare.chains;
        if !first.is_null() {
            // SAFETY: a block has room for two addresses, and `push` wrote them.
            spare.chains = unsafe { first.cast::<*mut u8>().add(1).read() };
            self.free[class] = first;
            self.count[class] = handful(class);
            SPARE_BYTES.fetch_sub(bytes_in_handful(class), Relaxed);
        } else if !spare.loose.is_null() {
            self.free[class] = std::mem::replace(&mut spare.loose, null_mut());
            self.count[class] = std::mem::replace(&mut spare.count, 0);
        } else if self.left[class] == 0 && !spare.rests.is_null() {
            let rest = spare.rests;
            // SAFETY: `leave` wrote both.
            unsafe {
                spare.rests = rest.cast::<*mut u8>().read();
                self.left[class] = rest.cast::<usize>().add(1).read() as u32;
            }
            self.rest[class] = rest;
        }
        self.free[class]
    }

    /// Gives everything to the others.
    ///
    /// # Safety
    /// These are the blocks of this thread.
    unsafe fn leave(&mut self) {
        for class in 0..CLASSES {
            if self.free[class].is_null() && self.left[class] == 0 {
                continue;
            }
            let mut spare = SPARE[class].lock().unwrap_or_else(|e| e.into_inner());
            // SAFETY: the blocks are free and belong to this thread, there are as many as `count` says, and a block has room for two addresses.
            unsafe {
                // What others have left, too, so that they become a chain as soon as there are enough.
                while !spare.loose.is_null() {
                    let block = spare.loose;
                    spare.loose = block.cast::<*mut u8>().read();
                    self.keep(class, block);
                }
                while self.count[class] >= handful(class) {
                    let chain = self.cut(class);
                    spare.push(chain, class);
                }
                spare.loose = std::mem::replace(&mut self.free[class], null_mut());
                spare.count = std::mem::replace(&mut self.count[class], 0);
                if self.left[class] > 0 {
                    let rest = self.rest[class];
                    rest.cast::<*mut u8>().write(spare.rests);
                    rest.cast::<usize>().add(1).write(self.left[class] as usize);
                    spare.rests = rest;
                    (self.rest[class], self.left[class]) = (null_mut(), 0);
                }
            }
        }
        USED.fetch_add(self.uncounted, Relaxed);
        USED_BY[self.number].fetch_add(self.uncounted, Relaxed);
        self.uncounted = 0;
    }

    /// Takes a chain from the free blocks of this thread.
    ///
    /// # Safety
    /// There are more free blocks of this class than a chain has.
    unsafe fn cut(&mut self, class: usize) -> *mut u8 {
        let first = self.free[class];
        let mut last = first;
        for _ in 1..handful(class) {
            // SAFETY: there are that many, and each has the address of the next.
            last = unsafe { last.cast::<*mut u8>().read() };
        }
        // SAFETY: as above.
        unsafe {
            self.free[class] = last.cast::<*mut u8>().read();
            last.cast::<*mut u8>().write(null_mut());
        }
        self.count[class] -= handful(class);
        first
    }

    /// Returns those chunks to the system of which all blocks are free for all. Of the others, the blocks are sorted by
    /// chunk, those with many free ones last, so that they are not used and can go the next time.
    ///
    /// Whoever needs blocks of this size waits meanwhile. If it took new ones instead, there would be more chunks after each
    /// time, all of them used in part.
    ///
    /// # Safety
    /// Only one thread may do this at a time.
    unsafe fn sweep(&mut self, class: usize) {
        let mut spare = SPARE[class].lock().unwrap_or_else(|e| e.into_inner());
        let mut chain = std::mem::replace(&mut spare.chains, null_mut());
        let (mut chunks, mut empty): (*mut Chunk, *mut Chunk) = (null_mut(), null_mut());
        let mut all = 0;
        // SAFETY: free blocks have the addresses that `cut` and `push` wrote, and belong to this thread since it took them out
        // of the list. Their chunks begin at a multiple of their size, with a head that `take` wrote. A chunk of which all
        // blocks are here is used by nobody: a thread that still takes blocks from its end has some that are not here.
        unsafe {
            let mut block = std::mem::replace(&mut spare.loose, null_mut());
            spare.count = 0;
            loop {
                while !block.is_null() {
                    let next = block.cast::<*mut u8>().read();
                    let chunk = block.map_addr(|a| a & !(CHUNK - 1)).cast::<Chunk>();
                    if (*chunk).count == 0 {
                        (*chunk).next = chunks;
                        chunks = chunk;
                    }
                    block.cast::<*mut u8>().write((*chunk).free);
                    (*chunk).free = block;
                    (*chunk).count += 1;
                    block = next;
                }
                if chain.is_null() {
                    break;
                }
                block = chain;
                chain = chain.cast::<*mut u8>().add(1).read();
                all += 1;
            }
            SPARE_BYTES.fetch_sub(all * bytes_in_handful(class), Relaxed);
            // What is pushed last is used first.
            for is_full in [false, true] {
                let mut place = &mut chunks;
                while !(*place).is_null() {
                    let chunk = *place;
                    let (free, count) = ((*chunk).free, (*chunk).count);
                    if (count < blocks_in_chunk(class) / 2) != is_full {
                        place = &mut (*chunk).next;
                        continue;
                    }
                    *place = (*chunk).next;
                    (*chunk).free = null_mut();
                    (*chunk).count = 0;
                    if count == blocks_in_chunk(class) {
                        (*chunk).next = empty;
                        empty = chunk;
                        continue;
                    }
                    let mut block = free;
                    while !block.is_null() {
                        let next = block.cast::<*mut u8>().read();
                        self.keep(class, block);
                        if self.count[class] >= 2 * handful(class) {
                            let chain = self.cut(class);
                            spare.push(chain, class);
                        }
                        block = next;
                    }
                }
            }
            drop(spare);
            while !empty.is_null() {
                let chunk = empty;
                empty = (*chunk).next;
                System.dealloc(chunk.cast(), CHUNK_LAYOUT);
            }
        }
    }

    /// Puts a free block to the others of this thread.
    ///
    /// # Safety
    /// As for `give`.
    unsafe fn keep(&mut self, class: usize, block: *mut u8) {
        // SAFETY: as in `take`.
        unsafe { block.cast::<*mut u8>().write(self.free[class]) };
        self.free[class] = block;
        self.count[class] += 1;
    }
}

/// Counts a block that the system takes care of.
fn count_large(change: isize) {
    with_blocks(|b| b.count(change));
}

// SAFETY: blocks do not overlap and are used by one owner at a time. The state of a thread is used by it alone,
// and never twice at once, since `take` and `give` call nothing that allocates from here.
unsafe impl GlobalAlloc for PerThread {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        match class(layout) {
            Some(c) => with_blocks(|b| unsafe { b.take(c) }),
            None => {
                count_large(layout.size() as isize);
                unsafe { System.alloc(layout) }
            }
        }
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        match class(layout) {
            Some(c) => with_blocks(|b| unsafe { b.give(c, block) }),
            None => {
                count_large(-(layout.size() as isize));
                unsafe { System.dealloc(block, layout) }
            }
        }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if class(layout).is_none() {
            count_large(layout.size() as isize);
            return unsafe { System.alloc_zeroed(layout) };
        }
        let block = unsafe { self.alloc(layout) };
        if !block.is_null() {
            unsafe { block.write_bytes(0, layout.size()) };
        }
        block
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let wanted = unsafe { Layout::from_size_align_unchecked(size, layout.align()) };
        match (class(layout), class(wanted)) {
            (None, None) => {
                count_large(size as isize - layout.size() as isize);
                unsafe { System.realloc(block, layout, size) }
            }
            (a, b) if a == b => block,
            _ => {
                let new = unsafe { self.alloc(wanted) };
                if !new.is_null() {
                    unsafe {
                        block.copy_to_nonoverlapping(new, layout.size().min(size));
                        self.dealloc(block, layout);
                    }
                }
                new
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// These tests count chunks, so only one of them runs at a time. The other tests of this program use another allocator.
    fn alone() -> std::sync::MutexGuard<'static, ()> {
        static ALONE: Mutex<()> = Mutex::new(());
        ALONE.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Many blocks at once, some freed by other threads, each filled with a pattern of its own.
    #[test]
    fn blocks_keep_their_content() {
        let _alone = alone();
        struct Block(*mut u8, Layout, u8);
        // SAFETY: a block has one owner.
        unsafe impl Send for Block {}
        impl Block {
            fn new(size: usize, align: usize, mark: u8) -> Block {
                let layout = Layout::from_size_align(size, align).unwrap();
                let p = unsafe { PerThread.alloc(layout) };
                assert!(!p.is_null() && p as usize % align == 0);
                unsafe { p.write_bytes(mark, size) };
                Block(p, layout, mark)
            }
            fn check(&self) {
                let content = unsafe { std::slice::from_raw_parts(self.0, self.1.size()) };
                assert!(content.iter().all(|b| *b == self.2));
            }
            fn resize(self, size: usize) -> Block {
                self.check();
                let p = unsafe { PerThread.realloc(self.0, self.1, size) };
                let block = Block(p, Layout::from_size_align(size, self.1.align()).unwrap(), self.2);
                let kept = unsafe { std::slice::from_raw_parts(p, size.min(self.1.size())) };
                assert!(kept.iter().all(|b| *b == self.2));
                unsafe { p.write_bytes(self.2, size) };
                block
            }
            fn free(self) {
                self.check();
                unsafe { PerThread.dealloc(self.0, self.1) };
            }
        }
        let work = |seed: usize, given: Vec<Block>| {
            let mut state = seed as u64 + 1;
            let mut random = move |n: usize| {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                (state >> 33) as usize % n
            };
            let mut blocks = given;
            for i in 0..20_000 {
                let size = [1 + random(64), 1 + random(LARGEST + 64), 1 + random(5000)][random(3)];
                match random(5) {
                    0 | 1 => blocks.push(Block::new(size, 1 << random(7), i as u8)),
                    2 if !blocks.is_empty() => {
                        let b = blocks.swap_remove(random(blocks.len()));
                        blocks.push(b.resize(size));
                    }
                    3 if blocks.len() > 300 => blocks.drain(..200).for_each(Block::free),
                    _ if !blocks.is_empty() => blocks.swap_remove(random(blocks.len())).free(),
                    _ => {}
                }
            }
            blocks
        };
        let mut left = Vec::new();
        for round in 0..3 {
            let threads: Vec<_> = (0..4).map(|t| (t, left.split_off(left.len() - left.len() / (4 - t)))).collect();
            left = std::thread::scope(|s| {
                let all: Vec<_> = threads.into_iter().map(|(t, given)| s.spawn(move || work(round * 4 + t, given))).collect();
                all.into_iter().flat_map(|t| t.join().unwrap()).collect()
            });
        }
        left.into_iter().for_each(Block::free);
        let zero = unsafe { PerThread.alloc_zeroed(Layout::new::<[u64; 20]>()).cast::<[u64; 20]>().read() };
        assert_eq!(zero, [0; 20]);
    }

    /// Chunks go back when nothing in them is in use, and only then, while others allocate and free.
    #[test]
    fn free_chunks_go_back() {
        let _alone = alone();
        // A size that no other test uses.
        let layout = Layout::from_size_align(700, 8).unwrap();
        let fill = |n: usize, mark: u8| -> Vec<usize> {
            (0..n).map(|_| unsafe {
                let p = PerThread.alloc(layout);
                p.write_bytes(mark, 700);
                p as usize
            }).collect()
        };
        let free = |all: Vec<usize>, mark: u8| all.into_iter().for_each(|p| unsafe {
            assert!(std::slice::from_raw_parts(p as *const u8, 700).iter().all(|b| *b == mark));
            PerThread.dealloc(p as *mut u8, layout);
        });
        let kept = fill(1000, 1);
        let many = fill(100_000, 2);
        // One of each thousand stays, so that some chunks are in use, and others are not.
        let (stay, go): (Vec<_>, Vec<_>) = many.into_iter().enumerate().partition(|(i, _)| i % 1000 == 0);
        free(go.into_iter().map(|(_, p)| p).collect(), 2);
        let before = spare();
        assert!(before > 60_000_000);
        std::thread::scope(|scope| {
            for t in 3..6 {
                scope.spawn(move || (0..50).for_each(|_| free(fill(2000, t), t)));
            }
            for _ in 0..5 {
                give_back();
            }
        });
        give_back();
        // About 370 blocks are in a chunk, so of three chunks one is in use.
        assert!(spare() < before / 2, "{} of {before}", spare());
        free(stay.into_iter().map(|(_, p)| p).collect(), 2);
        free(kept, 1);
        // What is free is used again.
        free(fill(50_000, 7), 7);
        give_back();
        assert!(spare() < before / 4, "{} of {before}", spare());
    }

    /// One thread allocates and another one frees. The memory goes back and forth, and does not grow.
    #[test]
    fn blocks_that_others_free_are_used_again() {
        let _alone = alone();
        struct Block(*mut u8);
        // SAFETY: a block has one owner.
        unsafe impl Send for Block {}
        // A size that no other test uses.
        let layout = Layout::from_size_align(1000, 8).unwrap();
        let (give, take) = std::sync::mpsc::sync_channel::<Block>(100);
        let maker = std::thread::spawn(move || {
            let mut seen = std::collections::HashSet::new();
            for _ in 0..20_000 {
                let p = unsafe { PerThread.alloc(layout) };
                seen.insert(p as usize);
                give.send(Block(p)).unwrap();
            }
            seen.len()
        });
        for b in take {
            unsafe { PerThread.dealloc(b.0, layout) };
        }
        assert!(maker.join().unwrap() < 1000);
    }

    /// Threads come and go, and each finds what those before it have left: blocks that it freed or only got from others, and the ends of
    /// chunks. Otherwise a server that starts threads for some requests would grow with each.
    #[test]
    fn a_thread_that_ends_leaves_its_blocks() {
        let _alone = alone();
        // Sizes that no other test uses.
        let new = |size: usize| unsafe { PerThread.alloc(Layout::from_size_align(size, 8).unwrap()) as usize };
        let free = |size: usize, p: usize| unsafe { PerThread.dealloc(p as *mut u8, Layout::from_size_align(size, 8).unwrap()) };
        let mut chunks = std::collections::HashSet::new();
        for n in 0..300 {
            // Fewer blocks than a chain has, and more.
            let n = 1 + n % 100;
            chunks.extend(std::thread::spawn(move || {
                let all: Vec<usize> = (0..n).map(|_| new(900)).collect();
                all.iter().for_each(|p| free(900, *p));
                all.into_iter().map(|p| p & !(CHUNK - 1)).collect::<Vec<_>>()
            }).join().unwrap());
            let given: Vec<usize> = (0..n).map(|_| new(860)).collect();
            chunks.extend(given.iter().map(|p| p & !(CHUNK - 1)));
            std::thread::spawn(move || given.into_iter().for_each(|p| free(860, p))).join().unwrap();
        }
        // Otherwise each thread needs new ones. What other tests have left may lie in several.
        assert!(chunks.len() < 60, "{} chunks", chunks.len());
    }

    /// Also what a thread needs while it ends, after it has left its blocks.
    #[test]
    fn a_thread_can_allocate_while_it_ends() {
        let _alone = alone();
        struct Late(std::sync::mpsc::Sender<usize>);
        impl Drop for Late {
            fn drop(&mut self) {
                let layout = Layout::from_size_align(820, 8).unwrap();
                // SAFETY: the block is freed once.
                unsafe {
                    let p = PerThread.alloc(layout);
                    p.write_bytes(1, 820);
                    self.0.send(p as usize & !(CHUNK - 1)).unwrap();
                    PerThread.dealloc(p, layout);
                }
            }
        }
        thread_local!(static LATE: std::cell::RefCell<Option<Late>> = const { std::cell::RefCell::new(None) });
        let (send, chunks) = std::sync::mpsc::channel();
        for _ in 0..200 {
            let send = send.clone();
            std::thread::spawn(move || {
                LATE.with(|l| *l.borrow_mut() = Some(Late(send)));
                // `END` is needed after it, and so dropped before it.
                let layout = Layout::from_size_align(820, 8).unwrap();
                // SAFETY: the block is freed once.
                unsafe { PerThread.dealloc(PerThread.alloc(layout), layout) };
            }).join().unwrap();
        }
        drop(send);
        assert!(chunks.into_iter().collect::<std::collections::HashSet<_>>().len() < 40);
    }

    /// Many threads that begin, allocate, hand blocks to each other, free those of others and end, some of it while they end, and
    /// meanwhile what is free goes back to the system. The content of each block says which one it is.
    ///
    /// It takes two seconds, or MEMORY_TEST_SECONDS, and then shows every ten what the process holds.
    #[test]
    fn threads_that_come_and_go_share_their_blocks() {
        struct Block(*mut u8, Layout, u64);
        // SAFETY: a block has one owner.
        unsafe impl Send for Block {}
        impl Block {
            fn byte(&self, i: usize) -> u8 {
                (self.2.wrapping_add(i as u64 / 8).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (i % 8 * 8)) as u8
            }
            fn new(size: usize, align: usize, is_zeroed: bool) -> Block {
                static NEXT: AtomicUsize = AtomicUsize::new(1);
                let layout = Layout::from_size_align(size, align).unwrap();
                // SAFETY: the layout is not empty, and the block has this size.
                unsafe {
                    let p = if is_zeroed { PerThread.alloc_zeroed(layout) } else { PerThread.alloc(layout) };
                    assert!(!p.is_null() && p as usize % align == 0);
                    assert!(!is_zeroed || std::slice::from_raw_parts(p, size).iter().all(|b| *b == 0));
                    let block = Block(p, layout, NEXT.fetch_add(1, Relaxed) as u64);
                    (0..size).for_each(|i| p.add(i).write(block.byte(i)));
                    block
                }
            }
            fn check(&self, size: usize) {
                // SAFETY: as above.
                let content = unsafe { std::slice::from_raw_parts(self.0, size) };
                assert!(content.iter().enumerate().all(|(i, b)| *b == self.byte(i)), "block {} of {} bytes", self.2, self.1.size());
            }
            fn resize(mut self, size: usize) -> Block {
                self.check(self.1.size());
                let kept = size.min(self.1.size());
                // SAFETY: the block has this layout, and then the new size.
                unsafe {
                    self.0 = PerThread.realloc(self.0, self.1, size);
                    self.1 = Layout::from_size_align(size, self.1.align()).unwrap();
                    self.check(kept);
                    (kept..size).for_each(|i| self.0.add(i).write(self.byte(i)));
                }
                self
            }
            fn free(self) {
                self.check(self.1.size());
                // SAFETY: it is freed once.
                unsafe { PerThread.dealloc(self.0, self.1) };
            }
        }
        struct Random(u64);
        impl Random {
            fn below(&mut self, n: usize) -> usize {
                self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                (self.0 >> 33) as usize % n
            }
            fn block(&mut self) -> Block {
                let size = [1 + self.below(64), 1 + self.below(LARGEST + 64), 1 + self.below(300), 1 + self.below(9000)][self.below(4)];
                Block::new(size, 1 << self.below(7), self.below(8) == 0)
            }
        }
        /// What all threads hand to each other.
        static POOL: Mutex<Vec<Block>> = Mutex::new(Vec::new());
        fn work(random: &mut Random, own: &mut Vec<Block>, steps: usize) {
            for _ in 0..steps {
                match random.below(8) {
                    0..3 => own.push(random.block()),
                    3 if !own.is_empty() => {
                        let block = own.swap_remove(random.below(own.len()));
                        let size = 1 + random.below(2 * LARGEST);
                        own.push(block.resize(size));
                    }
                    4 if !own.is_empty() => own.swap_remove(random.below(own.len())).free(),
                    5 => {
                        let some = own.split_off(own.len() - own.len().min(random.below(40)));
                        POOL.lock().unwrap().extend(some);
                    }
                    6 => {
                        let mut pool = POOL.lock().unwrap();
                        let some = pool.len() - pool.len().min(random.below(40));
                        let some = pool.split_off(some);
                        drop(pool);
                        some.into_iter().for_each(Block::free);
                    }
                    _ => {
                        // Sometimes one from the middle, so that what is free is not only what is new.
                        let mut pool = POOL.lock().unwrap();
                        let n = pool.len().max(1);
                        let block = (pool.len() > 2000).then(|| pool.swap_remove(random.below(n)));
                        drop(pool);
                        block.into_iter().for_each(Block::free);
                    }
                }
            }
        }
        /// Goes on while the thread ends, and leaves what is left to others.
        struct Late(Random, Vec<Block>);
        impl Drop for Late {
            fn drop(&mut self) {
                work(&mut self.0, &mut self.1, 60);
                POOL.lock().unwrap().append(&mut self.1);
            }
        }
        thread_local!(static LATE: std::cell::RefCell<Option<Late>> = const { std::cell::RefCell::new(None) });
        let _alone = alone();
        give_back();
        let before = USED.load(Relaxed);
        let seconds = std::env::var("MEMORY_TEST_SECONDS").ok().map_or(2, |s| s.parse().unwrap());
        let (begun, is_over, threads) = (std::time::Instant::now(), AtomicBool::new(false), AtomicUsize::new(0));
        let is_late = || begun.elapsed().as_secs() >= seconds;
        std::thread::scope(|scope| {
            let starters: Vec<_> = (0..6).map(|starter| {
                let threads = &threads;
                scope.spawn(move || {
                    let mut random = Random(starter + 1);
                    while !is_late() {
                        let (seed, steps, kind) = (random.0 ^ 0xABCD, random.below(3000) >> random.below(8), random.below(3));
                        std::thread::spawn(move || {
                            let late = |seed| LATE.with(|l| *l.borrow_mut() = Some(Late(Random(seed), Vec::new())));
                            // What is needed first is dropped last, so that some go on after their blocks have been left, and others before.
                            if kind == 0 {
                                late(seed + 1);
                            }
                            let (mut random, mut own) = (Random(seed), Vec::new());
                            work(&mut random, &mut own, steps);
                            if kind == 1 {
                                late(seed + 1);
                            }
                            POOL.lock().unwrap().append(&mut own);
                        }).join().unwrap();
                        threads.fetch_add(1, Relaxed);
                    }
                })
            }).collect();
            scope.spawn(|| {
                while !is_over.load(Relaxed) {
                    give_back();
                    std::thread::sleep(std::time::Duration::from_millis(3));
                }
            });
            let mut shown = 0;
            while !starters.iter().all(|s| s.is_finished()) {
                std::thread::sleep(std::time::Duration::from_millis(20));
                if begun.elapsed().as_secs() >= shown + 10 {
                    shown += 10;
                    let kb = |n: Option<usize>| n.unwrap_or(0) >> 10;
                    println!("{shown} s: {} threads have ended, {} KB in the process, {} KB counted", threads.load(Relaxed), kb(resident()), USED.load(Relaxed) >> 10);
                }
            }
            is_over.store(true, Relaxed);
            // A panic of a thread is one here.
            starters.into_iter().for_each(|s| s.join().unwrap());
        });
        std::mem::take(&mut *POOL.lock().unwrap()).into_iter().for_each(Block::free);
        // All that was taken has been counted, and what was freed, too, but for what this thread has not told yet.
        assert!((USED.load(Relaxed) - before).abs() <= UNCOUNTED, "{} bytes", USED.load(Relaxed) - before);
        give_back();
        assert!(spare() < 60 << 20, "{} are left", spare());
    }
}

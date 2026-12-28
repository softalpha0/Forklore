//! Gate 2. Writes records as fast as one processor can around the moment a machine is copied.
//!
//! What marks a record as written after the copy must not be the nonce itself. It is the machine's
//! generation id: 16 random bytes that virtax's VMM puts in the machine's memory before a copy's
//! processors run, and that this program reads straight from physical memory for every record.
//!
//! It writes a ring of records. In a copy, it sees the generation id change, writes AFTER more
//! records and saves them to /out. In the original the id never changes: it stops at /stop, waits
//! for the range asked for in /want ("FROM TO"), and saves that.

use std::fs::OpenOptions;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::ptr::read_volatile;
use std::time::Duration;

use crate::Failure;

const COMEBACK: libc::off_t = 0xd_0000;
const CARRIED_AT: usize = 24;
const GENERATION_PAGE: usize = 0x1000;

const RING: usize = 1 << 20;
const AFTER: u64 = 200_000;
const BEFORE: u64 = 64;
/// How long the loop spins between records until the machine is copied: it bounds how late a
/// copy's first record can be, and keeps the original's ring long enough to reach back.
const PACE: u64 = 5_000;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Record {
    /// First 8 bytes of the generation id, read before everything else in the record.
    before: u64,
    monotonic: u64,
    wall: u64,
    nonce: [u8; 16],
    /// The same 8 bytes, read after everything else in the record.
    after: u64,
}

fn clock(which: libc::clockid_t) -> u64 {
    let mut at = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `at` is a live timespec.
    unsafe { libc::clock_gettime(which, &mut at) };
    at.tv_sec as u64 * 1_000_000_000 + at.tv_nsec as u64
}

fn nonce() -> [u8; 16] {
    let mut bytes = [0u8; 16];
    // The system call itself, not a library's buffer. 16 bytes are never cut short.
    // SAFETY: the pointer and length are those of a live, writable array.
    let got = unsafe { libc::syscall(libc::SYS_getrandom, bytes.as_mut_ptr(), bytes.len(), 0) };
    assert_eq!(got, 16, "getrandom answered {got}");
    bytes
}

fn save(ring: &[Record], from: u64, to: u64, carried: u64) -> Result<(), Failure> {
    let mut file = std::io::BufWriter::new(std::fs::File::create("/out.part")?);
    for word in [from, to, carried] {
        file.write_all(&word.to_le_bytes())?;
    }
    for sequence in from..to {
        let record = ring[sequence as usize % RING];
        for word in [record.before, record.monotonic, record.wall] {
            file.write_all(&word.to_le_bytes())?;
        }
        file.write_all(&record.nonce)?;
        file.write_all(&record.after.to_le_bytes())?;
    }
    file.flush()?;
    std::fs::rename("/out.part", "/out")?;
    Ok(())
}

/// The two pages where virtax's VMM tells a machine that it was carried on, mapped read-only.
pub struct Carry(*const u8);

impl Carry {
    pub fn open() -> Result<Self, Failure> {
        let memory = OpenOptions::new().read(true).open("/dev/mem")?;
        // SAFETY: a read-only shared mapping of two reserved pages, checked below, kept for good.
        let page = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                0x2000,
                libc::PROT_READ,
                libc::MAP_SHARED,
                memory.as_raw_fd(),
                COMEBACK,
            )
        };
        if page == libc::MAP_FAILED {
            let error = std::io::Error::last_os_error();
            return Err(format!("the generation id cannot be read: {error}").into());
        }
        let carry = Self(page.cast());
        // SAFETY: the read is inside the first mapped page.
        let magic = unsafe { read_volatile(carry.0.cast::<[u8; 8]>()) };
        if &magic != b"virtaxcb" || carry.generation() == 0 {
            return Err(format!("no generation id where virtax 0.1.25 has it (found {magic:?})").into());
        }
        Ok(carry)
    }

    /// The first 8 bytes of the generation id.
    #[inline(always)]
    pub fn generation(&self) -> u64 {
        // SAFETY: an aligned read inside the second mapped page.
        unsafe { read_volatile(self.0.add(GENERATION_PAGE).cast::<u64>()) }
    }

    /// The host's clock when the machine was last carried on.
    fn carried(&self) -> u64 {
        // SAFETY: an aligned read inside the first mapped page.
        unsafe { read_volatile(self.0.add(CARRIED_AT).cast::<u64>()) }
    }
}

pub fn write() -> Result<(), Failure> {
    let carry = Carry::open()?;
    let generation = || carry.generation();

    let mut ring = vec![Record { wall: 1, ..Record::default() }; RING];
    let first = generation();
    std::fs::write("/ready", format!("{first:016x}\n"))?;

    let mut sequence: u64 = 0;
    let mut changed: Option<u64> = None;
    let mut next = 0u64;
    loop {
        let before = generation();
        let monotonic = clock(libc::CLOCK_MONOTONIC);
        let wall = clock(libc::CLOCK_REALTIME);
        let nonce = nonce();
        let after = generation();
        ring[sequence as usize % RING] = Record { before, monotonic, wall, nonce, after };
        sequence += 1;

        match changed {
            None if after != first => changed = Some(sequence - 1),
            None => {
                if sequence % 4096 == 0 && Path::new("/stop").exists() {
                    break;
                }
                // Ends at once when the machine is copied while it spins.
                next = next.max(monotonic) + PACE;
                while clock(libc::CLOCK_MONOTONIC) < next && generation() == first {}
            }
            Some(at) if sequence - at >= AFTER => break,
            Some(_) => {}
        }
    }

    if let Some(at) = changed {
        save(&ring, at.saturating_sub(BEFORE), sequence, carry.carried())?;
    } else {
        let oldest = sequence.saturating_sub(RING as u64);
        std::fs::write("/stopped", format!("{oldest} {sequence}\n"))?;
        let want = loop {
            match std::fs::read_to_string("/want") {
                Ok(want) if want.ends_with('\n') => break want,
                _ => std::thread::sleep(Duration::from_millis(50)),
            }
        };
        let mut bounds = want.split_whitespace().map(str::parse::<u64>);
        let from = bounds.next().ok_or("no FROM")??.max(oldest);
        let to = bounds.next().ok_or("no TO")??.min(sequence);
        save(&ring, from, to, carry.carried())?;
    }
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

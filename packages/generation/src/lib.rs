//! Reads virtax's generation id: 16 random bytes that a machine gets anew each time it is started
//! from a point, before its processors run. It is what tells a copy from its original.
//!
//! virtax does not document where the id is. This is the only file that knows, and it was confirmed
//! only for virtax 0.1.25 and 0.1.27 on x86-64. Every reading checks virtax's marker first, so that on
//! another release the answer is "no id", never a wrong one.

use std::fs::File;
use std::os::fd::AsRawFd;
use std::ptr::read_volatile;

/// Two pages of physical memory: virtax's marker page, then the page that starts with the id.
const PAGES: libc::off_t = 0xd_0000;
const ID: usize = 0x1000;
const LENGTH: usize = 0x2000;
/// In the marker page.
const NUMBER: usize = 16;

const MAGIC: u64 = u64::from_le_bytes(*b"virtaxcb");
const VERSION: u32 = 1;

pub type Id = [u8; 16];

/// One life of a machine's memory: from one start to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Life {
    pub id: Id,
    /// How often this memory was started from a point: 0 since the machine booted, and one more each
    /// time. A step of two says that a life went by before anything here could note it.
    pub number: u64,
}

/// What says which life of which machine this is. Tests put their own in place of virtax's.
pub trait Generation: Send + Sync {
    /// The life now, or `None` when it cannot be read or cannot be trusted.
    fn life(&self) -> Option<Life>;

    /// Its id alone.
    fn now(&self) -> Option<Id> {
        self.life().map(|life| life.id)
    }
}

pub struct Virtax {
    pages: Option<*const u8>,
}

// SAFETY: the mapping is read-only here, never unmapped, and every access is a volatile read.
unsafe impl Send for Virtax {}
// SAFETY: as above.
unsafe impl Sync for Virtax {}

impl Virtax {
    /// Never fails: where the id cannot be read, `now` answers `None`, and the second value says why.
    pub fn open() -> (Self, Result<(), String>) {
        let mapped = map();
        let reader = Self { pages: mapped.as_ref().ok().copied() };
        let why = match mapped {
            Err(why) => Err(why),
            Ok(_) if reader.now().is_none() => Err("virtax's marker is not where 0.1.25 has it".to_owned()),
            Ok(_) => Ok(()),
        };
        (reader, why)
    }
}

fn map() -> Result<*const u8, String> {
    if !cfg!(target_arch = "x86_64") {
        return Err("only x86-64 is known".to_owned());
    }
    let memory = File::open("/dev/mem").map_err(|error| format!("/dev/mem: {error}"))?;
    // SAFETY: a new shared, read-only mapping; the result is checked before it is used.
    let pages = unsafe {
        libc::mmap(std::ptr::null_mut(), LENGTH, libc::PROT_READ, libc::MAP_SHARED, memory.as_raw_fd(), PAGES)
    };
    if pages == libc::MAP_FAILED {
        return Err(format!("/dev/mem: {}", std::io::Error::last_os_error()));
    }
    Ok(pages.cast())
}

impl Generation for Virtax {
    fn life(&self) -> Option<Life> {
        let pages = self.pages?;
        // SAFETY: `pages` is the start of a live mapping of LENGTH bytes, aligned to a page.
        unsafe { read(pages) }
    }
}

/// # Safety
/// `pages` points to LENGTH readable bytes, aligned to 8.
unsafe fn read(pages: *const u8) -> Option<Life> {
    // SAFETY: every read is aligned and inside the LENGTH bytes the caller vouches for.
    let parts = || unsafe {
        let id = pages.add(ID).cast::<u64>();
        [read_volatile(id), read_volatile(id.add(1)), read_volatile(pages.add(NUMBER).cast::<u64>())]
    };
    // SAFETY: as above.
    let marked = || unsafe {
        read_volatile(pages.cast::<u64>()) == MAGIC && read_volatile(pages.add(8).cast::<u32>()) == VERSION
    };
    // The machine can be copied between two of the reads: only two equal readings in a row count.
    for _ in 0..8 {
        let first = parts();
        if !marked() {
            return None;
        }
        if first == parts() {
            let [low, high] = [first[0], first[1]].map(u64::to_le_bytes);
            let mut id = [0; 16];
            id[..8].copy_from_slice(&low);
            id[8..].copy_from_slice(&high);
            return (id != [0; 16]).then_some(Life { id, number: first[2] });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C, align(4096))]
    struct Pages([u8; LENGTH]);

    fn pages() -> Box<Pages> {
        let mut pages = Box::new(Pages([0; LENGTH]));
        pages.0[..8].copy_from_slice(b"virtaxcb");
        pages.0[8..12].copy_from_slice(&1u32.to_le_bytes());
        pages.0[16..24].copy_from_slice(&3u64.to_le_bytes());
        pages.0[ID..ID + 16].copy_from_slice(b"0123456789abcdef");
        pages
    }

    fn life(pages: &Pages) -> Option<Life> {
        // SAFETY: Pages is LENGTH bytes, aligned to 4096.
        unsafe { read(pages.0.as_ptr()) }
    }

    #[test]
    fn the_id_is_read_beside_its_marker() {
        assert_eq!(life(&pages()), Some(Life { id: *b"0123456789abcdef", number: 3 }));
    }

    #[test]
    fn without_the_marker_there_is_no_id() {
        let mut other = pages();
        other.0[0] = b'V';
        assert_eq!(life(&other), None);
    }

    #[test]
    fn another_version_of_the_marker_is_not_trusted() {
        let mut other = pages();
        other.0[8] = 2;
        assert_eq!(life(&other), None);
    }

    #[test]
    fn an_empty_id_is_no_id() {
        let mut other = pages();
        other.0[ID..ID + 16].fill(0);
        assert_eq!(life(&other), None);
    }
}

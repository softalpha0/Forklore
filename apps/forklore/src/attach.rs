//! How `forklore run` hands a pipe to the agent: over a unix socket, one connection for each pipe.
//!
//! The runner says which pipe it is and how many bytes it has taken out of it, and gives the pipe's
//! reading end along. The agent reads the pipe without taking anything out, puts the lines on disk,
//! and then says up to which byte the runner may take it out. So a line is in the pipe or on disk
//! at every moment, whichever of the two is killed.

use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;

pub const SOCKET: &str = "/run/forklore.sock";
/// Said by the agent in place of a byte count: the pipe is closed and every line in it is on disk.
pub const FINISHED: u64 = u64::MAX;

const NAME: usize = 16;
const HEAD: usize = 16 + 8 + NAME;

pub struct Attached {
    pub source: [u8; 16],
    pub name: String,
    pub consumed: u64,
    pub pipe: OwnedFd,
    pub runner: UnixStream,
}

/// Room for the one descriptor, aligned as a control message has to be.
#[repr(C, align(8))]
struct Control([u8; 64]);

pub fn give(
    agent: &mut UnixStream,
    source: [u8; 16],
    name: &str,
    consumed: u64,
    pipe: BorrowedFd<'_>,
) -> io::Result<()> {
    let mut head = [0u8; HEAD];
    head[..16].copy_from_slice(&source);
    head[16..24].copy_from_slice(&consumed.to_le_bytes());
    head[24..24 + name.len()].copy_from_slice(name.as_bytes());
    let mut part = libc::iovec { iov_base: head.as_mut_ptr().cast(), iov_len: 1 };
    let mut control = Control([0; 64]);
    // SAFETY: the message points at live buffers for the whole call, and the control buffer has room
    // for one descriptor.
    let sent = unsafe {
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &mut part;
        message.msg_iovlen = 1;
        message.msg_control = control.0.as_mut_ptr().cast();
        message.msg_controllen = libc::CMSG_SPACE(4) as _;
        let first = libc::CMSG_FIRSTHDR(&message);
        (*first).cmsg_level = libc::SOL_SOCKET;
        (*first).cmsg_type = libc::SCM_RIGHTS;
        (*first).cmsg_len = libc::CMSG_LEN(4) as _;
        libc::CMSG_DATA(first).cast::<libc::c_int>().write_unaligned(pipe.as_raw_fd());
        libc::sendmsg(agent.as_raw_fd(), &message, libc::MSG_NOSIGNAL)
    };
    if sent != 1 {
        return Err(io::Error::last_os_error());
    }
    agent.write_all(&head[1..])
}

pub fn receive(mut runner: UnixStream) -> io::Result<Attached> {
    let mut head = [0u8; HEAD];
    let mut part = libc::iovec { iov_base: head.as_mut_ptr().cast(), iov_len: 1 };
    let mut control = Control([0; 64]);
    // SAFETY: as in `give`; a descriptor the kernel put in the control buffer is ours alone.
    let pipe = unsafe {
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &mut part;
        message.msg_iovlen = 1;
        message.msg_control = control.0.as_mut_ptr().cast();
        message.msg_controllen = libc::CMSG_SPACE(4) as _;
        if libc::recvmsg(runner.as_raw_fd(), &mut message, libc::MSG_CMSG_CLOEXEC) != 1 {
            return Err(io::Error::last_os_error());
        }
        let first = libc::CMSG_FIRSTHDR(&message);
        if first.is_null() || (*first).cmsg_type != libc::SCM_RIGHTS {
            return Err(io::Error::other("no pipe came along"));
        }
        OwnedFd::from_raw_fd(libc::CMSG_DATA(first).cast::<libc::c_int>().read_unaligned())
    };
    runner.read_exact(&mut head[1..])?;
    let (mut source, mut consumed) = ([0; 16], [0; 8]);
    source.copy_from_slice(&head[..16]);
    consumed.copy_from_slice(&head[16..24]);
    let name = String::from_utf8_lossy(&head[24..]).trim_end_matches('\0').to_owned();
    Ok(Attached { source, name, consumed: u64::from_le_bytes(consumed), pipe, runner })
}

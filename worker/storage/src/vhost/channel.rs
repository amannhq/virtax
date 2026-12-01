use std::io::{IoSliceMut, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::{Mutex, PoisonError};

use nix::sys::socket::{ControlMessageOwned, MsgFlags, recvmsg};

const HEADER: usize = 12;
const SET_BACKEND_REQ_FD: u32 = 21;
const CONFIG_CHANGE_MSG: u32 = 2;
const VERSION: u32 = 1;
const ATTACHED: usize = 32;

#[derive(Default)]
pub struct Channel(Mutex<Option<UnixStream>>);

impl Channel {
    pub(super) fn peek(&self, stream: &UnixStream) -> std::io::Result<()> {
        let mut header = [0u8; HEADER];
        let mut space = nix::cmsg_space!([RawFd; ATTACHED]);
        let mut slices = [IoSliceMut::new(&mut header)];
        let peeked = recvmsg::<()>(
            stream.as_raw_fd(),
            &mut slices,
            Some(&mut space),
            MsgFlags::MSG_PEEK | MsgFlags::MSG_WAITALL | MsgFlags::MSG_CMSG_CLOEXEC,
        )?;
        let fds: Vec<OwnedFd> = peeked
            .cmsgs()?
            .flat_map(|message| match message {
                ControlMessageOwned::ScmRights(fds) => fds,
                _ => Vec::new(),
            })
            // SAFETY: the kernel installed these descriptors for this peek alone, so nothing else owns them.
            .map(|fd| unsafe { OwnedFd::from_raw_fd(fd) })
            .collect();
        let bytes = peeked.bytes;
        let request = header
            .first_chunk::<4>()
            .filter(|_| bytes >= HEADER)
            .map(|code| u32::from_le_bytes(*code));
        if request == Some(SET_BACKEND_REQ_FD)
            && let Some(fd) = fds.into_iter().next()
        {
            *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(UnixStream::from(fd));
        }
        Ok(())
    }

    pub fn config_changed(&self) -> std::io::Result<bool> {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(channel) = held.as_mut() else {
            return Ok(false);
        };
        let mut message = [0u8; HEADER];
        message[..4].copy_from_slice(&CONFIG_CHANGE_MSG.to_le_bytes());
        message[4..8].copy_from_slice(&VERSION.to_le_bytes());
        channel.write_all(&message)?;
        Ok(true)
    }
}

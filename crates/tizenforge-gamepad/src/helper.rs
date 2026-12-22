use std::io::{ErrorKind, Result};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};

// The receiver of the open event nodes. A sender connects to the abstract socket and sends one message for each gamepad:
// one byte with the number of the node, and the descriptor as `SCM_RIGHTS`.
pub(super) struct Helper {
    listener: UnixListener,
    connection: Option<UnixStream>,
}

pub(super) enum Change {
    Connected,
    Received(u8, OwnedFd),
}

impl Helper {
    pub(super) fn listen(socket: &str) -> Result<Helper> {
        let listener = UnixListener::bind_addr(&SocketAddr::from_abstract_name(socket)?)?;
        listener.set_nonblocking(true)?;
        Ok(Helper { listener, connection: None })
    }

    pub(super) fn listener(&self) -> BorrowedFd<'_> {
        self.listener.as_fd()
    }

    pub(super) fn connection(&self) -> Option<BorrowedFd<'_>> {
        self.connection.as_ref().map(AsFd::as_fd)
    }

    // Gives the next change, or none if the socket has no more data.
    pub(super) fn next(&mut self) -> Option<Change> {
        while let Some(connection) = &self.connection {
            match receive(connection) {
                Ok(Some((node, Some(fd)))) => return Some(Change::Received(node, fd)),
                Ok(Some((node, None))) => log::warn!("gamepad: the helper sent no descriptor for event{node}"),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Ok(None) | Err(_) => {
                    log::info!("gamepad: helper disconnected");
                    self.connection = None;
                }
            }
        }
        // A new helper replaces a silent one. A connection that waits would keep the listener readable.
        let (connection, _) = self.listener.accept().ok()?;
        connection.set_nonblocking(true).ok()?;
        log::info!("gamepad: helper connected");
        self.connection = Some(connection);
        Some(Change::Connected)
    }
}

fn receive(connection: &UnixStream) -> Result<Option<(u8, Option<OwnedFd>)>> {
    const FD_SIZE: u32 = std::mem::size_of::<libc::c_int>() as u32;
    let mut node = 0u8;
    let mut iov = libc::iovec { iov_base: (&mut node as *mut u8).cast(), iov_len: 1 };
    // Words of 64 bits give the alignment of cmsghdr.
    let mut control = [0u64; 8];
    // SAFETY: msghdr has only integers and raw pointers, so all zeros is a valid value.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut iov;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    // SAFETY: CMSG_SPACE only computes a size.
    message.msg_controllen = unsafe { libc::CMSG_SPACE(FD_SIZE) } as _;
    // SAFETY: the socket is open, and the iovec and the control buffer live and have the sizes in the message.
    let count = unsafe { libc::recvmsg(connection.as_raw_fd(), &mut message, libc::MSG_DONTWAIT | libc::MSG_CMSG_CLOEXEC) };
    if count < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: recvmsg filled the message, and CMSG_FIRSTHDR gives null or a header inside the control buffer.
    let header = unsafe { libc::CMSG_FIRSTHDR(&message).as_ref() };
    // The length has 32 bits on the TV.
    #[allow(clippy::unnecessary_cast)]
    // SAFETY: CMSG_LEN only computes a size. The length check makes sure that the data holds one descriptor,
    // and the kernel installed that descriptor for this process only.
    let fd = header
        .filter(|h| h.cmsg_level == libc::SOL_SOCKET && h.cmsg_type == libc::SCM_RIGHTS)
        .filter(|h| h.cmsg_len as usize >= unsafe { libc::CMSG_LEN(FD_SIZE) } as usize)
        .map(|h| unsafe { OwnedFd::from_raw_fd(libc::CMSG_DATA(h).cast::<libc::c_int>().read_unaligned()) });
    Ok((count > 0).then_some((node, fd)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(stream: &UnixStream, node: u8, fd: BorrowedFd) {
        let mut node = node;
        let mut iov = libc::iovec { iov_base: (&mut node as *mut u8).cast(), iov_len: 1 };
        let mut control = [0u64; 8];
        // SAFETY: msghdr has only integers and raw pointers, so all zeros is a valid value.
        let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
        message.msg_iov = &mut iov;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr().cast();
        // SAFETY: the control buffer has room for one header with one descriptor, and all buffers live during sendmsg.
        unsafe {
            message.msg_controllen = libc::CMSG_SPACE(4) as _;
            let header = libc::CMSG_FIRSTHDR(&message);
            (*header).cmsg_level = libc::SOL_SOCKET;
            (*header).cmsg_type = libc::SCM_RIGHTS;
            (*header).cmsg_len = libc::CMSG_LEN(4) as _;
            libc::CMSG_DATA(header).cast::<libc::c_int>().write_unaligned(fd.as_raw_fd());
            assert_eq!(libc::sendmsg(stream.as_raw_fd(), &message, 0), 1);
        }
    }

    #[test]
    fn the_helper_passes_descriptors() {
        let name = format!("tizenforge-test-{}", std::process::id());
        let mut helper = Helper::listen(&name).unwrap();
        assert!(helper.next().is_none());
        for _ in 0..2 {
            let stream = UnixStream::connect_addr(&SocketAddr::from_abstract_name(&name).unwrap()).unwrap();
            let file = std::fs::File::open("/dev/zero").unwrap();
            send(&stream, 7, file.as_fd());
            send(&stream, 9, file.as_fd());
            assert!(matches!(helper.next(), Some(Change::Connected)));
            for expected in [7, 9] {
                let Some(Change::Received(node, fd)) = helper.next() else { panic!("no descriptor") };
                assert_eq!(node, expected);
                let mut byte = [1u8];
                std::io::Read::read_exact(&mut std::fs::File::from(fd), &mut byte).unwrap();
                assert_eq!(byte, [0]);
            }
            assert!(helper.next().is_none());
            assert!(helper.connection().is_some());
            drop(stream);
            assert!(helper.next().is_none());
            assert!(helper.connection().is_none());
        }
    }

    #[test]
    fn a_new_helper_replaces_a_silent_one() {
        let name = format!("tizenforge-test-replace-{}", std::process::id());
        let mut helper = Helper::listen(&name).unwrap();
        let connect = || UnixStream::connect_addr(&SocketAddr::from_abstract_name(&name).unwrap()).unwrap();
        let file = std::fs::File::open("/dev/zero").unwrap();
        let first = connect();
        assert!(matches!(helper.next(), Some(Change::Connected)));
        send(&first, 1, file.as_fd());
        let second = connect();
        send(&second, 2, file.as_fd());
        assert!(matches!(helper.next(), Some(Change::Received(1, _))));
        assert!(matches!(helper.next(), Some(Change::Connected)));
        assert!(matches!(helper.next(), Some(Change::Received(2, _))));
        assert!(helper.next().is_none());
    }
}

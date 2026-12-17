// HomeKit negotiates a pair of source ports. Keep the controller's existing
// bindings and send SRTP on them, without copying it through the HAP runtime.
use crate::Result;
use serde::Deserialize;
use std::{
    io,
    net::{IpAddr, SocketAddr, UdpSocket},
    os::fd::{AsRawFd, FromRawFd, RawFd},
};

#[derive(Deserialize)]
pub struct Ports {
    pub video: Endpoint,
    pub audio: Endpoint,
}

#[derive(Deserialize)]
pub struct Endpoint {
    fd: RawFd,
    source: SocketAddr,
    target: SocketAddr,
}

fn allowed(source: IpAddr, target: IpAddr) -> bool {
    if source.is_loopback() {
        return target.is_loopback() && source.is_ipv4() == target.is_ipv4();
    }
    match (source, target) {
        (IpAddr::V4(a), IpAddr::V4(b)) => a.is_private() && b.is_private(),
        (IpAddr::V6(a), IpAddr::V6(b)) => a.is_unique_local() && b.is_unique_local(),
        _ => false,
    }
}

impl Endpoint {
    pub fn socket(&self) -> Result<(UdpSocket, SocketAddr)> {
        if self.fd < 3 || self.target.port() == 0 || !allowed(self.source.ip(), self.target.ip()) {
            return Err("invalid direct media endpoint".into());
        }
        // SAFETY: fcntl checks the supplied number. Only take ownership
        // of a newly allocated descriptor, never of the plan's raw number.
        let copy = unsafe { libc::fcntl(self.fd, libc::F_DUPFD_CLOEXEC, 3) };
        if copy < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let socket = unsafe { UdpSocket::from_raw_fd(copy) };
        let mut kind: libc::c_int = 0;
        let mut size = std::mem::size_of_val(&kind) as libc::socklen_t;
        // SAFETY: kind and size are writable for the supplied lengths.
        if unsafe {
            libc::getsockopt(
                copy,
                libc::SOL_SOCKET,
                libc::SO_TYPE,
                (&mut kind as *mut libc::c_int).cast(),
                &mut size,
            )
        } != 0
            || kind != libc::SOCK_DGRAM
            || socket.local_addr()? != self.source
        {
            return Err("unexpected inherited socket".into());
        }
        Ok((socket, self.target))
    }
}

pub fn send(socket: &UdpSocket, target: SocketAddr, data: &[u8]) -> io::Result<()> {
    // O_NONBLOCK is shared with Tokio. Never change socket flags in the worker.
    match socket.send_to(data, target) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
            let mut fd = libc::pollfd {
                fd: socket.as_raw_fd(),
                events: libc::POLLOUT,
                revents: 0,
            };
            // SAFETY: poll is given one live pollfd for the duration of this call.
            if unsafe { libc::poll(&mut fd, 1, 15) } <= 0 {
                return Err(e);
            }
            socket.send_to(data, target).map(|_| ())
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_source_and_feedback_socket_alive() {
        for addr in ["127.0.0.1:0", "[::1]:0"] {
            let parent = UdpSocket::bind(addr).unwrap();
            let client = UdpSocket::bind(addr).unwrap();
            let wait = Some(std::time::Duration::from_secs(1));
            client.set_read_timeout(wait).unwrap();
            parent.set_read_timeout(wait).unwrap();
            let mut endpoint = Endpoint {
                fd: parent.as_raw_fd(),
                source: parent.local_addr().unwrap(),
                target: client.local_addr().unwrap(),
            };
            let (tx, target) = endpoint.socket().unwrap();
            send(&tx, target, b"media").unwrap();
            let mut buf = [0; 20];
            assert_eq!(client.recv_from(&mut buf).unwrap(), (5, endpoint.source));
            drop(tx);
            client.send_to(b"rtcp", endpoint.source).unwrap();
            assert_eq!(parent.recv_from(&mut buf).unwrap(), (4, target));
            endpoint.source.set_port(0);
            assert!(endpoint.socket().is_err());
            endpoint.fd = -1;
            assert!(endpoint.socket().is_err());
        }
    }
    #[test]
    fn rejects_external_and_cross_family_targets() {
        for (src, dst) in [
            ("127.0.0.1", "192.168.1.1"),
            ("192.168.1.1", "127.0.0.1"),
            ("192.168.1.1", "203.0.113.1"),
            ("fd00::1", "192.168.1.1"),
            ("fd00::1", "2001:db8::1"),
        ] {
            assert!(!allowed(src.parse().unwrap(), dst.parse().unwrap()));
        }
    }
}

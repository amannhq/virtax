use std::ffi::{CStr, CString, OsString, c_char, c_short, c_uchar, c_ulong};
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use tokio::io::unix::AsyncFd;

use nix::sys::socket::{
    AddressFamily, SockFlag, SockType, SockaddrIn, bind, setsockopt, socket, sockopt,
};

use super::dhcp::{Hardware, Settings};

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Net(String);

impl std::fmt::Display for Net {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

pub fn nets() -> io::Result<Vec<Net>> {
    // SAFETY: if_nameindex returns a list ending in a zero index, or null on failure.
    let list = unsafe { libc::if_nameindex() };
    if list.is_null() {
        return Err(io::Error::last_os_error());
    }
    let mut names = Vec::new();
    let mut at = list;
    // SAFETY: every entry up to the one with index zero is valid, with a NUL-terminated name.
    while let Some(entry) = unsafe { at.as_ref() }
        && entry.if_index != 0
    {
        // SAFETY: as above.
        let name = unsafe { CStr::from_ptr(entry.if_name) };
        names.push(name.to_string_lossy().into_owned());
        // SAFETY: the entry is not the last, so the next one is in the list.
        at = unsafe { at.add(1) };
    }
    // SAFETY: the list came from if_nameindex and is freed once.
    unsafe { libc::if_freenameindex(list) };
    let control = control()?;
    Ok(names
        .into_iter()
        .map(Net)
        .filter(|net| {
            flags(&control, net)
                .is_ok_and(|flags| flags & c_short::try_from(libc::IFF_LOOPBACK).unwrap_or(0) == 0)
        })
        .collect())
}

fn control() -> io::Result<OwnedFd> {
    socket(
        AddressFamily::Inet,
        SockType::Datagram,
        SockFlag::SOCK_CLOEXEC,
        None,
    )
    .map_err(io::Error::from)
}

fn named(net: &Net) -> io::Result<libc::ifreq> {
    // SAFETY: ifreq is plain data, valid when zeroed.
    let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
    let name = net.0.as_bytes();
    if name.len() >= request.ifr_name.len() {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    for (to, from) in request.ifr_name.iter_mut().zip(name) {
        *to = c_char::from_ne_bytes([*from]);
    }
    Ok(request)
}

fn ask<T>(control: &OwnedFd, request: c_ulong, value: &mut T) -> io::Result<()> {
    // SAFETY: each request this module makes takes a pointer to the structure it is given.
    match unsafe { libc::ioctl(control.as_raw_fd(), request, std::ptr::from_mut(value)) } {
        -1 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

fn flags(control: &OwnedFd, net: &Net) -> io::Result<c_short> {
    let mut request = named(net)?;
    ask(control, libc::SIOCGIFFLAGS, &mut request)?;
    // SAFETY: SIOCGIFFLAGS fills the flags.
    Ok(unsafe { request.ifr_ifru.ifru_flags })
}

pub fn up(net: &Net) -> io::Result<()> {
    let control = control()?;
    let mut request = named(net)?;
    let flags = flags(&control, net)?;
    request.ifr_ifru.ifru_flags = flags | c_short::try_from(libc::IFF_UP).unwrap_or(1);
    ask(&control, libc::SIOCSIFFLAGS, &mut request)
}

pub fn loopback() -> io::Result<()> {
    up(&Net("lo".to_owned()))
}

pub fn hardware(net: &Net) -> io::Result<Hardware> {
    let control = control()?;
    let mut request = named(net)?;
    ask(&control, libc::SIOCGIFHWADDR, &mut request)?;
    // SAFETY: SIOCGIFHWADDR fills the hardware address.
    let data = unsafe { request.ifr_ifru.ifru_hwaddr }.sa_data;
    let mut hardware = [0; 6];
    for (to, from) in hardware.iter_mut().zip(data) {
        *to = from.to_ne_bytes()[0];
    }
    Ok(Hardware(hardware))
}

fn sockaddr(address: Ipv4Addr) -> libc::sockaddr {
    let inet = libc::sockaddr_in {
        sin_family: libc::sa_family_t::try_from(libc::AF_INET).unwrap_or(2),
        sin_port: 0,
        sin_addr: libc::in_addr {
            s_addr: u32::from(address).to_be(),
        },
        sin_zero: [0; 8],
    };
    // SAFETY: sockaddr_in and sockaddr are both 16 bytes of plain data.
    unsafe { std::mem::transmute::<libc::sockaddr_in, libc::sockaddr>(inet) }
}

#[repr(C)]
struct Route {
    pad1: c_ulong,
    destination: libc::sockaddr,
    gateway: libc::sockaddr,
    mask: libc::sockaddr,
    flags: libc::c_ushort,
    pad2: c_short,
    pad3: c_ulong,
    tos: c_uchar,
    class: c_uchar,
    pad4: [c_short; 3],
    metric: c_short,
    device: *mut c_char,
    mtu: c_ulong,
    window: c_ulong,
    irtt: libc::c_ushort,
}

pub fn apply(net: &Net, settings: &Settings) -> io::Result<()> {
    let control = control()?;
    let mut request = named(net)?;
    request.ifr_ifru.ifru_addr = sockaddr(settings.address);
    ask(&control, libc::SIOCSIFADDR, &mut request)?;
    request.ifr_ifru.ifru_netmask = sockaddr(settings.mask());
    ask(&control, libc::SIOCSIFNETMASK, &mut request)?;
    if let Some(mtu) = settings.mtu {
        request.ifr_ifru.ifru_mtu = i32::from(mtu);
        ask(&control, libc::SIOCSIFMTU, &mut request)?;
    }
    if let Some(gateway) = settings.gateway {
        let device = CString::new(net.0.as_bytes())
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        let mut route = Route {
            pad1: 0,
            destination: sockaddr(Ipv4Addr::UNSPECIFIED),
            gateway: sockaddr(gateway),
            mask: sockaddr(Ipv4Addr::UNSPECIFIED),
            flags: libc::RTF_UP | libc::RTF_GATEWAY,
            pad2: 0,
            pad3: 0,
            tos: 0,
            class: 0,
            pad4: [0; 3],
            metric: 0,
            device: device.as_ptr().cast_mut(),
            mtu: 0,
            window: 0,
            irtt: 0,
        };
        match ask(&control, libc::SIOCADDRT, &mut route) {
            Err(error) if error.raw_os_error() == Some(libc::EEXIST) => {}
            other => other?,
        }
    }
    Ok(())
}

pub fn speak(net: &Net) -> io::Result<tokio::net::UdpSocket> {
    let socket = socket(
        AddressFamily::Inet,
        SockType::Datagram,
        SockFlag::SOCK_CLOEXEC | SockFlag::SOCK_NONBLOCK,
        None,
    )?;
    setsockopt(&socket, sockopt::ReuseAddr, &true)?;
    setsockopt(&socket, sockopt::Broadcast, &true)?;
    setsockopt(&socket, sockopt::BindToDevice, &OsString::from(&net.0))?;
    bind(
        socket.as_raw_fd(),
        &SockaddrIn::from(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 68)),
    )?;
    tokio::net::UdpSocket::from_std(std::net::UdpSocket::from(socket))
}

pub struct Heard(AsyncFd<OwnedFd>);

pub fn hear(net: &Net) -> io::Result<Heard> {
    let name =
        CString::new(net.0.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: the name is NUL-terminated and lives across the call.
    let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
    if index == 0 {
        return Err(io::Error::last_os_error());
    }
    let protocol = u16::try_from(libc::ETH_P_IP).unwrap_or(0x0800).to_be();
    // SAFETY: socket takes no pointers.
    let fd = unsafe {
        libc::socket(
            libc::AF_PACKET,
            libc::SOCK_DGRAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            i32::from(protocol),
        )
    };
    if fd == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the descriptor was just made and is owned here alone.
    let socket = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: sockaddr_ll is plain data, valid when zeroed.
    let mut address: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
    address.sll_family = libc::c_ushort::try_from(libc::AF_PACKET).unwrap_or(17);
    address.sll_protocol = protocol;
    address.sll_ifindex =
        i32::try_from(index).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let length = libc::socklen_t::try_from(std::mem::size_of::<libc::sockaddr_ll>()).unwrap_or(20);
    // SAFETY: the address is a sockaddr_ll of the length given, alive across the call.
    let bound = unsafe {
        libc::bind(
            socket.as_raw_fd(),
            std::ptr::from_ref(&address).cast::<libc::sockaddr>(),
            length,
        )
    };
    if bound == -1 {
        return Err(io::Error::last_os_error());
    }
    crate::channel::own(socket).map(Heard)
}

impl Heard {
    pub async fn recv<'b>(&self, buffer: &'b mut [u8]) -> io::Result<Option<&'b [u8]>> {
        let received = loop {
            let mut ready = self.0.readable().await?;
            match ready.try_io(|socket| {
                // SAFETY: the buffer is writable for its whole length.
                match unsafe {
                    libc::recv(
                        socket.as_raw_fd(),
                        buffer.as_mut_ptr().cast(),
                        buffer.len(),
                        0,
                    )
                } {
                    -1 => Err(io::Error::last_os_error()),
                    received => Ok(usize::try_from(received).unwrap_or(0)),
                }
            }) {
                Ok(received) => break received?,
                Err(_) => continue,
            }
        };
        Ok(payload(&buffer[..received]))
    }
}

fn payload(packet: &[u8]) -> Option<&[u8]> {
    const UDP: u8 = 17;
    const CLIENT: u16 = 68;
    let (&first, _) = packet.split_first()?;
    if first >> 4 != 4 || *packet.get(9)? != UDP {
        return None;
    }
    let fragment = u16::from_be_bytes([*packet.get(6)?, *packet.get(7)?]);
    if fragment & 0x3fff != 0 {
        return None;
    }
    let header = usize::from(first & 0x0f) * 4;
    let total = usize::from(u16::from_be_bytes([*packet.get(2)?, *packet.get(3)?]));
    let datagram = packet.get(header..total)?;
    let port = u16::from_be_bytes([*datagram.get(2)?, *datagram.get(3)?]);
    let length = usize::from(u16::from_be_bytes([*datagram.get(4)?, *datagram.get(5)?]));
    if port != CLIENT {
        return None;
    }
    datagram.get(8..length)
}

#[cfg(test)]
mod tests {
    use super::payload;

    fn packet(protocol: u8, port: u16, fragment: u16, said: &[u8]) -> Vec<u8> {
        let udp = 8 + said.len();
        let total = u16::try_from(20 + udp).expect("small");
        let mut packet = vec![0x45, 0];
        packet.extend_from_slice(&total.to_be_bytes());
        packet.extend_from_slice(&[0, 0]);
        packet.extend_from_slice(&fragment.to_be_bytes());
        packet.extend_from_slice(&[64, protocol, 0, 0, 10, 0, 0, 1, 255, 255, 255, 255]);
        packet.extend_from_slice(&67_u16.to_be_bytes());
        packet.extend_from_slice(&port.to_be_bytes());
        packet.extend_from_slice(&u16::try_from(udp).expect("small").to_be_bytes());
        packet.extend_from_slice(&[0, 0]);
        packet.extend_from_slice(said);
        packet.extend_from_slice(&[0xee; 4]);
        packet
    }

    #[test]
    fn what_comes_to_the_client_port_is_heard_without_trailing_bytes() {
        assert_eq!(payload(&packet(17, 68, 0, b"offer")), Some(&b"offer"[..]));
    }

    #[test]
    fn other_packets_are_not_heard() {
        assert_eq!(payload(&packet(6, 68, 0, b"offer")), None);
        assert_eq!(payload(&packet(17, 67, 0, b"offer")), None);
        assert_eq!(payload(&packet(17, 68, 0x2000, b"offer")), None);
        assert_eq!(payload(&[0x45]), None);
    }
}

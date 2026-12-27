//! Linux IPv4 loopback authentication. The kernel's inet_diag response identifies
//! the owner of the connecting socket. Host root is the trusted principal.
use std::{
    fs::File,
    io, mem,
    net::{Ipv4Addr, SocketAddr},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    os::unix::fs::MetadataExt,
};
use tokio::net::TcpStream;

const SOCK_DIAG_BY_FAMILY: u16 = 20;
const ESTABLISHED: u8 = 1;

// Linux `nsfs` initial namespace inode constants (`include/uapi/linux/nsfs.h`).
// `user` and `pid` have been fixed since Linux 3.8. `NET_NS_INIT_INO` arrived
// in Linux 6.17; earlier kernels (including Debian 13's 6.12) allocate
// `init_net`'s inode dynamically starting at `PROC_DYNAMIC_FIRST`
// (`0xF0000000` = 4026531840). On those kernels, `SO_NETNS_COOKIE` (Linux
// 5.14+) uniquely identifies `init_net` with cookie `1` (`INIT_NET_COOKIE`),
// while every non-initial netns receives a strictly greater cookie; on kernels
// before 5.14 (`ENOPROTOOPT`), `/proc/sys/net/core/netdev_max_backlog` is
// registered only in `init_net`.
const USER_NS_INIT_INO: u64 = 0xEFFF_FFFD; // 4026531837
const PID_NS_INIT_INO: u64 = 0xEFFF_FFFC; // 4026531836
const NET_NS_INIT_INO: u64 = 0xEFFF_FFF9; // 4026531833
const PROC_DYNAMIC_FIRST: u64 = 0xF000_0000; // 4026531840
const INIT_NET_COOKIE: u64 = 1;

const NSIO: u32 = 0xb7;

#[cfg(any(
    target_arch = "powerpc",
    target_arch = "powerpc64",
    target_arch = "mips",
    target_arch = "mips32r6",
    target_arch = "mips64",
    target_arch = "mips64r6",
    target_arch = "sparc",
    target_arch = "sparc64",
))]
const fn ns_io(nr: u32) -> libc::Ioctl {
    // _IOC_NONE=1, dirshift=29
    ((1u32 << 29) | (NSIO << 8) | nr) as libc::Ioctl
}

#[cfg(not(any(
    target_arch = "powerpc",
    target_arch = "powerpc64",
    target_arch = "mips",
    target_arch = "mips32r6",
    target_arch = "mips64",
    target_arch = "mips64r6",
    target_arch = "sparc",
    target_arch = "sparc64",
)))]
const fn ns_io(nr: u32) -> libc::Ioctl {
    // asm-generic/ioctl.h: _IOC_NONE=0
    ((NSIO << 8) | nr) as libc::Ioctl
}

const NS_GET_USERNS: libc::Ioctl = ns_io(0x1);
const NS_GET_NSTYPE: libc::Ioctl = ns_io(0x3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NetNsCookie {
    /// Kernel supports `SO_NETNS_COOKIE` (Linux 5.14+) and returned this cookie.
    Known(u64),
    /// Kernel returned `ENOPROTOOPT` for `SO_NETNS_COOKIE` (Linux < 5.14).
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NamespaceProbe {
    user_ino: u64,
    pid_ino: u64,
    net_ino: u64,
    net_owner_user_ino: u64,
    /// Only queried when `net_ino` is dynamic (`>= PROC_DYNAMIC_FIRST`).
    net_cookie: Option<NetNsCookie>,
    /// Whether `/proc/sys/net/core/netdev_max_backlog` exists on procfs.
    /// Only used when `net_cookie` is `Some(NetNsCookie::Unsupported)` (Linux < 5.14).
    init_net_sysctl_present: bool,
}

fn is_host_namespaces(p: NamespaceProbe) -> bool {
    if p.user_ino != USER_NS_INIT_INO || p.pid_ino != PID_NS_INIT_INO {
        return false;
    }
    if p.net_owner_user_ino != USER_NS_INIT_INO {
        return false;
    }
    // Linux 6.17+: `init_net` has the reserved fixed inode `NET_NS_INIT_INO`;
    // dynamic network namespaces always get inodes >= `PROC_DYNAMIC_FIRST`.
    if p.net_ino == NET_NS_INIT_INO {
        return true;
    }
    if p.net_ino < PROC_DYNAMIC_FIRST || p.net_ino > u32::MAX as u64 {
        return false;
    }
    match p.net_cookie {
        Some(NetNsCookie::Known(cookie)) => cookie == INIT_NET_COOKIE,
        Some(NetNsCookie::Unsupported) => p.init_net_sysctl_present,
        None => false,
    }
}

fn open_ns(path: &str, expected_type: libc::c_int) -> Option<(File, u64)> {
    let file = File::open(path).ok()?;
    let nstype = unsafe { libc::ioctl(file.as_raw_fd(), NS_GET_NSTYPE, 0 as libc::c_ulong) };
    if nstype != expected_type {
        return None;
    }
    let ino = file.metadata().ok()?.ino();
    Some((file, ino))
}

fn ns_owner_user_ino(ns: &File) -> Option<u64> {
    let raw = unsafe { libc::ioctl(ns.as_raw_fd(), NS_GET_USERNS, 0 as libc::c_ulong) };
    if raw < 0 {
        return None;
    }
    let owner = unsafe { File::from_raw_fd(raw) };
    let nstype = unsafe { libc::ioctl(owner.as_raw_fd(), NS_GET_NSTYPE, 0 as libc::c_ulong) };
    if nstype != libc::CLONE_NEWUSER {
        return None;
    }
    Some(owner.metadata().ok()?.ino())
}

fn net_ns_cookie() -> Option<NetNsCookie> {
    let raw = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
    if raw < 0 {
        return None;
    }
    let sock = unsafe { OwnedFd::from_raw_fd(raw) };
    let mut cookie: u64 = 0;
    let mut len = mem::size_of_val(&cookie) as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            sock.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_NETNS_COOKIE,
            (&mut cookie as *mut u64).cast(),
            &mut len,
        )
    };
    if rc == 0 {
        (len == mem::size_of_val(&cookie) as libc::socklen_t)
            .then_some(NetNsCookie::Known(cookie))
    } else if io::Error::last_os_error().raw_os_error() == Some(libc::ENOPROTOOPT) {
        Some(NetNsCookie::Unsupported)
    } else {
        None
    }
}

fn has_init_net_sysctl() -> bool {
    let Ok(file) = File::open("/proc/sys/net/core/netdev_max_backlog") else {
        return false;
    };
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return false;
    }
    let mut stat: libc::statfs = unsafe { mem::zeroed() };
    let rc = unsafe { libc::fstatfs(file.as_raw_fd(), &mut stat) };
    rc == 0 && (stat.f_type as u64) == (libc::PROC_SUPER_MAGIC as u64)
}

pub fn host_namespaces() -> bool {
    let Some((_, user_ino)) = open_ns("/proc/thread-self/ns/user", libc::CLONE_NEWUSER) else {
        return false;
    };
    let Some((_, pid_ino)) = open_ns("/proc/thread-self/ns/pid", libc::CLONE_NEWPID) else {
        return false;
    };
    if user_ino != USER_NS_INIT_INO || pid_ino != PID_NS_INIT_INO {
        return false;
    }
    let Some((net_file, net_ino)) = open_ns("/proc/thread-self/ns/net", libc::CLONE_NEWNET) else {
        return false;
    };
    let Some(net_owner_user_ino) = ns_owner_user_ino(&net_file) else {
        return false;
    };
    let (net_cookie, init_net_sysctl_present) = if net_ino == NET_NS_INIT_INO {
        (None, false)
    } else if net_ino >= PROC_DYNAMIC_FIRST && net_ino <= u32::MAX as u64 {
        let cookie = net_ns_cookie();
        let sysctl = matches!(cookie, Some(NetNsCookie::Unsupported)) && has_init_net_sysctl();
        (cookie, sysctl)
    } else {
        (None, false)
    };
    is_host_namespaces(NamespaceProbe {
        user_ino,
        pid_ino,
        net_ino,
        net_owner_user_ino,
        net_cookie,
        init_net_sysctl_present,
    })
}

fn peer_uid(local: SocketAddr, remote: SocketAddr) -> io::Result<u32> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "unverified loopback peer");
    if local.ip() != Ipv4Addr::LOCALHOST || remote.ip() != Ipv4Addr::LOCALHOST {
        return Err(invalid());
    }
    // A fresh connected netlink socket per lookup isolates replies. Verify the sender
    // sockaddr as well as the echoed sequence, tuple, state and inode.
    let raw = unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC,
            libc::NETLINK_SOCK_DIAG,
        )
    };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let socket = unsafe { OwnedFd::from_raw_fd(raw) };
    let fd = socket.as_raw_fd();
    let mut kernel: libc::sockaddr_nl = unsafe { mem::zeroed() };
    kernel.nl_family = libc::AF_NETLINK as _;
    let size = mem::size_of_val(&kernel) as libc::socklen_t;
    if unsafe { libc::connect(fd, (&kernel as *const libc::sockaddr_nl).cast(), size) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let timeout = libc::timeval {
        tv_sec: 0,
        tv_usec: 200_000,
    };
    if unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            (&timeout as *const libc::timeval).cast(),
            mem::size_of_val(&timeout) as _,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    // nlmsghdr (16) followed by inet_diag_req_v2 (56); ports and addresses are network order.
    let mut request = [0u8; 72];
    request[..4].copy_from_slice(&72u32.to_ne_bytes());
    request[4..6].copy_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
    request[6..8].copy_from_slice(&(libc::NLM_F_REQUEST as u16).to_ne_bytes());
    request[8..12].copy_from_slice(&1u32.to_ne_bytes());
    request[16] = libc::AF_INET as u8;
    request[17] = libc::IPPROTO_TCP as u8;
    request[20..24].copy_from_slice(&(1u32 << ESTABLISHED).to_ne_bytes());
    request[24..26].copy_from_slice(&remote.port().to_be_bytes());
    request[26..28].copy_from_slice(&local.port().to_be_bytes());
    request[28..32].copy_from_slice(&Ipv4Addr::LOCALHOST.octets());
    request[44..48].copy_from_slice(&Ipv4Addr::LOCALHOST.octets());
    request[64..72].fill(0xff); // INET_DIAG_NOCOOKIE
    if unsafe { libc::send(fd, request.as_ptr().cast(), request.len(), 0) }
        != request.len() as isize
    {
        return Err(io::Error::last_os_error());
    }
    let mut reply = [0u8; 4096];
    let mut sender: libc::sockaddr_nl = unsafe { mem::zeroed() };
    let mut sender_size = size;
    let n = unsafe {
        libc::recvfrom(
            fd,
            reply.as_mut_ptr().cast(),
            reply.len(),
            libc::MSG_TRUNC,
            (&mut sender as *mut libc::sockaddr_nl).cast(),
            &mut sender_size,
        )
    };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    // inet_diag_msg: family/state, sockid, five u32 fields (last two: UID and inode).
    if sender_size != size
        || sender.nl_family != kernel.nl_family
        || sender.nl_pid != 0
        || sender.nl_groups != 0
        || n < 88
        || n as usize > reply.len()
        || u32::from_ne_bytes(reply[..4].try_into().unwrap()) != n as u32
        || reply[4..6] != request[4..6]
        || reply[8..12] != request[8..12]
        || reply[16] != request[16]
        || reply[17] != ESTABLISHED
        || reply[20..56] != request[24..60]
        || reply[84..88] == [0; 4]
    {
        return Err(invalid());
    }
    Ok(u32::from_ne_bytes(reply[80..84].try_into().unwrap()))
}

pub fn accepts(stream: &TcpStream) -> bool {
    if !host_namespaces() {
        return false;
    }
    let (Ok(local), Ok(remote)) = (stream.local_addr(), stream.peer_addr()) else {
        return false;
    };
    if peer_uid(local, remote).ok() != Some(0) {
        return false;
    }
    // Recheck this exact accepted socket after the table lookup. An old socket
    // whose four-tuple was recycled cannot return to ESTABLISHED.
    still_established(stream)
}

fn still_established(stream: &TcpStream) -> bool {
    let mut info: libc::tcp_info = unsafe { mem::zeroed() };
    let mut len = mem::size_of_val(&info) as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::IPPROTO_TCP,
            libc::TCP_INFO,
            (&mut info as *mut libc::tcp_info).cast(),
            &mut len,
        )
    };
    rc == 0 && len >= 1 && info.tcpi_state == ESTABLISHED
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_namespaces_accepts_fixed_and_dynamic_init_net_inodes() {
        // Linux 6.17, 6.18 LTS (cookie=3), 6.19+/7.0 (cookie=7): fixed NET_NS_INIT_INO (4026531833).
        for cookie in [None, Some(NetNsCookie::Known(1)), Some(NetNsCookie::Known(3)), Some(NetNsCookie::Known(7))] {
            assert!(
                is_host_namespaces(NamespaceProbe {
                    user_ino: USER_NS_INIT_INO,
                    pid_ino: PID_NS_INIT_INO,
                    net_ino: NET_NS_INIT_INO,
                    net_owner_user_ino: USER_NS_INIT_INO,
                    net_cookie: cookie,
                    init_net_sysctl_present: false,
                }),
                "fixed NET_NS_INIT_INO must be accepted regardless of cookie={cookie:?}"
            );
        }

        // Linux 5.14..6.16 (including Debian 13 kernel 6.12): dynamic init_net inode
        // starting at PROC_DYNAMIC_FIRST (4026531840) with SO_NETNS_COOKIE == 1.
        for dynamic_ino in [PROC_DYNAMIC_FIRST, 4026531992, u32::MAX as u64] {
            assert!(
                is_host_namespaces(NamespaceProbe {
                    user_ino: USER_NS_INIT_INO,
                    pid_ino: PID_NS_INIT_INO,
                    net_ino: dynamic_ino,
                    net_owner_user_ino: USER_NS_INIT_INO,
                    net_cookie: Some(NetNsCookie::Known(INIT_NET_COOKIE)),
                    init_net_sysctl_present: false,
                }),
                "dynamic init_net inode {dynamic_ino} with cookie=1 must be accepted"
            );
        }

        // Linux < 5.14 (e.g. Debian 11 kernel 5.10): dynamic init_net inode,
        // SO_NETNS_COOKIE returns ENOPROTOOPT, and /proc/sys/net/core/netdev_max_backlog exists.
        assert!(is_host_namespaces(NamespaceProbe {
            user_ino: USER_NS_INIT_INO,
            pid_ino: PID_NS_INIT_INO,
            net_ino: 4026531992,
            net_owner_user_ino: USER_NS_INIT_INO,
            net_cookie: Some(NetNsCookie::Unsupported),
            init_net_sysctl_present: true,
        }));
    }

    #[test]
    fn host_namespaces_rejects_containers_foreign_netns_and_invalid_inodes() {
        let host_612 = NamespaceProbe {
            user_ino: USER_NS_INIT_INO,
            pid_ino: PID_NS_INIT_INO,
            net_ino: PROC_DYNAMIC_FIRST,
            net_owner_user_ino: USER_NS_INIT_INO,
            net_cookie: Some(NetNsCookie::Known(INIT_NET_COOKIE)),
            init_net_sysctl_present: false,
        };
        let host_618 = NamespaceProbe {
            net_ino: NET_NS_INIT_INO,
            net_cookie: Some(NetNsCookie::Known(3)),
            ..host_612
        };
        let host_510 = NamespaceProbe {
            net_ino: 4026531992,
            net_cookie: Some(NetNsCookie::Unsupported),
            init_net_sysctl_present: true,
            ..host_612
        };

        // Non-initial user namespace (rootless container / unshare -Ur).
        for base in [host_612, host_618, host_510] {
            assert!(!is_host_namespaces(NamespaceProbe {
                user_ino: PROC_DYNAMIC_FIRST + 5,
                ..base
            }));
        }

        // Non-initial pid namespace (rootful Docker/Podman/LXC container).
        for base in [host_612, host_618, host_510] {
            assert!(!is_host_namespaces(NamespaceProbe {
                pid_ino: PROC_DYNAMIC_FIRST + 6,
                ..base
            }));
        }

        // Network namespace owned by a child user namespace.
        for base in [host_612, host_618, host_510] {
            assert!(!is_host_namespaces(NamespaceProbe {
                net_owner_user_ino: PROC_DYNAMIC_FIRST + 7,
                ..base
            }));
        }

        // Foreign netns (ip netns, PrivateNetwork=yes, rootful --pid=host container)
        // on Linux 5.14..6.16 (cookie >= 2), 6.17 (cookie >= 2), 6.18 (cookie > 3), 6.19+/7.0 (cookie > 8).
        for foreign_cookie in [0, 2, 3, 7, 9, 42] {
            assert!(
                !is_host_namespaces(NamespaceProbe {
                    net_ino: PROC_DYNAMIC_FIRST + 42,
                    net_cookie: Some(NetNsCookie::Known(foreign_cookie)),
                    init_net_sysctl_present: true, // ignored when cookie is Known
                    ..host_612
                }),
                "foreign netns with dynamic inode and cookie={foreign_cookie} must be rejected"
            );
        }

        // Dynamic netns when SO_NETNS_COOKIE failed unexpectedly (e.g. seccomp EPERM -> None).
        assert!(!is_host_namespaces(NamespaceProbe {
            net_ino: PROC_DYNAMIC_FIRST,
            net_cookie: None,
            init_net_sysctl_present: true,
            ..host_612
        }));

        // Foreign netns on Linux < 5.14: SO_NETNS_COOKIE is ENOPROTOOPT and
        // /proc/sys/net/core/netdev_max_backlog is absent outside init_net.
        assert!(!is_host_namespaces(NamespaceProbe {
            net_ino: PROC_DYNAMIC_FIRST + 42,
            net_cookie: Some(NetNsCookie::Unsupported),
            init_net_sysctl_present: false,
            ..host_510
        }));

        // Reserved non-net inodes below PROC_DYNAMIC_FIRST and out-of-range u64 values
        // must be rejected even with cookie == 1 or init_net_sysctl_present == true.
        for bad_ino in [
            0,
            1,
            4026531832, // MNT_NS_INIT_INO
            4026531834, // TIME_NS_INIT_INO
            PID_NS_INIT_INO,
            USER_NS_INIT_INO,
            PROC_DYNAMIC_FIRST - 1, // IPC_NS_INIT_INO
            u32::MAX as u64 + 1,
        ] {
            assert!(
                !is_host_namespaces(NamespaceProbe {
                    net_ino: bad_ino,
                    ..host_612
                }),
                "unexpected net inode {bad_ino} must be rejected"
            );
            assert!(
                !is_host_namespaces(NamespaceProbe {
                    net_ino: bad_ino,
                    ..host_510
                }),
                "unexpected net inode {bad_ino} must be rejected on pre-5.14 path"
            );
        }
    }

    #[test]
    fn live_namespace_probe_matches_running_kernel() {
        let (_, user_ino) = open_ns("/proc/thread-self/ns/user", libc::CLONE_NEWUSER)
            .expect("own user namespace must be readable via nsfs");
        let (_, pid_ino) = open_ns("/proc/thread-self/ns/pid", libc::CLONE_NEWPID)
            .expect("own pid namespace must be readable via nsfs");
        let (net_file, net_ino) = open_ns("/proc/thread-self/ns/net", libc::CLONE_NEWNET)
            .expect("own net namespace must be readable via nsfs");
        let cookie = net_ns_cookie()
            .expect("SO_NETNS_COOKIE must return Known or Unsupported (ENOPROTOOPT)");
        // Regular non-nsfs file and wrong namespace type must fail open_ns.
        assert!(open_ns("/dev/null", libc::CLONE_NEWNET).is_none());
        assert!(open_ns("/proc/thread-self/ns/net", libc::CLONE_NEWPID).is_none());

        if user_ino == USER_NS_INIT_INO && pid_ino == PID_NS_INIT_INO {
            let owner_ino = ns_owner_user_ino(&net_file)
                .expect("NS_GET_USERNS on own net namespace must succeed in init_user_ns");
            if owner_ino == USER_NS_INIT_INO && net_ino == NET_NS_INIT_INO {
                // On Linux 6.17, 6.18 LTS, 6.19+, 7.0+: host init_net MUST always be accepted.
                assert!(host_namespaces());
                assert!(has_init_net_sysctl());
            } else if owner_ino == USER_NS_INIT_INO {
                let expected = match cookie {
                    NetNsCookie::Known(c) => c == INIT_NET_COOKIE,
                    NetNsCookie::Unsupported => has_init_net_sysctl(),
                };
                assert_eq!(host_namespaces(), expected);
            } else {
                assert!(!host_namespaces());
            }
        } else {
            assert!(!host_namespaces());
        }
    }

    #[tokio::test]
    async fn kernel_reports_live_peer_uid_and_rejects_torn_down_connections() {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        for _ in 0..64 {
            let client = TcpStream::connect(listener.local_addr().unwrap())
                .await
                .unwrap();
            let (accepted, _) = listener.accept().await.unwrap();
            let uid = unsafe { libc::geteuid() };
            assert_eq!(
                peer_uid(
                    accepted.local_addr().unwrap(),
                    accepted.peer_addr().unwrap()
                )
                .unwrap(),
                uid
            );
            assert_eq!(accepts(&accepted), host_namespaces() && uid == 0);
            drop(client);
            accepted.readable().await.unwrap();
            assert!(!accepts(&accepted));
        }
    }

    #[tokio::test]
    async fn reused_tuple_does_not_reauthenticate_the_old_socket() {
        use tokio::net::TcpSocket;
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let target = listener.local_addr().unwrap();
        let mut source = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let mut stale = None;
        for _ in 0..64 {
            // Under load the kernel may not yet have released the previous tuple
            // after the reset. Retry only that transient connect failure, always
            // binding the same endpoint and retaining the previous descriptor.
            let client = tokio::time::timeout(std::time::Duration::from_secs(3), async {
                loop {
                    let socket = TcpSocket::new_v4()?;
                    socket.set_reuseaddr(true)?;
                    // SO_LINGER with zero timeout sends an immediate RST on drop so the
                    // exact source port tuple can be rebound in this test without TIME_WAIT.
                    {
                        use std::os::fd::AsRawFd;
                        let linger = libc::linger { l_onoff: 1, l_linger: 0 };
                        let rc = unsafe {
                            libc::setsockopt(
                                socket.as_raw_fd(),
                                libc::SOL_SOCKET,
                                libc::SO_LINGER,
                                &linger as *const libc::linger as *const libc::c_void,
                                std::mem::size_of::<libc::linger>() as libc::socklen_t,
                            )
                        };
                        if rc != 0 {
                            return Err(io::Error::last_os_error());
                        }
                    }
                    socket.bind(source)?;
                    match socket.connect(target).await {
                        Err(e) if e.kind() == io::ErrorKind::AddrNotAvailable => {
                            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                        }
                        result => return result,
                    }
                }
            })
            .await
            .expect("the exact tuple becomes reusable")
            .unwrap();
            source = client.local_addr().unwrap();
            let (current, _) = listener.accept().await.unwrap();
            assert_eq!(peer_uid(target, source).unwrap(), unsafe {
                libc::geteuid()
            });
            assert!(still_established(&current));
            if let Some(old) = stale.take() {
                assert_eq!(current.peer_addr().unwrap(), source);
                assert!(!still_established(&old));
                assert!(!accepts(&old));
            }
            drop(client);
            current.readable().await.unwrap();
            stale = Some(current);
        }
    }
}

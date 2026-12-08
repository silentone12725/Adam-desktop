//! `peercred.go`: who owns the other end of a loopback connection.
//!
//! The API is unauthenticated and sits on a fixed loopback port, and loopback is shared by every user on the machine: without
//! a check, any local account could drive playback, export files as the owner, or clear the DRM session. Browser origin checks
//! (see the guard) only stop other web pages.
//!
//! On Linux the kernel tells us who owns the client end of a loopback connection: the uid column of the socket's entry in
//! `/proc/net/tcp{,6}`. [`PeerListener`] refuses connections from any uid other than the server's own (or root, who could do
//! anything anyway). Where `/proc` can't be read the check is switched off with a warning rather than bricking the app;
//! `ADAM_ALLOW_OTHER_USERS=1` switches it off deliberately.

use std::io::{self, BufRead, BufReader};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Mutex;

/// Where the socket table lives (a parameter so tests can point it elsewhere).
pub fn proc_net_paths() -> Vec<PathBuf> {
    vec!["/proc/net/tcp".into(), "/proc/net/tcp6".into()]
}

/// `procAddr`: an address as `/proc/net/tcp` prints it: each 32-bit word of the address as hex in host byte order
/// (little-endian on the machines that matter), then `:` and the port in hex.
pub fn proc_addr(a: &SocketAddr) -> String {
    let mut s = String::new();
    match a.ip() {
        IpAddr::V4(ip) => {
            let o = ip.octets();
            s += &format!("{:02X}{:02X}{:02X}{:02X}", o[3], o[2], o[1], o[0]);
        }
        IpAddr::V6(ip) => {
            if let Some(v4) = ip.to_ipv4_mapped() {
                // Go's To4 sees a mapped address as IPv4.
                let o = v4.octets();
                s += &format!("{:02X}{:02X}{:02X}{:02X}", o[3], o[2], o[1], o[0]);
            } else {
                let o = ip.octets();
                for i in (0..16).step_by(4) {
                    s += &format!("{:02X}{:02X}{:02X}{:02X}", o[i + 3], o[i + 2], o[i + 1], o[i]);
                }
            }
        }
    }
    s + &format!(":{:04X}", a.port())
}

/// One scan at a time keeps a burst of connections from re-reading the table in parallel.
static PROC_NET: Mutex<()> = Mutex::new(());

/// `scanProcNet`: the uid of the entry whose local and remote columns are these, if there is one.
pub fn scan_proc_net(path: &std::path::Path, local: &str, remote: &str) -> io::Result<Option<u32>> {
    let _g = PROC_NET.lock().unwrap_or_else(|e| e.into_inner());
    let f = std::fs::File::open(path)?;
    // sl local rem st tx:rx tr:tm retrnsmt uid timeout inode ...
    for line in BufReader::new(f).lines().skip(1) {
        let line = line?;
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 8 || fields[1] != local || fields[2] != remote {
            continue;
        }
        return fields[7]
            .parse::<u32>()
            .map(Some)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e));
    }
    Ok(None)
}

/// `peerUID`: the uid of the process on the other end of a loopback TCP connection, given the server's accepted socket.
pub fn peer_uid(conn: &TcpStream, paths: &[PathBuf]) -> Result<u32, String> {
    match (conn.peer_addr(), conn.local_addr()) {
        (Ok(c), Ok(s)) => peer_uid_for(c, s, paths),
        _ => Err("not a TCP connection".into()),
    }
}

/// [`peer_uid`] from the two addresses of the connection.
pub fn peer_uid_for(client: SocketAddr, server: SocketAddr, paths: &[PathBuf]) -> Result<u32, String> {
    // The client socket's own entry has *its* local address on the left: our remote one.
    let (want_local, want_remote) = (proc_addr(&client), proc_addr(&server));
    let mut first_err: Option<String> = None;
    for p in paths {
        match scan_proc_net(p, &want_local, &want_remote) {
            Err(e) => {
                first_err.get_or_insert(e.to_string());
            }
            Ok(Some(uid)) => return Ok(uid),
            Ok(None) => {}
        }
    }
    Err(first_err.unwrap_or_else(|| format!("no socket entry for {client} -> {server}")))
}

type Lookup = Box<dyn Fn(&TcpStream) -> Result<u32, String> + Send + Sync>;
type Allow = Box<dyn Fn(u32) -> bool + Send + Sync>;

/// `peerUIDListener`: a listener that drops connections from other users.
pub struct PeerListener {
    pub listener: TcpListener,
    lookup: Lookup,
    allow: Allow,
}

impl PeerListener {
    pub fn new(listener: TcpListener, lookup: Lookup, allow: Allow) -> PeerListener {
        PeerListener {
            listener,
            lookup,
            allow,
        }
    }

    /// `Accept`: the next connection from an allowed user; the others are closed and logged.
    pub fn accept(&self) -> io::Result<(TcpStream, SocketAddr)> {
        loop {
            let (c, addr) = self.listener.accept()?;
            match (self.lookup)(&c) {
                Ok(uid) if (self.allow)(uid) => return Ok((c, addr)),
                Ok(uid) => eprintln!("WARN refusing connection from another user uid={uid}"),
                Err(e) => eprintln!("WARN refusing connection: could not identify the client user err={e}"),
            }
            drop(c);
        }
    }
}

/// `guardListener`: applies the per-user check when it can be enforced. `None` means the check is off (and says why).
pub fn guard_listener(listener: TcpListener, allow_other_users: bool) -> (Option<PeerListener>, TcpListener) {
    // The check needs the socket table; where there is none it is off, with a warning.
    let paths = proc_net_paths();
    if allow_other_users {
        eprintln!("WARN ADAM_ALLOW_OTHER_USERS=1: any local user can use the engine API");
        return (None, listener);
    }
    if !paths[0].exists() {
        eprintln!("WARN cannot identify local clients (no /proc/net/tcp); the engine API is open to every local user");
        return (None, listener);
    }
    let euid = geteuid();
    let l = listener.try_clone().expect("a listener clones");
    (
        Some(PeerListener::new(
            l,
            Box::new(move |c| peer_uid(c, &paths)),
            Box::new(move |uid| uid == euid || uid == 0),
        )),
        listener,
    )
}

/// The server's own user.
/// Decides for one accepted connection (client address, server address) whether it may be served: `Ok(true)` for the engine's
/// own user, `Ok(false)` for another one, `Err` when the user could not be identified.
pub type PeerCheck = std::sync::Arc<dyn Fn(SocketAddr, SocketAddr) -> Result<bool, String> + Send + Sync>;

/// The per-user check of this platform, or `None` when it is off (`ADAM_ALLOW_OTHER_USERS=1`) or the platform has no table to
/// read.
#[cfg(not(windows))]
pub fn platform_checker(check_peers: bool) -> Option<PeerCheck> {
    let paths = proc_net_paths();
    if !check_peers || !paths[0].exists() {
        return None;
    }
    let euid = effective_uid();
    Some(std::sync::Arc::new(move |client, server| {
        peer_uid_for(client, server, &paths).map(|u| u == euid || u == 0)
    }))
}

/// The owner-SID check over `GetExtendedTcpTable`. When the engine's own user cannot be determined the API is left open to
/// every local user, with a warning, as the Go engine does.
#[cfg(windows)]
pub fn platform_checker(check_peers: bool) -> Option<PeerCheck> {
    if !check_peers {
        return None;
    }
    match bad_apple_drm_sys::winpeer::current_user_sid() {
        Ok(me) => Some(std::sync::Arc::new(move |client, server| {
            bad_apple_drm_sys::winpeer::same_user(&me, client, server)
        })),
        Err(e) => {
            eprintln!("WARN cannot determine the engine's user; the engine API is open to every local user err={e}");
            None
        }
    }
}

pub fn effective_uid() -> u32 {
    geteuid()
}

#[cfg(unix)]
fn geteuid() -> u32 {
    rustix::process::geteuid().as_raw()
}

#[cfg(not(unix))]
fn geteuid() -> u32 {
    0
}

#[cfg(test)]
mod tests {
    use std::net::TcpStream;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use super::*;

    fn pair() -> (TcpStream, TcpStream, TcpListener) {
        let ln = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(ln.local_addr().unwrap()).unwrap();
        let (server, _) = ln.accept().unwrap();
        (client, server, ln)
    }

    /// The kernel's socket table must tell us the uid of the client on a real loopback connection: this exercises the
    /// `/proc/net/tcp` address formatting end to end.
    #[test]
    fn the_peer_uid_is_found_on_a_loopback_connection() {
        if !proc_net_paths()[0].exists() {
            return; // no /proc/net/tcp
        }
        let (_client, server, _ln) = pair();
        let uid = peer_uid(&server, &proc_net_paths()).expect("peer_uid");
        assert_eq!(uid, geteuid());
    }

    #[test]
    fn the_listener_admits_its_own_user_and_drops_others() {
        if !proc_net_paths()[0].exists() {
            return;
        }
        let run = |allow: Allow| -> bool {
            let raw = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = raw.local_addr().unwrap();
            let paths = proc_net_paths();
            let l = PeerListener::new(raw, Box::new(move |c| peer_uid(c, &paths)), allow);
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                if l.accept().is_ok() {
                    let _ = tx.send(());
                }
            });
            let _c = TcpStream::connect(addr).unwrap();
            rx.recv_timeout(Duration::from_millis(300)).is_ok()
        };
        let me = geteuid();
        assert!(
            run(Box::new(move |uid| uid == me)),
            "a connection from the server's own user was refused"
        );
        assert!(
            !run(Box::new(|_| false)),
            "a connection from a user that is not allowed was admitted"
        );
    }

    #[test]
    fn a_refused_connection_is_closed() {
        let raw = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = raw.local_addr().unwrap();
        let l = PeerListener::new(raw, Box::new(|_| Ok(4242)), Box::new(|_| false));
        std::thread::spawn(move || {
            let _ = l.accept();
        });
        let mut c = TcpStream::connect(addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut b = [0u8; 1];
        match io::Read::read(&mut c, &mut b) {
            Ok(0) => {}
            Ok(_) => panic!("read returned data from a refused connection"),
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                panic!("a refused connection was left open")
            }
            Err(_) => {} // a reset closes it just as well
        }
    }

    #[test]
    fn proc_addresses_are_formatted_like_the_kernel() {
        let a: SocketAddr = "127.0.0.1:20025".parse().unwrap();
        assert_eq!(proc_addr(&a), "0100007F:4E39");
        let a: SocketAddr = "[::1]:80".parse().unwrap();
        assert_eq!(proc_addr(&a), "00000000000000000000000001000000:0050");
    }

    #[test]
    fn a_table_row_is_matched_by_its_addresses() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("tcp");
        std::fs::write(
            &p,
            "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:C350 0100007F:4E39 01 00000000:00000000 00:00000000 00000000  1234        0 99 1 0000000000000000\n",
        )
        .unwrap();
        assert_eq!(scan_proc_net(&p, "0100007F:C350", "0100007F:4E39").unwrap(), Some(1234));
        assert_eq!(scan_proc_net(&p, "0100007F:C351", "0100007F:4E39").unwrap(), None);
        assert!(scan_proc_net(&d.path().join("missing"), "a", "b").is_err());
    }
}

//! The Windows peer check (`peercred_windows.go`): the TCP table (`GetExtendedTcpTable`) maps a loopback connection to the
//! pid that owns it, and that pid's process token gives its user SID. Connections from any other user are refused, as the
//! `/proc/net/tcp` uid check does on Linux.

use std::io;
use std::net::{IpAddr, SocketAddr};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER, HANDLE, LocalFree};
use windows_sys::Win32::NetworkManagement::IpHelper::GetExtendedTcpTable;
use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
use windows_sys::Win32::Security::{
    EqualSid, GetLengthSid, GetTokenInformation, OWNER_SECURITY_INFORMATION, TOKEN_QUERY, TokenUser,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};

const AF_INET: u32 = 2;
/// `MIB_TCPTABLE_OWNER_PID`, connections only.
const TCP_TABLE_OWNER_PID_CONNECTED: i32 = 4;

/// A user SID, copied out of the token that held it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Sid(Vec<u8>);

impl Sid {
    fn equal(&self, other: &Sid) -> bool {
        // SAFETY: both buffers hold a complete SID copied by `token_sid`.
        unsafe { EqualSid(self.0.as_ptr() as *mut _, other.0.as_ptr() as *mut _) != 0 }
    }
}

/// The user SID of an open token, or `None` when it cannot be read.
fn token_sid(tok: HANDLE) -> Option<Sid> {
    let mut need = 0u32;
    // SAFETY: a sizing call with a null buffer; `need` receives the length.
    unsafe { GetTokenInformation(tok, TokenUser, std::ptr::null_mut(), 0, &mut need) };
    if need == 0 {
        return None;
    }
    let mut buf = vec![0u8; need as usize];
    // SAFETY: `buf` is `need` bytes, as the sizing call asked.
    let ok = unsafe { GetTokenInformation(tok, TokenUser, buf.as_mut_ptr().cast(), need, &mut need) };
    if ok == 0 {
        return None;
    }
    // TOKEN_USER starts with the SID_AND_ATTRIBUTES, whose first field is the pointer to the SID (inside `buf`).
    let sid_ptr = usize::from_ne_bytes(buf[..std::mem::size_of::<usize>()].try_into().ok()?) as *mut core::ffi::c_void;
    // SAFETY: the pointer came from the kernel and points into `buf`, which is alive.
    let len = unsafe { GetLengthSid(sid_ptr) } as usize;
    // SAFETY: `len` bytes of a valid SID follow the pointer.
    let bytes = unsafe { std::slice::from_raw_parts(sid_ptr as *const u8, len) }.to_vec();
    Some(Sid(bytes))
}

/// The engine's own user SID.
pub fn current_user_sid() -> io::Result<Sid> {
    let mut tok: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo handle of this process, and an out pointer for the token.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let sid = token_sid(tok);
    // SAFETY: `tok` was opened above.
    unsafe { CloseHandle(tok) };
    sid.ok_or_else(|| io::Error::other("the process token has no readable user"))
}

/// The user SID of a process, or `None` when its token cannot be read (Chromium's sandboxed helpers deny `TOKEN_QUERY` even to
/// the same user).
fn process_user_sid(pid: u32) -> Option<Sid> {
    // SAFETY: plain handle calls, each handle closed on every path.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut tok: HANDLE = std::ptr::null_mut();
        let sid = if OpenProcessToken(h, TOKEN_QUERY, &mut tok) != 0 {
            let s = token_sid(tok);
            CloseHandle(tok);
            s
        } else {
            None
        };
        CloseHandle(h);
        sid
    }
}

/// `ownerPid`: the pid owning the client end (local = client, remote = server) of a loopback IPv4 connection.
pub fn owner_pid(client: SocketAddr, server: SocketAddr) -> Result<u32, String> {
    let (IpAddr::V4(c), IpAddr::V4(s)) = (client.ip(), server.ip()) else {
        return Err("not an IPv4 TCP connection".into());
    };
    // Addresses in the table are network-order u32s as little-endian reads see them; ports hold a network-order value in the
    // low 16 bits.
    let (want_l, want_r) = (u32::from_le_bytes(c.octets()), u32::from_le_bytes(s.octets()));
    let swap = |p: u16| p.swap_bytes();
    let mut size = 0u32;
    for _ in 0..3 {
        let mut buf = vec![0u8; size as usize];
        let p = if size > 0 {
            buf.as_mut_ptr().cast()
        } else {
            std::ptr::null_mut()
        };
        // SAFETY: `p` is null with size 0, or a buffer of `size` bytes.
        let r = unsafe { GetExtendedTcpTable(p, &mut size, 0, AF_INET, TCP_TABLE_OWNER_PID_CONNECTED, 0) };
        if r == ERROR_INSUFFICIENT_BUFFER {
            size += 4096; // the table can grow between the sizing call and the real one
            continue;
        }
        if r != 0 {
            return Err(format!("GetExtendedTcpTable: error {r}"));
        }
        let word = |i: usize| u32::from_le_bytes(buf[i * 4..i * 4 + 4].try_into().expect("four bytes"));
        let n = word(0) as usize;
        for row in 0..n {
            let base = 1 + row * 6; // state, localAddr, localPort, remoteAddr, remotePort, owningPid
            if base + 6 > buf.len() / 4 {
                break;
            }
            if word(base + 1) == want_l
                && word(base + 3) == want_r
                && swap(word(base + 2) as u16) == client.port()
                && swap(word(base + 4) as u16) == server.port()
            {
                return Ok(word(base + 5));
            }
        }
        return Err(format!("no TCP table entry for {client} -> {server}"));
    }
    Err("TCP table kept growing".into())
}

/// The owner SID of a process object, for a process whose token cannot be opened. A process is owned by the user who started
/// it (or by Administrators when it is elevated), so this tells another user's process from ours without the token.
fn process_owner_sid(pid: u32) -> Option<Sid> {
    const READ_CONTROL: u32 = 0x0002_0000;
    // SAFETY: an open of a process by pid; the handle is closed below.
    let h = unsafe { OpenProcess(READ_CONTROL, 0, pid) };
    if h.is_null() {
        return None;
    }
    let mut owner: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut sd: *mut core::ffi::c_void = std::ptr::null_mut();
    // SAFETY: out pointers for the owner SID (inside the descriptor) and the descriptor, which `LocalFree` releases.
    let rc = unsafe {
        GetSecurityInfo(
            h,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut sd,
        )
    };
    // SAFETY: `h` is the handle opened above.
    unsafe { CloseHandle(h) };
    if rc != 0 || owner.is_null() {
        return None;
    }
    // SAFETY: `owner` points at a valid SID inside the descriptor, which is alive until the `LocalFree` below.
    let len = unsafe { GetLengthSid(owner) } as usize;
    // SAFETY: `len` bytes of a valid SID follow the pointer.
    let bytes = unsafe { std::slice::from_raw_parts(owner as *const u8, len) }.to_vec();
    // SAFETY: the descriptor came from `GetSecurityInfo` and is freed exactly once.
    unsafe { LocalFree(sd) };
    Some(Sid(bytes))
}

/// Whether the process on the other end of the loopback connection runs as the same user as the engine. A readable token gives
/// the exact user; failing that, the owner of the process object does. When neither can be read the connection is refused: a
/// comparison of logon sessions would let another user's process in the same session (`runas`) through.
pub fn same_user(self_sid: &Sid, client: SocketAddr, server: SocketAddr) -> Result<bool, String> {
    let pid = owner_pid(client, server)?;
    if let Some(sid) = process_user_sid(pid) {
        return Ok(sid.equal(self_sid));
    }
    if !peer_is_the_app(parent_image_path(), pid) {
        return Ok(false);
    }
    // The owner is the user, except that an administrator's processes are owned by the Administrators group: so the peer is
    // compared with this process's own owner, which is the same for the same user either way.
    let ours = current_pid();
    Ok(match (process_owner_sid(pid), process_owner_sid(ours)) {
        (Some(peer), Some(own)) => peer.equal(&own),
        _ => false,
    })
}

fn current_pid() -> u32 {
    std::process::id()
}

/// The full executable path of a process, or `None` when it cannot be read.
fn process_image_path(pid: u32) -> Option<String> {
    // SAFETY: an open of a process by pid; the handle is closed on every path.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 32768];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n);
        CloseHandle(h);
        (ok != 0).then(|| String::from_utf16_lossy(&buf[..n as usize]))
    }
}

/// The pid of the process that started this one (`os.Getppid`): the process snapshot's parent field.
fn parent_pid() -> Option<u32> {
    // SAFETY: a snapshot handle closed below; the entry struct is sized as the API requires.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return None;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let me = current_pid();
        let mut found = None;
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            if e.th32ProcessID == me {
                found = Some(e.th32ParentProcessID);
                break;
            }
            ok = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
        found
    }
}

/// The executable file of the process that started the engine (Electron), or `None` when it cannot be read. Read once.
fn parent_image_path() -> Option<&'static str> {
    static PARENT: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    PARENT
        .get_or_init(|| parent_pid().and_then(process_image_path))
        .as_deref()
}

/// Whether a peer whose token cannot be read may be admitted by its owner alone. The restricted helpers we mean to admit are
/// Bad Apple's own Electron binary, the very executable that started this engine, so when that is known the peer must be it. When
/// it is not known the owner decides, as before.
fn peer_is_the_app(want: Option<&str>, pid: u32) -> bool {
    match want {
        None => true,
        Some(want) => process_image_path(pid).is_some_and(|got| got.eq_ignore_ascii_case(want)),
    }
}

#[cfg(test)]
mod tests {
    /// A process's owner SID, read without opening its token, is the user who started it, or the Administrators group when
    /// that user is an administrator. Either way a child process of ours has the same owner as we do.
    #[test]
    fn a_child_process_has_the_same_owner_as_we_do() {
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "ping -n 4 127.0.0.1 >nul"])
            .spawn()
            .expect("spawn");
        let mine = process_owner_sid(std::process::id()).expect("our owner");
        let theirs = process_owner_sid(child.id()).expect("the child's owner");
        let _ = child.kill();
        let _ = child.wait();
        assert!(mine.equal(&theirs));
    }

    use super::*;
    use std::io::Read;
    use std::net::{TcpListener, TcpStream};

    /// A client running as this very user is accepted, and the owner of its end of the connection is this process.
    #[test]
    fn a_peer_running_as_the_same_user_is_accepted() {
        let l = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = l.local_addr().expect("addr");
        let c = TcpStream::connect(addr).expect("connect");
        let (mut s, _) = l.accept().expect("accept");
        let client = c.local_addr().expect("client");
        let me = current_user_sid().expect("our SID");
        assert_eq!(owner_pid(client, addr), Ok(std::process::id()));
        assert_eq!(same_user(&me, client, addr), Ok(true));
        drop(c);
        let _ = s.read(&mut [0u8; 1]);
    }

    /// The check admits only the app that started the engine once that app is known, and anything when it is not known.
    #[test]
    fn an_unreadable_token_is_admitted_only_for_the_app_that_started_the_engine() {
        let me = std::process::id();
        let mine = process_image_path(me).expect("our image");
        assert!(peer_is_the_app(Some(&mine), me));
        assert!(
            peer_is_the_app(Some(&mine.to_uppercase()), me),
            "paths compare case-insensitively"
        );
        assert!(!peer_is_the_app(Some(r"C:\\elsewhere\\other.exe"), me));
        assert!(peer_is_the_app(None, me));
        // a process that cannot be opened is not the app
        assert!(!peer_is_the_app(Some(&mine), u32::MAX - 1));
        assert!(parent_pid().is_some());
    }

    #[test]
    fn a_connection_that_is_not_in_the_table_is_an_error() {
        let me = current_user_sid().expect("our SID");
        let a: SocketAddr = "127.0.0.1:1".parse().expect("addr");
        let b: SocketAddr = "127.0.0.1:2".parse().expect("addr");
        assert!(same_user(&me, a, b).is_err());
        assert!(same_user(&me, "[::1]:1".parse().expect("addr"), b).is_err());
    }
}

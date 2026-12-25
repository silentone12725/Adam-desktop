//! Process figures for `GET /api/v1/debug/runtime` on Windows: the thread count, the working set and the private bytes.

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId};

/// Threads, working-set bytes and pagefile (private) bytes of this process; zeros where a call fails.
pub fn process_stats() -> (u64, u64, u64) {
    let mut threads = 0u64;
    // SAFETY: a snapshot handle closed on every path, and a correctly sized, initialised THREADENTRY32.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if !snap.is_null() && snap as isize != -1 {
            let pid = GetCurrentProcessId();
            let mut e: THREADENTRY32 = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
            let mut ok = Thread32First(snap, &mut e) != 0;
            while ok {
                if e.th32OwnerProcessID == pid {
                    threads += 1;
                }
                ok = Thread32Next(snap, &mut e) != 0;
            }
            CloseHandle(snap);
        }
    }
    let mut c: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: `c` is initialised with its own size, for the pseudo handle of this process.
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) } != 0;
    if ok {
        (threads, c.WorkingSetSize as u64, c.PagefileUsage as u64)
    } else {
        (threads, 0, 0)
    }
}

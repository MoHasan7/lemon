//! 0.4.13: memory numbers that match Task Manager.
//!
//! His 0.4.12 screenshots (same moment, 4:26): Lemon's card said 1.35 GB,
//! the AI Studio tab 784 MB and "shared" 601 MB; Task Manager's "Memory"
//! column for the "Lemon browser (10)" group summed to 1,139.5 MB with the
//! AI Studio renderer at 763.8 MB and "Lemon browser" (lemon.exe) at only
//! 22.8 MB. Lemon read PrivateUsage (private bytes = commit charge) per
//! process. Task Manager's default Memory column is the *active private
//! working set*: the private pages that are in RAM right now. Commit also
//! counts pages that are reserved for the process but sit in the page file
//! or were never touched: lemon.exe's 128 MB emergency reserve (committed,
//! never touched) alone made ~130 MB of the difference, the GPU process and
//! the browser process the rest.
//!
//! One NtQuerySystemInformation(SystemProcessInformation) call returns, for
//! every process, the same counters Task Manager reads: WorkingSetPrivateSize
//! (its Memory column), PagefileUsage (commit, its "Commit size" column in
//! Details), CPU times, the parent pid and the image name. Lemon's group is
//! lemon.exe plus every descendant that is lemon.exe or msedgewebview2.exe
//! (IDM or other programs Lemon starts are their own apps in Task Manager).

#[derive(Clone, Debug, Default)]
pub struct P {
    pub pid: u32,
    pub ppid: u32,
    /// Task Manager's "Memory" column (bytes)
    pub ws_private: u64,
    /// private bytes / commit charge (bytes)
    pub commit: u64,
    /// user + kernel time, 100 ns units
    pub cpu: u64,
    pub name: String,
}

pub const MB: f64 = 1_048_576.0;

/// Every process on the machine (empty when not measurable).
#[cfg(windows)]
pub fn snapshot() -> Vec<P> {
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQuerySystemInformation(class: u32, buf: *mut core::ffi::c_void, len: u32, ret: *mut u32) -> i32;
    }
    const SYSTEM_PROCESS_INFORMATION: u32 = 5;
    const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;
    let mut cap: usize = 512 * 1024;
    for _ in 0..6 {
        // u64 storage keeps the buffer 8-byte aligned
        let mut buf: Vec<u64> = vec![0; cap / 8];
        let mut need = 0u32;
        let st = unsafe { NtQuerySystemInformation(SYSTEM_PROCESS_INFORMATION, buf.as_mut_ptr() as *mut _, (buf.len() * 8) as u32, &mut need) };
        if st == STATUS_INFO_LENGTH_MISMATCH {
            cap = (need as usize).max(cap * 2) + 64 * 1024;
            continue;
        }
        if st < 0 {
            return vec![];
        }
        let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, buf.len() * 8) };
        return parse(bytes);
    }
    vec![]
}

#[cfg(not(windows))]
pub fn snapshot() -> Vec<P> {
    vec![]
}

/// Walk SYSTEM_PROCESS_INFORMATION records (x64 layout).
#[cfg(windows)]
fn parse(b: &[u8]) -> Vec<P> {
    let rd32 = |o: usize| -> u32 { b.get(o..o + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap())).unwrap_or(0) };
    let rd64 = |o: usize| -> u64 { b.get(o..o + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap())).unwrap_or(0) };
    let mut out = vec![];
    let mut off = 0usize;
    loop {
        if off + 0xD0 > b.len() {
            break;
        }
        let next = rd32(off) as usize;
        let name_len = (rd32(off + 0x38) & 0xFFFF) as usize;
        let name_ptr = rd64(off + 0x40) as usize;
        let name = if name_len > 0 && name_ptr != 0 {
            // the name lives inside the same buffer
            let base = b.as_ptr() as usize;
            if name_ptr >= base && name_ptr + name_len <= base + b.len() {
                let s = &b[name_ptr - base..name_ptr - base + name_len];
                let u: Vec<u16> = s.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                String::from_utf16_lossy(&u)
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        out.push(P {
            pid: rd64(off + 0x50) as u32,
            ppid: rd64(off + 0x58) as u32,
            ws_private: rd64(off + 0x08),
            commit: rd64(off + 0xB8),
            cpu: rd64(off + 0x28).wrapping_add(rd64(off + 0x30)),
            name,
        });
        if next == 0 {
            break;
        }
        off += next;
    }
    out
}

/// lemon.exe (`root`) and the engine processes under it, as Task Manager
/// groups them. `extra` adds pids the engine reported (normally already in
/// the tree).
pub fn group(all: &[P], root: u32, extra: &[u32]) -> Vec<P> {
    let ours = |n: &str| {
        let n = n.to_ascii_lowercase();
        n == "lemon.exe" || n == "msedgewebview2.exe"
    };
    let mut keep: Vec<u32> = vec![root];
    for _ in 0..6 {
        let before = keep.len();
        for p in all {
            if keep.contains(&p.ppid) && !keep.contains(&p.pid) && p.pid != 0 && ours(&p.name) {
                keep.push(p.pid);
            }
        }
        if keep.len() == before {
            break;
        }
    }
    for e in extra {
        if !keep.contains(e) {
            keep.push(*e);
        }
    }
    all.iter().filter(|p| keep.contains(&p.pid)).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(pid: u32, ppid: u32, name: &str, mb: u64) -> P {
        P { pid, ppid, ws_private: mb << 20, commit: mb << 20, cpu: 0, name: name.into() }
    }
    #[test]
    fn pmem_group_like_task_manager() {
        let all = vec![
            p(4, 0, "System", 1),
            p(100, 4, "lemon.exe", 22),
            p(200, 100, "msedgewebview2.exe", 46),
            p(201, 200, "msedgewebview2.exe", 763),
            p(202, 200, "msedgewebview2.exe", 154),
            p(300, 100, "IDMan.exe", 50),
            p(400, 4, "msedgewebview2.exe", 99), // another app's WebView2
        ];
        let g = group(&all, 100, &[]);
        let pids: Vec<u32> = g.iter().map(|p| p.pid).collect();
        assert_eq!(pids, vec![100, 200, 201, 202]);
        let sum: u64 = g.iter().map(|p| p.ws_private >> 20).sum();
        assert_eq!(sum, 22 + 46 + 763 + 154);
    }
    #[cfg(windows)]
    #[test]
    fn pmem_snapshot_sees_this_process() {
        let all = snapshot();
        let me = std::process::id();
        let mine = all.iter().find(|p| p.pid == me).expect("own process in the snapshot");
        assert!(mine.ws_private > 0 && mine.commit > 0);
    }
}

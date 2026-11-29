//! Helpers shared by this chapter's examples.

/// List this process's open file descriptors (via /dev/fd on macOS, /proc/self/fd on Linux).
pub fn open_fds() -> Vec<i32> {
    let dir = if cfg!(target_os = "linux") { "/proc/self/fd" } else { "/dev/fd" };
    let mut fds: Vec<i32> = std::fs::read_dir(dir)
        .expect("list fds")
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
        .collect();
    fds.sort_unstable();
    // read_dir itself holds one descriptor open while listing; drop the highest
    // number it could be by re-checking which are still valid.
    // SAFETY: F_GETFD only queries the descriptor table; an invalid fd returns -1.
    fds.retain(|&fd| unsafe { libc::fcntl(fd, libc::F_GETFD) } != -1);
    fds
}

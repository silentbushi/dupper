use std::path::{Component, Path, Prefix};

/// More concurrent reads than this saturate SMB and make it slower, not faster.
const NETWORK_THREADS: usize = 6;
/// Video analysis does many small seeks and waits on latency rather than bandwidth,
/// so it tolerates more concurrency over the network.
const NETWORK_VIDEO_THREADS: usize = 12;

/// Threads for video analysis (one FFmpeg process each).
pub fn default_video_threads(path: &Path) -> usize {
    if is_network_path(path) {
        NETWORK_VIDEO_THREADS
    } else {
        std::thread::available_parallelism().map_or(4, |n| n.get().min(16))
    }
}

/// Hashing threads suited to where `path` lives: few for a network share, one per
/// core for local disks.
pub fn default_io_threads(path: &Path) -> usize {
    if is_network_path(path) {
        NETWORK_THREADS
    } else {
        std::thread::available_parallelism().map_or(4, |n| n.get())
    }
}

/// Lowers the calling thread's priority, so long analyses give way to whatever the
/// user is doing (a game included) instead of competing with it for the CPU.
pub fn background_thread() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        // SAFETY: the pseudo-handle of the current thread is always valid.
        unsafe {
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        }
    }
}

/// Whether `path` lives on a network share: a UNC path or a mapped network drive.
pub fn is_network_path(path: &Path) -> bool {
    match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::UNC(..) | Prefix::VerbatimUNC(..) => true,
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => is_remote_drive(letter),
            _ => false,
        },
        _ => false,
    }
}

#[cfg(windows)]
fn is_remote_drive(letter: u8) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_REMOTE: u32 = 4;
    let root: Vec<u16> = format!("{}:\\", letter as char)
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: `root` is a valid NUL-terminated UTF-16 string that outlives the call.
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
}

#[cfg(not(windows))]
fn is_remote_drive(_letter: u8) -> bool {
    false
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn unc_paths_are_network() {
        assert!(is_network_path(Path::new(r"\\NAS\Fotos")));
        assert!(is_network_path(Path::new(r"\\?\UNC\NAS\Fotos")));
    }

    #[test]
    fn system_drive_is_local() {
        assert!(!is_network_path(Path::new(r"C:\Windows")));
    }
}

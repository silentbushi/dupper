use std::env;
use std::ffi::OsStr;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Paths to the `ffmpeg` and `ffprobe` executables.
#[derive(Debug, Clone)]
pub struct Ffmpeg {
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
}

impl Ffmpeg {
    /// Looks in `DUPPER_FFMPEG_DIR`, next to the running executable (bundled build),
    /// then on `PATH`.
    pub fn locate() -> Option<Self> {
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Some(dir) = env::var_os("DUPPER_FFMPEG_DIR") {
            dirs.push(dir.into());
        }
        if let Some(dir) = env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
        {
            dirs.push(dir);
        }
        if let Some(path) = env::var_os("PATH") {
            dirs.extend(env::split_paths(&path));
        }
        let find = |name: &str| {
            let file = format!("{name}{}", env::consts::EXE_SUFFIX);
            dirs.iter().map(|d| d.join(&file)).find(|p| p.is_file())
        };
        Some(Self {
            ffmpeg: find("ffmpeg")?,
            ffprobe: find("ffprobe")?,
        })
    }

    /// Where `ffmpeg` was found.
    pub fn path(&self) -> &Path {
        &self.ffmpeg
    }

    pub fn ffmpeg<S: AsRef<OsStr>>(&self, args: &[S], timeout: Duration) -> io::Result<Vec<u8>> {
        run(&self.ffmpeg, args, timeout)
    }

    pub fn ffprobe<S: AsRef<OsStr>>(&self, args: &[S], timeout: Duration) -> io::Result<Vec<u8>> {
        run(&self.ffprobe, args, timeout)
    }
}

/// Runs `program` and returns its stdout. Kills it after `timeout`: a corrupt file
/// must not hang the whole scan.
fn run<S: AsRef<OsStr>>(program: &Path, args: &[S], timeout: Duration) -> io::Result<Vec<u8>> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Without this, a GUI app flashes a console window for every call.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // Decoding is background work: it yields the CPU to games and the desktop.
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }
    let mut child = cmd.spawn()?;
    // Drain both pipes concurrently so a chatty process can't block on a full pipe.
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());

    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "FFmpeg tardó demasiado",
            ));
        }
        thread::sleep(Duration::from_millis(5));
    };
    let out = stdout.join().unwrap_or_default();
    if !status.success() {
        let err = stderr.join().unwrap_or_default();
        let msg = String::from_utf8_lossy(&err);
        let last = msg
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("error de FFmpeg");
        return Err(io::Error::other(last.trim().to_string()));
    }
    Ok(out)
}

fn drain(pipe: Option<impl Read + Send + 'static>) -> JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    })
}

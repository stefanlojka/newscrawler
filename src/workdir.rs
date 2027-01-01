//! For programs that this one starts: a private, empty directory, and their end.

use crate::text::why;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::time::Duration;

/// Only this user may look into it (mode `0700` on Unix), and nobody can have put something there
/// before. It goes with this value.
#[derive(Debug)]
pub struct WorkDir(pub PathBuf);

impl WorkDir {
    pub fn create(what: &str) -> Result<WorkDir, String> {
        let base = std::env::temp_dir();
        for _ in 0..8 {
            let suffix = u64::from_ne_bytes(crate::login::random());
            let dir = base.join(format!("newscrawler-{what}-{suffix:016x}"));
            let mut b = std::fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
            match b.create(&dir) {
                Ok(()) => return Ok(WorkDir(dir)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(why(&e)),
            }
        }
        Err("could not create a temporary working directory".into())
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        // A program that has just ended may still have helpers that write.
        for _ in 0..20 {
            match std::fs::remove_dir_all(&self.0) {
                Err(e) if e.kind() != ErrorKind::NotFound => std::thread::sleep(Duration::from_millis(25)),
                _ => return,
            }
        }
    }
}

/// Kills the entire Unix process group if dropped before the child finishes (prevents orphaned
/// grandchild processes spawned by `/bin/sh -c` on timeout).
#[cfg(unix)]
pub struct GroupKill(pub Option<u32>);

#[cfg(unix)]
impl Drop for GroupKill {
    fn drop(&mut self) {
        if let Some(pid) = self.0.take() {
            // Safety: killing our own freshly spawned process group (set via `process_group(0)`).
            #[allow(unsafe_code)]
            let _ = std::process::Command::new("/bin/kill")
                .args(["-9", &format!("-{pid}")])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

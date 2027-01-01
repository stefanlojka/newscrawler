//! A private, empty directory for a program that this one starts.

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

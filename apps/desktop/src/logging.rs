//! Log output to stderr, a file and memory (for the diagnostic bundle).

use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use tracing_subscriber::fmt::MakeWriter;

/// Thread-safe in-memory log ring buffer + optional rolling file sink (`logs/glb.log`, <= 5 MB).
#[derive(Clone)]
pub struct RingLogBuffer {
    lines: Arc<Mutex<VecDeque<String>>>,
    log_file: Arc<Mutex<Option<fs::File>>>,
}

impl RingLogBuffer {
    pub fn new() -> Self {
        Self {
            lines: Arc::new(Mutex::new(VecDeque::with_capacity(220))),
            log_file: Arc::new(Mutex::new(None)),
        }
    }

    pub fn attach_file(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        // Rotate if log file exceeds 5 MB on startup
        if let Ok(meta) = fs::metadata(path)
            && meta.len() > 5 * 1024 * 1024
        {
            let prev = path.with_extension("log.1");
            let _ = fs::rename(path, prev);
        }
        if let Ok(file) = OpenOptions::new().create(true).append(true).open(path) {
            *self.log_file.lock().unwrap_or_else(PoisonError::into_inner) = Some(file);
        }
    }

    pub fn sanitized_recent_lines(&self) -> Vec<String> {
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .unwrap_or_default();
        let guard = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        guard
            .iter()
            .map(|line| {
                if !home.is_empty() {
                    line.replace(&home, "~")
                } else {
                    line.clone()
                }
            })
            .collect()
    }
}

pub struct RingLogWriter {
    buf: RingLogBuffer,
}

impl Write for RingLogWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let _ = io::stderr().write_all(data);
        if let Some(ref mut f) = *self
            .buf
            .log_file
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
        {
            let _ = f.write_all(data);
        }
        let text = String::from_utf8_lossy(data);
        let mut guard = self
            .buf
            .lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if guard.len() >= 200 {
                guard.pop_front();
            }
            guard.push_back(trimmed.to_string());
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let _ = io::stderr().flush();
        if let Some(ref mut f) = *self
            .buf
            .log_file
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
        {
            let _ = f.flush();
        }
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for RingLogBuffer {
    type Writer = RingLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        RingLogWriter { buf: self.clone() }
    }
}

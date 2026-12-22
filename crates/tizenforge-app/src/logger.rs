use crate::message;
use log::{Level, LevelFilter, Log, Metadata, Record};
use std::ffi::{CString, c_char, c_int};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tizenforge_sys::dlog::{self as sys, log_priority};

type DlogPrint = unsafe extern "C" fn(log_priority, *const c_char, *const c_char, ...) -> c_int;

const LIMIT: u64 = 4 * 1024 * 1024;
/// The number of earlier log files, `<path>.1` to `<path>.5`.
const PREVIOUS: u32 = 5;

/// Moves `path` to `<path>.1` and each earlier file to the next number. The oldest file goes away.
pub fn keep_previous(path: &Path) {
    let numbered = |n: u32| {
        let mut name = path.as_os_str().to_owned();
        if n > 0 {
            name.push(format!(".{n}"));
        }
        PathBuf::from(name)
    };
    for n in (0..PREVIOUS).rev() {
        let _ = std::fs::rename(numbered(n), numbered(n + 1));
    }
}

struct LogFile {
    path: PathBuf,
    file: File,
    size: u64,
}

impl LogFile {
    fn open(path: &Path) -> std::io::Result<Self> {
        keep_previous(path);
        Ok(LogFile { path: path.to_owned(), file: File::create(path)?, size: 0 })
    }

    fn write(&mut self, line: &[u8]) -> std::io::Result<()> {
        if self.size > 0 && self.size + line.len() as u64 > LIMIT {
            *self = Self::open(&self.path)?;
        }
        self.size += line.len() as u64;
        self.file.write_all(line)
    }
}

struct Logger {
    file: Mutex<Option<LogFile>>,
    tag: CString,
    dlog: Option<DlogPrint>,
}

fn priority(level: Level) -> log_priority {
    match level {
        Level::Error => log_priority::DLOG_ERROR,
        Level::Warn => log_priority::DLOG_WARN,
        Level::Info => log_priority::DLOG_INFO,
        Level::Debug => log_priority::DLOG_DEBUG,
        Level::Trace => log_priority::DLOG_VERBOSE,
    }
}

fn monotonic_ms() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `ts` is valid for the write.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1000 + ts.tv_nsec as u64 / 1_000_000
}

// The shader translators of wgpu write thousands of debug lines at each start.
const NOISY_TARGETS: [&str; 3] = ["naga", "wgpu_core", "wgpu_hal"];

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= Level::Info || !NOISY_TARGETS.iter().any(|t| metadata.target().starts_with(t))
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let ms = monotonic_ms();
        let line = format!("{}.{:03} pid={} {} {}\n", ms / 1000, ms % 1000, std::process::id(), record.level(), record.args());
        let mut file = self.file.lock().unwrap_or_else(|e| e.into_inner());
        let _ = match file.as_mut() {
            Some(file) => file.write(line.as_bytes()),
            None => std::io::stderr().write_all(line.as_bytes()),
        };
        if let (Some(print), Ok(text)) = (&self.dlog, CString::new(record.args().to_string())) {
            // SAFETY: the fixed format "%s" reads one C string, and the tag and the text live until the call returns.
            unsafe { print(priority(record.level()), self.tag.as_ptr(), c"%s".as_ptr(), text.as_ptr()) };
        }
    }

    fn flush(&self) {
        if let Some(file) = self.file.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = file.file.flush();
        }
    }
}

/// Sends the records of the `log` crate to `path` (stderr if `None`) and to dlog with `tag`.
/// The level is `Info`. An app that needs debug records calls `log::set_max_level` after this function.
/// A start and a file of 4 MiB move the log to `<path>.1`, and five earlier files stay. If the file cannot be opened, the records go to stderr and dlog.
pub fn init(path: Option<&Path>, tag: &str) -> crate::Result<()> {
    let (file, failed) = match path.map(LogFile::open).transpose() {
        Ok(file) => (file, None),
        Err(e) => (None, Some(e)),
    };
    let dlog = sys::dlog_print();
    let logger = Logger { file: Mutex::new(file), tag: CString::new(tag).unwrap_or_default(), dlog: dlog.ok() };
    log::set_boxed_logger(Box::new(logger)).map_err(|e| message(crate::ErrorKind::InvalidOperation, e.to_string()))?;
    log::set_max_level(LevelFilter::Info);
    if let (Some(path), Some(e)) = (path, failed) {
        log::warn!("logger: {}: {e}, so the log goes to stderr and dlog", path.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_file_moves_to_the_previous_log() {
        let dir = std::env::temp_dir().join(format!("tizenforge-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.log");
        std::fs::write(&path, "old run").unwrap();
        let mut log = LogFile::open(&path).unwrap();
        assert_eq!(std::fs::read(dir.join("app.log.1")).unwrap(), b"old run");
        let half = vec![b'a'; LIMIT as usize / 2];
        log.write(&half).unwrap();
        log.write(&half).unwrap();
        log.write(b"next").unwrap();
        assert_eq!(std::fs::read(dir.join("app.log.1")).unwrap().len() as u64, LIMIT);
        assert_eq!(std::fs::read(&path).unwrap(), b"next");
        assert_eq!(std::fs::read(dir.join("app.log.2")).unwrap(), b"old run");
        for _ in 0..PREVIOUS {
            LogFile::open(&path).unwrap();
        }
        assert_eq!(std::fs::read(dir.join("app.log.5")).unwrap(), b"next");
        assert!(!dir.join("app.log.6").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

//! Protokoll in <data>\\logs\\launcher.log. Das Serverpasswort wird nie geschrieben.
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

static LOG_FILE: Mutex<Option<PathBuf>> = Mutex::new(None);
const MAX_SIZE: u64 = 5 * 1024 * 1024;

pub fn init(logs_dir: PathBuf) {
    let _ = fs::create_dir_all(&logs_dir);
    if let Ok(mut guard) = LOG_FILE.lock() {
        *guard = Some(logs_dir.join("launcher.log"));
    }
}

pub fn info(message: &str) {
    write_line("INFO", message);
}

pub fn error(message: &str) {
    write_line("FEHLER", message);
}

fn write_line(level: &str, message: &str) {
    let Ok(guard) = LOG_FILE.lock() else { return };
    let Some(path) = guard.as_ref() else { return };
    if fs::metadata(path).map(|m| m.len() > MAX_SIZE).unwrap_or(false) {
        let _ = fs::rename(path, path.with_extension("log.1"));
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let time = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let _ = writeln!(f, "[{time}] {level} {message}");
    }
}

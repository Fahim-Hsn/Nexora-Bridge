//! Logs: to the terminal, to a file that starts anew every day, and the last events in
//! memory for crash reports.
//!
//! A thread of its own does the writing, so logging never waits for the disk or for a
//! terminal that is paused. Keys must never be logged, only how many there were.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crossbeam_channel::{bounded, Receiver, Sender};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::prelude::*;
use tracing_subscriber::EnvFilter;

const PREFIX: &str = "nexora-bridge.";
const KEEP_DAYS: u64 = 7;
/// All files together.
const KEEP_BYTES: u64 = 20 * 1024 * 1024;
/// A file that reaches this size is followed by another one for the same day.
const PART_BYTES: u64 = 4 * 1024 * 1024;
/// Events kept in memory.
const RING: usize = 5000;
/// Lines waiting for the writer thread. More than that are dropped.
const QUEUE: usize = 1024;
/// The ring also keeps our own debug events, which the file normally does not have.
const RING_FILTER: &str = "info,nb_core=debug,nb_net=debug,nb_platform_win=debug,\
    nb_platform_mac=debug,nexora_bridge_daemon=debug";

enum Job {
    Line(Vec<u8>),
    Flush(Sender<()>),
}

/// Writes out what is waiting when it is dropped.
pub struct Logs {
    queue: Sender<Job>,
    ring: Ring,
    dir: Option<PathBuf>,
}

/// Start logging. Without `dir` nothing is written to disk.
pub fn init(dir: Option<PathBuf>) -> io::Result<Logs> {
    let (queue, jobs) = bounded(QUEUE);
    let files = dir.clone().map(Files::new);
    std::thread::Builder::new()
        .name("log".into())
        .spawn(move || write_all(&jobs, files))?;
    let ring = Ring::default();
    let shown = EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(Queue(queue.clone()))
                .with_filter(shown),
        )
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(ring.clone())
                .with_filter(EnvFilter::new(RING_FILTER)),
        )
        .init();
    Ok(Logs { queue, ring, dir })
}

impl Logs {
    /// Write a crash report when a thread panics. Release builds abort on panic, so this has
    /// to happen in the panic hook.
    pub fn dump_on_panic(&self) {
        let (ring, dir) = (self.ring.clone(), self.dir.clone());
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            default(info);
            dump(dir.as_deref(), &ring, &info.to_string());
        }));
    }

    /// Write the last events to a file of their own.
    pub fn dump(&self, why: &str) {
        dump(self.dir.as_deref(), &self.ring, why);
    }
}

impl Drop for Logs {
    fn drop(&mut self) {
        let (done, wait) = bounded(1);
        let patience = Duration::from_secs(1);
        if self.queue.send_timeout(Job::Flush(done), patience).is_ok() {
            let _ = wait.recv_timeout(patience);
        }
    }
}

fn write_all(jobs: &Receiver<Job>, mut files: Option<Files>) {
    for job in jobs {
        match job {
            Job::Line(line) => {
                let _ = io::stdout().write_all(&line);
                if let Some(Err(e)) = files.as_mut().map(|f| f.write(&line, SystemTime::now())) {
                    eprintln!("no log file, only the terminal: {e}");
                    files = None;
                }
            }
            Job::Flush(done) => {
                let _ = io::stdout().flush();
                let _ = done.send(());
            }
        }
    }
}

fn dump(dir: Option<&Path>, ring: &Ring, why: &str) {
    let Some(dir) = dir else { return };
    let (day, time) = utc(SystemTime::now());
    let path = dir.join(format!("{PREFIX}{day}.crash-{time}.log"));
    let written = fs::create_dir_all(dir)
        .and_then(|()| File::create(&path))
        .and_then(|file| {
            let mut file = io::BufWriter::new(file);
            writeln!(file, "{why}\n\nThe last events:")?;
            // A panic while the ring was locked must not stop the report.
            if let Ok(lines) = ring.0.try_lock() {
                for line in lines.iter() {
                    file.write_all(line)?;
                }
            }
            file.flush()
        });
    match written {
        Ok(()) => eprintln!("crash report: {}", path.display()),
        Err(e) => eprintln!("could not write a crash report: {e}"),
    }
}

/// Hands each event to the writer thread. The formatter writes an event in one piece.
struct Queue(Sender<Job>);

impl Write for &Queue {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        let _ = self.0.try_send(Job::Line(line.to_vec()));
        Ok(line.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Queue {
    type Writer = &'a Queue;
    fn make_writer(&'a self) -> Self::Writer {
        self
    }
}

/// The last [`RING`] events.
#[derive(Clone, Default)]
struct Ring(Arc<Mutex<VecDeque<Vec<u8>>>>);

impl Write for &Ring {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        let mut lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.len() == RING {
            lines.pop_front();
        }
        lines.push_back(line.to_vec());
        Ok(line.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Ring {
    type Writer = &'a Ring;
    fn make_writer(&'a self) -> Self::Writer {
        self
    }
}

/// The log files: `nexora-bridge.<day>.<part>.log`. Sorted by name they are sorted by age.
struct Files {
    dir: PathBuf,
    day: String,
    file: Option<File>,
    size: u64,
}

impl Files {
    fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            day: String::new(),
            file: None,
            size: 0,
        }
    }

    fn write(&mut self, line: &[u8], now: SystemTime) -> io::Result<()> {
        let (day, _) = utc(now);
        if self.file.is_none() || day != self.day || self.size >= PART_BYTES {
            self.day = day;
            self.open(now)?;
        }
        if let Some(file) = &mut self.file {
            file.write_all(line)?;
            self.size += line.len() as u64;
        }
        Ok(())
    }

    /// Continue the first file of the day that has room.
    fn open(&mut self, now: SystemTime) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        for part in 1.. {
            let path = self.dir.join(format!("{PREFIX}{}.{part:03}.log", self.day));
            let size = fs::metadata(&path).map_or(0, |m| m.len());
            if size < PART_BYTES {
                self.file = Some(OpenOptions::new().create(true).append(true).open(&path)?);
                self.size = size;
                // Old files that cannot be deleted are no reason to stop logging.
                let _ = prune(&self.dir, &path, now);
                break;
            }
        }
        Ok(())
    }
}

/// Delete our files that are too old, then the oldest until the rest fits, with room for
/// `current` to grow.
fn prune(dir: &Path, current: &Path, now: SystemTime) -> io::Result<()> {
    let (oldest, _) = utc(now - Duration::from_secs((KEEP_DAYS - 1) * 86400));
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let ours = name.starts_with(PREFIX) && name.ends_with(".log");
        if ours && entry.path() != current {
            files.push((name, entry.path(), entry.metadata()?.len()));
        }
    }
    files.sort_unstable();
    let mut total: u64 = files.iter().map(|(_, _, size)| size).sum();
    for (name, path, size) in files {
        let day = &name[PREFIX.len()..];
        if day >= oldest.as_str() && total <= KEEP_BYTES - PART_BYTES {
            break;
        }
        fs::remove_file(path)?;
        total -= size;
    }
    Ok(())
}

/// `("2026-12-25", "200955")`.
pub(crate) fn utc(time: SystemTime) -> (String, String) {
    let secs = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, s) = (secs / 86400, secs % 86400);
    // Days to a date, by Howard Hinnant's `civil_from_days`: years start in March, so the
    // leap day comes last.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (
        format!("{year:04}-{month:02}-{day:02}"),
        format!("{:02}{:02}{:02}", s / 3600, s / 60 % 60, s % 60),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    /// An empty folder, removed at the end.
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("nb-logs-{name}-{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(&self.0)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }

        fn file(&self, name: &str, size: u64) {
            let file = File::create(self.0.join(name)).unwrap();
            file.set_len(size).unwrap();
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn dates() {
        let date = |secs| utc(at(secs));
        assert_eq!(date(0), ("1970-01-01".into(), "000000".into()));
        assert_eq!(date(951_782_400).0, "2000-02-29");
        assert_eq!(date(1_709_251_199), ("2024-02-29".into(), "235959".into()));
        assert_eq!(date(1_709_251_200).0, "2024-03-01");
        assert_eq!(date(1_798_675_200).0, "2026-12-31");
        assert_eq!(date(1_798_761_600).0, "2027-01-01");
    }

    #[test]
    fn a_new_day_and_a_full_file_start_a_new_one() {
        let dir = Temp::new("rotate");
        let mut files = Files::new(dir.0.clone());
        files.write(b"a\n", at(0)).unwrap();
        files.write(b"b\n", at(86_399)).unwrap();
        files.write(b"c\n", at(86_400)).unwrap();
        files.size = PART_BYTES;
        dir.file("nexora-bridge.1970-01-02.001.log", PART_BYTES);
        files.write(b"d\n", at(86_401)).unwrap();
        assert_eq!(
            dir.names(),
            [
                "nexora-bridge.1970-01-01.001.log",
                "nexora-bridge.1970-01-02.001.log",
                "nexora-bridge.1970-01-02.002.log",
            ]
        );
        let first = fs::read(dir.0.join("nexora-bridge.1970-01-01.001.log")).unwrap();
        assert_eq!(first, b"a\nb\n");
        // A restart goes on in the same file.
        let mut files = Files::new(dir.0.clone());
        files.write(b"e\n", at(86_402)).unwrap();
        let last = fs::read(dir.0.join("nexora-bridge.1970-01-02.002.log")).unwrap();
        assert_eq!(last, b"d\ne\n");
    }

    #[test]
    fn old_files_go_and_other_files_stay() {
        let dir = Temp::new("old");
        dir.file("nexora-bridge.1970-01-01.001.log", 1);
        dir.file("nexora-bridge.1970-01-01.crash-101010.log", 1);
        dir.file("nexora-bridge.1970-01-02.001.log", 1);
        dir.file("config.toml", 1);
        // January 8: the 2nd is the seventh day back.
        Files::new(dir.0.clone())
            .write(b"x\n", at(7 * 86_400))
            .unwrap();
        assert_eq!(
            dir.names(),
            [
                "config.toml",
                "nexora-bridge.1970-01-02.001.log",
                "nexora-bridge.1970-01-08.001.log",
            ]
        );
    }

    #[test]
    fn all_files_together_stay_under_the_limit() {
        let dir = Temp::new("size");
        for part in 1..=6 {
            dir.file(
                &format!("nexora-bridge.1970-01-01.{part:03}.log"),
                PART_BYTES,
            );
        }
        Files::new(dir.0.clone()).write(b"x\n", at(0)).unwrap();
        // Four full files and the new one, which may grow to the same size.
        let names = dir.names();
        assert_eq!(names.len(), 5, "{names:?}");
        assert_eq!(names[0], "nexora-bridge.1970-01-01.003.log");
        assert_eq!(names[4], "nexora-bridge.1970-01-01.007.log");
    }

    #[test]
    fn the_ring_keeps_the_newest_and_the_report_has_them() {
        let dir = Temp::new("ring");
        let ring = Ring::default();
        for i in 0..RING + 2 {
            (&ring)
                .write_all(format!("event {i}\n").as_bytes())
                .unwrap();
        }
        assert_eq!(ring.0.lock().unwrap().len(), RING);
        dump(Some(&dir.0), &ring, "it broke");
        let report = fs::read_to_string(dir.0.join(&dir.names()[0])).unwrap();
        assert!(report.starts_with("it broke\n"));
        assert!(!report.contains("event 1\n"));
        assert!(report.contains("event 2\n"));
        assert!(report.ends_with(&format!("event {}\n", RING + 1)));
    }
}

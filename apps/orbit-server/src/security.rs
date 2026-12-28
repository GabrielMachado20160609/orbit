//! Mandatory security controls of `orbit-server`:
//! - refuses to start as root (UID 0);
//! - requires 0600 permission on the identity file and other sensitive files;
//! - access log in `access.log` (never recording terminal content).

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use chrono::Utc;

/// Finds the current effective UID on Linux/Unix without depending on external FFI.
pub fn current_uid() -> Option<u32> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(meta) = fs::metadata("/proc/self") {
            return Some(meta.uid());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Portable fallback on other Unix systems: reads `/proc/self/status` or a temporary folder.
        if let Ok(status) = fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("Uid:") {
                    if let Some(euid) = rest.split_whitespace().nth(1) {
                        if let Ok(uid) = euid.parse::<u32>() {
                            return Some(uid);
                        }
                    }
                }
            }
        }
        let probe = std::env::temp_dir().join(format!(".orbit-uid-probe-{}", std::process::id()));
        if fs::write(&probe, b"").is_ok() {
            let uid = fs::metadata(&probe).ok().map(|m| m.uid());
            let _ = fs::remove_file(&probe);
            return uid;
        }
    }
    None
}

/// Refuses to start the server as root (`UID == 0`).
pub fn ensure_not_root() -> Result<(), String> {
    if current_uid() == Some(0) {
        return Err(
            "Refused: orbit-server cannot run as root (UID 0). Use a dedicated user (e.g. `orbit`) outside the docker group."
                .to_string(),
        );
    }
    Ok(())
}

/// Checks that an existing sensitive file has 0600 permission (no access for group/others).
pub fn verify_secret_file_mode(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta =
            fs::metadata(path).map_err(|e| format!("Failed to inspect {}: {e}", path.display()))?;
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(format!(
                "Insecure permission ({mode:04o}) on {}. 0600 is required (`chmod 600 {}`).",
                path.display(),
                path.display()
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Writes a sensitive file atomically with 0600 permission on Unix.
pub fn write_secret_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        crate::config::ensure_private_dir(parent)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        fs::write(&tmp, bytes)?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Append-only record of access events in `$STATE_DIRECTORY/access.log`. Never records bytes or
/// text of terminal output/input.
#[derive(Debug, Clone)]
pub struct AccessLog {
    path: PathBuf,
}

impl AccessLog {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            path: state_dir.join("access.log"),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Records an event (e.g. `pair`, `revoke`, `connect`, `open_shell`, `start_agent`).
    pub fn record(&self, event: &str, detail: &str) {
        let clean_detail: String = detail
            .chars()
            .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
            .take(200)
            .collect();
        let line = format!("{} {} {}\n", Utc::now().to_rfc3339(), event, clean_detail);
        if let Some(parent) = self.path.parent() {
            let _ = crate::config::ensure_private_dir(parent);
        }
        #[cfg(unix)]
        let file = {
            use std::os::unix::fs::OpenOptionsExt;
            OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(&self.path)
        };
        #[cfg(not(unix))]
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path);
        if let Ok(mut f) = file {
            let _ = f.write_all(line.as_bytes());
        }
    }

    /// Reads the last `limit` lines of the access log (most recent last).
    pub fn tail(&self, limit: usize) -> Vec<String> {
        let Ok(raw) = fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        let lines: Vec<String> = raw
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect();
        let start = lines.len().saturating_sub(limit);
        lines[start..].to_vec()
    }
}

/// Incremental read of `access.log` for `log --follow`: keeps the offset already read and only
/// returns new lines on each `poll`, without rereading the whole file. Rotation (file replaced,
/// another inode) and truncation (file smaller than the offset, e.g. copytruncate) start over from
/// the beginning of the new file; a missing file (the window between rename and recreate) waits for
/// the recreation. A line without its final `\n` yet is held until complete, so it is neither split
/// nor duplicated.
#[derive(Debug)]
pub struct AccessLogTail {
    path: PathBuf,
    offset: u64,
    /// `(dev, inode)` of the file opened on the last read (Unix).
    file_id: Option<(u64, u64)>,
    partial: Vec<u8>,
}

fn file_id(meta: &fs::Metadata) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

/// Complete lines of `bytes` (without empty lines, as in `AccessLog::tail`) and the rest still
/// without `\n`, which waits for the next read.
fn split_complete_lines(bytes: &[u8]) -> (Vec<String>, Vec<u8>) {
    let Some(last_newline) = bytes.iter().rposition(|b| *b == b'\n') else {
        return (Vec::new(), bytes.to_vec());
    };
    let (complete, rest) = bytes.split_at(last_newline + 1);
    let lines = String::from_utf8_lossy(complete)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_string)
        .collect();
    (lines, rest.to_vec())
}

impl AccessLogTail {
    /// Starts following: returns the last `initial_lines` complete lines and positions the read at
    /// the end of the file. A missing file returns empty and `poll` delivers once it is created.
    pub fn open(path: &Path, initial_lines: usize) -> (Vec<String>, Self) {
        let mut tail = Self {
            path: path.to_path_buf(),
            offset: 0,
            file_id: None,
            partial: Vec::new(),
        };
        let Ok(mut file) = fs::File::open(path) else {
            return (Vec::new(), tail);
        };
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_err() {
            return (Vec::new(), tail);
        }
        tail.file_id = file.metadata().ok().as_ref().and_then(file_id);
        tail.offset = bytes.len() as u64;
        let (lines, partial) = split_complete_lines(&bytes);
        tail.partial = partial;
        let start = lines.len().saturating_sub(initial_lines);
        (lines[start..].to_vec(), tail)
    }

    /// New lines since the last read (empty if nothing changed, the file is gone or the read
    /// failed; the next call tries again from the same point).
    pub fn poll(&mut self) -> Vec<String> {
        let Ok(mut file) = fs::File::open(&self.path) else {
            // Rotation in progress or log deleted: start over when it comes back.
            self.offset = 0;
            self.file_id = None;
            self.partial.clear();
            return Vec::new();
        };
        let Ok(meta) = file.metadata() else {
            return Vec::new();
        };
        let id = file_id(&meta);
        let rotated = matches!((self.file_id, id), (Some(old), Some(new)) if old != new);
        let truncated = meta.len() < self.offset;
        if rotated || truncated {
            self.offset = 0;
            self.partial.clear();
        }
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return Vec::new();
        }
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_err() {
            return Vec::new();
        }
        self.file_id = id;
        self.offset += bytes.len() as u64;
        if bytes.is_empty() {
            return Vec::new();
        }
        let mut buffered = std::mem::take(&mut self.partial);
        buffered.extend_from_slice(&bytes);
        let (lines, partial) = split_complete_lines(&buffered);
        self.partial = partial;
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_world_or_group_readable_identity_file() {
        let dir = std::env::temp_dir().join(format!("orbit-srv-sec-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let secret = dir.join("identity.json");
        write_secret_file(&secret, b"{}").unwrap();
        assert!(verify_secret_file_mode(&secret).is_ok());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&secret, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(verify_secret_file_mode(&secret).is_err());
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn access_log_records_and_tails_entries() {
        let dir = std::env::temp_dir().join(format!("orbit-srv-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let log = AccessLog::new(&dir);
        log.record("pair", "device=dev-1 name=iPhone");
        log.record("connect", "device=dev-1");
        log.record("open_shell", "ws=orbit session=s1");
        let last2 = log.tail(2);
        assert_eq!(last2.len(), 2);
        assert!(last2[0].contains("connect device=dev-1"));
        assert!(last2[1].contains("open_shell ws=orbit session=s1"));
        let _ = fs::remove_dir_all(&dir);
    }

    fn tail_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("orbit-srv-tail-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn append(path: &Path, text: &str) {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    #[test]
    fn tail_open_returns_last_lines_and_poll_only_new_ones() {
        let dir = tail_dir("incremental");
        let path = dir.join("access.log");
        fs::write(&path, "um\ndois\ntres\n").unwrap();

        let (initial, mut tail) = AccessLogTail::open(&path, 2);
        assert_eq!(initial, ["dois", "tres"]);
        assert!(tail.poll().is_empty());

        append(&path, "quatro\n");
        assert_eq!(tail.poll(), ["quatro"]);
        assert!(tail.poll().is_empty());

        // A line still without \n does not go out split; it is completed on the next read.
        append(&path, "cin");
        assert!(tail.poll().is_empty());
        append(&path, "co\nseis\n");
        assert_eq!(tail.poll(), ["cinco", "seis"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tail_open_with_zero_lines_starts_at_the_end() {
        let dir = tail_dir("zero");
        let path = dir.join("access.log");
        fs::write(&path, "antiga\n").unwrap();

        let (initial, mut tail) = AccessLogTail::open(&path, 0);
        assert!(initial.is_empty());
        append(&path, "nova\n");
        assert_eq!(tail.poll(), ["nova"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tail_survives_truncation() {
        let dir = tail_dir("truncate");
        let path = dir.join("access.log");
        fs::write(&path, "linha bem longa um\nlinha bem longa dois\n").unwrap();
        let (_, mut tail) = AccessLogTail::open(&path, 50);

        // copytruncate: same file, content smaller than the offset.
        fs::write(&path, "depois\n").unwrap();
        assert_eq!(tail.poll(), ["depois"]);
        append(&path, "seguinte\n");
        assert_eq!(tail.poll(), ["seguinte"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tail_survives_rotation_and_missing_file() {
        let dir = tail_dir("rotate");
        let path = dir.join("access.log");
        fs::write(&path, "antes da rotacao\n").unwrap();
        let (_, mut tail) = AccessLogTail::open(&path, 50);

        // Rotation: rename and recreate; only the lines of the new file go out, even if it is
        // larger than the old offset.
        fs::rename(&path, dir.join("access.log.1")).unwrap();
        fs::write(&path, "arquivo novo um\narquivo novo dois\n").unwrap();
        assert_eq!(tail.poll(), ["arquivo novo um", "arquivo novo dois"]);

        // Window without a file: empty poll, and the recreated file is read from the beginning.
        fs::remove_file(&path).unwrap();
        assert!(tail.poll().is_empty());
        fs::write(&path, "recriado\n").unwrap();
        assert_eq!(tail.poll(), ["recriado"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tail_open_missing_file_waits_for_creation() {
        let dir = tail_dir("missing");
        let path = dir.join("access.log");

        let (initial, mut tail) = AccessLogTail::open(&path, 50);
        assert!(initial.is_empty());
        assert!(tail.poll().is_empty());

        fs::write(&path, "primeira\n").unwrap();
        assert_eq!(tail.poll(), ["primeira"]);

        let _ = fs::remove_dir_all(&dir);
    }
}

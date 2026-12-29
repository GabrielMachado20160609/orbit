//! The open note and its file. The note saves itself, and the same file may be changed by
//! Obsidian, Git, an agent or a sync tool, so no write goes over text that was not read first.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use super::buffer::Buffer;
use crate::editor::DiskStamp;
use crate::i18n::trf;

/// Quiet time after the last change before the note is saved.
const QUIET: Duration = Duration::from_secs(1);
/// Longest time a change waits while the person keeps writing.
const LONGEST: Duration = Duration::from_secs(5);
/// Time to the next try after an error.
const RETRY: Duration = Duration::from_secs(5);
/// A file changed this recently may still be in the middle of a write.
const SETTLE: Duration = Duration::from_secs(1);

/// What a look at the file led to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing to write and nothing new on disk.
    Same,
    Saved,
    /// The file changed elsewhere and there was nothing to save: the note shows it.
    Reloaded,
    /// The file changed elsewhere, in other lines than the ones changed here. Both are kept.
    Merged,
    /// The file changed elsewhere in the same lines: the person has to choose.
    Conflict,
    /// The file is being written: look again soon.
    Later,
}

pub struct NoteFile {
    path: PathBuf,
    pub buffer: Buffer,
    /// Text of the file as last read or written.
    saved: String,
    stamp: Option<DiskStamp>,
    dirty: bool,
    revision: u64,
    first_edit: Option<Instant>,
    last_edit: Option<Instant>,
    retry_at: Option<Instant>,
    /// Text on disk that does not fit with the one here.
    conflict: Option<String>,
    error: Option<String>,
    missing: bool,
    /// The text went to a copy when the app started to close.
    copied: bool,
}

fn read(path: &Path) -> Result<Option<String>, String> {
    let failed = |err: &dyn std::fmt::Display| {
        trf(
            "Não foi possível ler {path}: {err}",
            &[("path", &path.display()), ("err", &err)],
        )
    };
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(failed(&err)),
    }
}

/// Whether the file was written a moment ago.
fn just_written(path: &Path) -> bool {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|at| SystemTime::now().duration_since(at).ok())
        .is_some_and(|age| age < SETTLE)
}

impl NoteFile {
    pub fn open(path: PathBuf) -> Result<Self, String> {
        // The stamp comes first: a write in between is then seen as a change.
        let stamp = DiskStamp::read(&path);
        let text = fs::read_to_string(&path).map_err(|err| {
            trf(
                "Não foi possível ler {path}: {err}",
                &[("path", &path.display()), ("err", &err)],
            )
        })?;
        let buffer = Buffer::new(text.clone());
        Ok(Self {
            path,
            revision: buffer.revision(),
            buffer,
            saved: text,
            stamp,
            dirty: false,
            first_edit: None,
            last_edit: None,
            retry_at: None,
            conflict: None,
            error: None,
            missing: false,
            copied: false,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn has_conflict(&self) -> bool {
        self.conflict.is_some()
    }

    /// Why the last save failed.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The file is gone from the disk. Writing creates it again.
    pub fn is_missing(&self) -> bool {
        self.missing
    }

    /// Call after each action on the buffer. `true` when the text changed.
    pub fn edited(&mut self, now: Instant) -> bool {
        if self.revision == self.buffer.revision() {
            return false;
        }
        self.revision = self.buffer.revision();
        self.copied = false;
        self.dirty = self.buffer.text() != self.saved;
        if self.dirty {
            self.first_edit.get_or_insert(now);
            self.last_edit = Some(now);
        } else {
            self.settle();
        }
        true
    }

    fn settle(&mut self) {
        self.dirty = false;
        self.first_edit = None;
        self.last_edit = None;
        self.retry_at = None;
        self.error = None;
    }

    fn is_due(&self, now: Instant) -> bool {
        let passed =
            |from: Option<Instant>, time| from.is_some_and(|at| now.duration_since(at) >= time);
        self.dirty
            && self.conflict.is_none()
            && self.retry_at.is_none_or(|at| now >= at)
            && (passed(self.last_edit, QUIET) || passed(self.first_edit, LONGEST))
    }

    /// Look at the file, and save when it is time.
    pub fn tick(&mut self, now: Instant) -> Outcome {
        let stamp = DiskStamp::read(&self.path);
        self.missing = stamp.is_none() && matches!(self.path.try_exists(), Ok(false));
        let changed = stamp.is_some() && stamp != self.stamp;
        if changed && just_written(&self.path) {
            return Outcome::Later;
        }
        if changed || self.is_due(now) {
            return self.sync(now);
        }
        Outcome::Same
    }

    /// Save now, whatever the time since the last change.
    pub fn save(&mut self) -> Outcome {
        if self.conflict.is_some() {
            return Outcome::Conflict;
        }
        self.sync(Instant::now())
    }

    /// Bring the note and the file together.
    fn sync(&mut self, now: Instant) -> Outcome {
        let stamp = DiskStamp::read(&self.path);
        let disk = match read(&self.path) {
            Ok(disk) => disk,
            Err(err) => return self.fail(err, now),
        };
        let Some(disk) = disk else {
            // Deleted. Only something new to keep brings the file back.
            return if self.dirty {
                self.write(now)
            } else {
                Outcome::Same
            };
        };
        if disk == self.saved {
            self.stamp = stamp;
            self.conflict = None;
            return if self.dirty {
                self.write(now)
            } else {
                Outcome::Same
            };
        }
        if disk == self.buffer.text() {
            self.adopt(disk, stamp);
            return Outcome::Saved;
        }
        if !self.dirty {
            self.buffer.set_text(&disk, false);
            self.revision = self.buffer.revision();
            self.adopt(disk, stamp);
            return Outcome::Reloaded;
        }
        // Without `git` there is no merge, and the person chooses.
        match crate::disk_merge::merge(&self.saved, self.buffer.text(), &disk) {
            Ok(Some(merged)) => {
                self.buffer.set_text(&merged, true);
                self.revision = self.buffer.revision();
                self.conflict = None;
                self.saved = disk;
                self.stamp = stamp;
                match self.write(now) {
                    Outcome::Saved => Outcome::Merged,
                    other => other,
                }
            }
            _ => {
                self.stamp = stamp;
                self.conflict = Some(disk);
                Outcome::Conflict
            }
        }
    }

    fn adopt(&mut self, disk: String, stamp: Option<DiskStamp>) {
        self.saved = disk;
        self.stamp = stamp;
        self.conflict = None;
        self.missing = false;
        self.settle();
    }

    fn fail(&mut self, err: String, now: Instant) -> Outcome {
        if self.dirty {
            self.error = Some(err);
            self.retry_at = Some(now + RETRY);
        }
        Outcome::Same
    }

    fn write(&mut self, now: Instant) -> Outcome {
        // The write puts a new file in place of the old one, which had its own permissions.
        let permissions = fs::metadata(&self.path).ok().map(|meta| meta.permissions());
        if let Err(err) = orbit_core::atomic_write(&self.path, self.buffer.text().as_bytes()) {
            return self.fail(trf("Erro ao salvar nota: {err}", &[("err", &err)]), now);
        }
        if let Some(permissions) = permissions {
            let _ = fs::set_permissions(&self.path, permissions);
        }
        let stamp = DiskStamp::read(&self.path);
        self.adopt(self.buffer.text().to_string(), stamp);
        Outcome::Saved
    }

    /// End a conflict with the text of the file. `Ctrl+Z` brings back the one from here.
    pub fn use_disk(&mut self) {
        if let Some(disk) = self.conflict.take() {
            self.buffer.set_text(&disk, true);
            self.revision = self.buffer.revision();
            self.saved = disk;
            self.settle();
        }
    }

    /// End a conflict with the text from here, over the one in the file that was shown.
    pub fn keep_mine(&mut self) -> Outcome {
        if let Some(disk) = self.conflict.take() {
            self.saved = disk;
            self.dirty = self.buffer.text() != self.saved;
        }
        self.sync(Instant::now())
    }

    /// Give up what could not be saved.
    pub fn discard(&mut self) {
        self.buffer.set_text(&self.saved.clone(), true);
        self.revision = self.buffer.revision();
        self.conflict = None;
        self.settle();
    }

    /// Everything written here is on disk.
    pub fn is_safe(&self) -> bool {
        !self.dirty && self.conflict.is_none()
    }

    /// The app is closing: save, or leave the text in a copy beside the note.
    pub fn save_or_copy(&mut self) -> Result<Option<PathBuf>, String> {
        self.save();
        if self.is_safe() || self.copied {
            return Ok(None);
        }
        let stem = self
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let time = chrono::Local::now().format("%Y-%m-%d %H%M%S");
        let copy = self
            .path
            .with_file_name(format!("{stem} (Orbit {time}).md"));
        orbit_core::atomic_write(&copy, self.buffer.text().as_bytes())
            .map_err(|err| trf("Erro ao salvar nota: {err}", &[("err", &err)]))?;
        self.copied = true;
        Ok(Some(copy))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("orbit-note-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn note(&self, text: &str) -> NoteFile {
            let path = self.0.join("Nota.md");
            fs::write(&path, text).unwrap();
            NoteFile::open(path).unwrap()
        }

        fn disk(&self) -> String {
            fs::read_to_string(self.0.join("Nota.md")).unwrap()
        }

        /// A change from outside, old enough to be read.
        fn outside(&self, text: &str) {
            let path = self.0.join("Nota.md");
            fs::write(&path, text).unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(30))
                .unwrap();
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_at(note: &mut NoteFile, at: usize, text: &str, now: Instant) {
        note.buffer.move_to(at, false);
        note.buffer.insert(text);
        assert!(note.edited(now));
    }

    #[test]
    fn saves_after_a_pause_and_keeps_every_other_byte() {
        let dir = Temp::new();
        let original = "\u{feff}# T\u{ed}tulo\r\n\r\ncom  espa\u{e7}os \t\r\nsem quebra no fim";
        let mut note = dir.note(original);
        let start = Instant::now();
        assert_eq!(note.tick(start), Outcome::Same);
        assert_eq!(dir.disk(), original);

        let at = original.find("com").unwrap();
        write_at(&mut note, at, "X", start);
        assert_eq!(note.tick(start), Outcome::Same);
        assert_eq!(dir.disk(), original);
        assert_eq!(note.tick(start + QUIET), Outcome::Saved);
        assert_eq!(dir.disk(), original.replace("com", "Xcom"));
        assert!(note.is_safe());
        assert_eq!(note.tick(start + LONGEST), Outcome::Same);
    }

    #[test]
    fn long_writing_is_saved_without_a_pause() {
        let dir = Temp::new();
        let mut note = dir.note("");
        let start = Instant::now();
        for i in 0..12 {
            let now = start + Duration::from_millis(500 * i);
            write_at(&mut note, 0, "a", now);
            note.tick(now);
        }
        assert!(dir.disk().len() > 5);
    }

    #[test]
    fn undone_changes_write_nothing() {
        let dir = Temp::new();
        let mut note = dir.note("a");
        write_at(&mut note, 1, "b", Instant::now());
        assert!(note.is_dirty());
        note.buffer.undo();
        note.edited(Instant::now());
        assert!(note.is_safe());
    }

    #[test]
    fn a_file_changed_elsewhere_shows_and_the_cursor_stays_on_its_word() {
        let dir = Temp::new();
        let mut note = dir.note("um\ndois\n");
        note.buffer.move_to(5, false);
        dir.outside("zero\num\ndois\n");
        assert_eq!(note.tick(Instant::now()), Outcome::Reloaded);
        assert_eq!(note.buffer.text(), "zero\num\ndois\n");
        assert_eq!(note.buffer.cursor(), 10);
        assert!(note.is_safe());
        assert!(!note.edited(Instant::now()));
    }

    #[test]
    fn changes_in_other_lines_are_kept_on_both_sides() {
        let dir = Temp::new();
        let mut note = dir.note("um\ndois\ntr\u{ea}s\nquatro\ncinco\n");
        let now = Instant::now();
        write_at(&mut note, 2, "!", now);
        dir.outside("um\ndois\ntr\u{ea}s\nquatro\nCINCO\n");
        assert_eq!(note.tick(now), Outcome::Merged);
        assert_eq!(dir.disk(), "um!\ndois\ntr\u{ea}s\nquatro\nCINCO\n");
        assert_eq!(note.buffer.text(), dir.disk());
    }

    #[test]
    fn the_same_line_changed_twice_waits_for_a_choice() {
        let dir = Temp::new();
        let now = Instant::now();
        let mut note = dir.note("a\nb\nc\n");
        write_at(&mut note, 3, "1", now);
        dir.outside("a\nb2\nc\n");
        assert_eq!(note.tick(now), Outcome::Conflict);
        assert_eq!(note.tick(now + LONGEST), Outcome::Same);
        assert_eq!(note.save(), Outcome::Conflict);
        assert_eq!(dir.disk(), "a\nb2\nc\n");
        assert_eq!(note.buffer.text(), "a\nb1\nc\n");

        note.use_disk();
        assert!(note.is_safe());
        assert_eq!(note.buffer.text(), "a\nb2\nc\n");
        note.buffer.undo();
        assert_eq!(note.buffer.text(), "a\nb1\nc\n");

        let mut note = dir.note("a\nb\nc\n");
        write_at(&mut note, 3, "1", now);
        dir.outside("a\nb2\nc\n");
        note.tick(now);
        assert_eq!(note.keep_mine(), Outcome::Saved);
        assert_eq!(dir.disk(), "a\nb1\nc\n");
    }

    #[test]
    fn keeping_mine_does_not_erase_a_later_change() {
        let dir = Temp::new();
        let now = Instant::now();
        let mut note = dir.note("a\nb\nc\n");
        write_at(&mut note, 3, "1", now);
        dir.outside("a\nb2\nc\n");
        assert_eq!(note.tick(now), Outcome::Conflict);
        // Between the notice and the choice, the same line changed again.
        dir.outside("a\nb3\nc\n");
        assert_eq!(note.keep_mine(), Outcome::Conflict);
        assert_eq!(dir.disk(), "a\nb3\nc\n");
    }

    #[test]
    fn a_file_being_written_is_left_alone() {
        let dir = Temp::new();
        let now = Instant::now();
        let mut note = dir.note("um\ndois\n");
        fs::write(note.path(), "u").unwrap();
        assert_eq!(note.tick(now), Outcome::Later);
        assert_eq!(note.buffer.text(), "um\ndois\n");
    }

    #[test]
    fn a_deleted_note_comes_back_only_with_new_text() {
        let dir = Temp::new();
        let now = Instant::now();
        let mut note = dir.note("a");
        fs::remove_file(note.path()).unwrap();
        assert_eq!(note.tick(now), Outcome::Same);
        assert!(note.is_missing());
        assert_eq!(note.save(), Outcome::Same);
        assert!(!note.path().exists());
        write_at(&mut note, 1, "b", now);
        assert_eq!(note.tick(now + QUIET), Outcome::Saved);
        assert_eq!(dir.disk(), "ab");
        assert!(!note.is_missing());
    }

    #[test]
    fn closing_with_a_conflict_leaves_a_copy() {
        let dir = Temp::new();
        let now = Instant::now();
        let mut note = dir.note("a\n");
        write_at(&mut note, 1, "1", now);
        dir.outside("a2\n");
        let copy = note.save_or_copy().unwrap().expect("a copy");
        assert_eq!(fs::read_to_string(copy).unwrap(), "a1\n");
        assert_eq!(note.save_or_copy(), Ok(None));
        assert_eq!(dir.disk(), "a2\n");

        let mut note = dir.note("a\n");
        write_at(&mut note, 1, "1", now);
        assert_eq!(note.save_or_copy(), Ok(None));
        assert_eq!(dir.disk(), "a1\n");
    }
}

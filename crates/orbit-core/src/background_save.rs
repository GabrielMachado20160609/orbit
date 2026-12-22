//! Gravação de arquivos fora da thread da interface.
//!
//! `atomic_write` cria um arquivo temporário, espera o disco confirmar e troca o nome. No
//! Windows, com o antivírus conferindo cada arquivo novo, isso leva de dezenas a centenas de
//! milissegundos, e na thread da interface vira uma travada do terminal inteiro.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Queue {
    /// No máximo uma gravação por arquivo: a mais nova substitui a que ainda espera.
    waiting: Vec<(PathBuf, Job)>,
    writing: bool,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, guard: MutexGuard<'a, Queue>) -> MutexGuard<'a, Queue> {
        self.changed
            .wait(guard)
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Uma thread que grava um arquivo por vez. Ao ser descartado, termina o que falta.
pub struct BackgroundSaver {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl Default for BackgroundSaver {
    fn default() -> Self {
        Self::new()
    }
}

impl BackgroundSaver {
    pub fn new() -> Self {
        let shared = Arc::new(Shared::default());
        let for_worker = Arc::clone(&shared);
        let worker = std::thread::Builder::new()
            .name("orbit-saver".to_string())
            .spawn(move || run(&for_worker))
            .ok();
        Self { shared, worker }
    }

    /// Agenda `write`, que grava `target`, no lugar de uma gravação dele que ainda não
    /// começou. Sem a thread (o sistema não deixou criar), grava na hora.
    pub fn save(&self, target: &Path, write: impl FnOnce() + Send + 'static) {
        if self.worker.is_none() {
            write();
            return;
        }
        let mut queue = self.shared.lock();
        queue.waiting.retain(|(path, _)| path != target);
        queue.waiting.push((target.to_path_buf(), Box::new(write)));
        drop(queue);
        self.shared.changed.notify_all();
    }

    /// Espera tudo o que foi agendado chegar ao disco (ao fechar o Orbit).
    pub fn flush(&self) {
        let mut queue = self.shared.lock();
        while queue.writing || !queue.waiting.is_empty() {
            queue = self.shared.wait(queue);
        }
    }
}

impl Drop for BackgroundSaver {
    fn drop(&mut self) {
        self.shared.lock().closed = true;
        self.shared.changed.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run(shared: &Shared) {
    let mut queue = shared.lock();
    loop {
        if queue.waiting.is_empty() {
            if queue.closed {
                return;
            }
            queue = shared.wait(queue);
            continue;
        }
        let (_, write) = queue.waiting.remove(0);
        queue.writing = true;
        drop(queue);
        // Um erro numa gravação não pode parar as próximas nem prender o `flush`.
        let _ = catch_unwind(AssertUnwindSafe(write));
        queue = shared.lock();
        queue.writing = false;
        shared.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    /// Ocupa a thread de gravação até o `Sender` devolvido ser usado ou descartado.
    fn hold(saver: &BackgroundSaver) -> mpsc::Sender<()> {
        let (started_tx, started) = mpsc::channel();
        let (release, wait) = mpsc::channel::<()>();
        saver.save(Path::new("hold"), move || {
            let _ = started_tx.send(());
            let _ = wait.recv();
        });
        started
            .recv_timeout(Duration::from_secs(10))
            .expect("worker picks the job up");
        release
    }

    #[test]
    fn save_does_not_wait_and_only_the_newest_version_is_written() {
        let saver = BackgroundSaver::new();
        let written = Arc::new(Mutex::new(Vec::new()));
        let release = hold(&saver);
        for (file, version) in [("state", 1), ("usage", 1), ("state", 2), ("state", 3)] {
            let written = Arc::clone(&written);
            saver.save(Path::new(file), move || {
                written.lock().unwrap().push((file, version));
            });
        }
        assert!(written.lock().unwrap().is_empty(), "still held: no write");
        drop(release);
        saver.flush();
        assert_eq!(*written.lock().unwrap(), vec![("usage", 1), ("state", 3)]);
    }

    #[test]
    fn a_failed_write_does_not_stop_the_next_ones() {
        let saver = BackgroundSaver::new();
        let written = Arc::new(Mutex::new(false));
        saver.save(Path::new("a"), || {
            std::panic::resume_unwind(Box::new("disk"))
        });
        let flag = Arc::clone(&written);
        saver.save(Path::new("b"), move || *flag.lock().unwrap() = true);
        saver.flush();
        assert!(*written.lock().unwrap());
    }

    #[test]
    fn dropping_finishes_what_is_waiting() {
        let written = Arc::new(Mutex::new(false));
        let saver = BackgroundSaver::new();
        let release = hold(&saver);
        let flag = Arc::clone(&written);
        saver.save(Path::new("state"), move || *flag.lock().unwrap() = true);
        drop(release);
        drop(saver);
        assert!(*written.lock().unwrap());
    }
}

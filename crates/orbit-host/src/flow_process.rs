//! Child processes of the Flow runner: output line by line, timeout and cancellation.

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::flow_text::{tr, trf};

/// Receives each output line; the flag is true for stderr.
pub type OnLine = Arc<dyn Fn(bool, String) + Send + Sync>;

/// `command` in the system shell, without opening a console window on Windows.
pub fn shell_command(command: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = Command::new("cmd");
        cmd.arg("/C").arg(command);
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(command);
        cmd
    }
}

/// Kill a child and, on Unix, its whole process group.
fn kill_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-KILL", "--", &format!("-{}", child.id())])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn spawn_reader<R: Read + Send + 'static>(
    stream: R,
    is_err: bool,
    on_line: OnLine,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let reader = BufReader::new(stream);
        for line in reader.lines() {
            match line {
                Ok(l) => on_line(is_err, l),
                Err(_) => break,
            }
        }
    })
}

/// Run a command to completion with captured stdout/stderr, a timeout and a
/// cancel flag. Returns the exit code (`None` when killed or not started).
pub fn run_process(
    mut cmd: Command,
    cwd: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
    on_line: OnLine,
) -> Option<i32> {
    cmd.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            on_line(
                true,
                trf("error starting the process: {err}", &[("err", &e)]),
            );
            return None;
        }
    };
    let mut readers = Vec::new();
    if let Some(out) = child.stdout.take() {
        readers.push(spawn_reader(out, false, on_line.clone()));
    }
    if let Some(err) = child.stderr.take() {
        readers.push(spawn_reader(err, true, on_line.clone()));
    }
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                for r in readers {
                    let _ = r.join();
                }
                return status.code();
            }
            Ok(None) => {}
            Err(e) => {
                on_line(
                    true,
                    trf("error waiting for the process: {err}", &[("err", &e)]),
                );
                kill_tree(&mut child);
                return None;
            }
        }
        if cancel.load(Ordering::SeqCst) {
            kill_tree(&mut child);
            on_line(true, tr("interrupted").to_string());
            return None;
        }
        if started.elapsed() > timeout {
            kill_tree(&mut child);
            on_line(
                true,
                trf(
                    "timed out ({minutes} min)",
                    &[("minutes", &(timeout.as_secs() / 60))],
                ),
            );
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn captures_output_and_exit_code() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let code = run_process(
            shell_command("printf 'a\\nb\\n'; printf 'e\\n' >&2; exit 3"),
            &std::env::temp_dir(),
            Duration::from_secs(10),
            &AtomicBool::new(false),
            Arc::new(move |is_err, s| sink.lock().unwrap().push((is_err, s))),
        );
        assert_eq!(code, Some(3));
        let got = lines.lock().unwrap().clone();
        assert!(got.contains(&(false, "a".into())));
        assert!(got.contains(&(false, "b".into())));
        assert!(got.contains(&(true, "e".into())));
    }

    #[test]
    fn honors_timeout_and_cancel() {
        let run = |timeout, cancelled| {
            run_process(
                shell_command("sleep 30"),
                &std::env::temp_dir(),
                timeout,
                &AtomicBool::new(cancelled),
                Arc::new(|_, _| {}),
            )
        };
        let started = Instant::now();
        assert_eq!(run(Duration::from_millis(200), false), None);
        assert_eq!(run(Duration::from_secs(60), true), None);
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}

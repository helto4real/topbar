//! Startar programmen bakom klicken.

use std::{
    io,
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    thread,
};

/// Kör en skalrad helt fristående från baren.
pub fn run(line: &str) {
    if line.trim().is_empty() {
        return;
    }
    match spawn(line, Stdio::null()) {
        // Någon måste ta emot slutkoden, annars blir processen kvar som zombie.
        Ok(mut child) => drop(thread::spawn(move || child.wait())),
        Err(e) => eprintln!("topbar: kunde inte köra \"{line}\": {e}"),
    }
}

/// Som `run`, men berättar hur det gick. Felet är det sista kommandot skrev till stderr.
pub fn run_then(line: &str, done: impl FnOnce(Result<(), String>) + Send + 'static) {
    let child = spawn(line, Stdio::piped());
    thread::spawn(move || {
        done(match child.and_then(Child::wait_with_output) {
            Ok(output) if output.status.success() => Ok(()),
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let last = stderr.lines().rev().map(str::trim).find(|line| !line.is_empty());
                Err(last.map_or_else(|| output.status.to_string(), str::to_owned))
            }
            Err(e) => Err(e.to_string()),
        });
    });
}

fn spawn(line: &str, stderr: Stdio) -> io::Result<Child> {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", line]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(stderr);
    // SAFETY: bara setsid och sigprocmask körs mellan fork och exec, och båda får anropas där.
    unsafe {
        command.pre_exec(|| {
            // Egen session: programmet överlever om baren startas om.
            libc::setsid();
            // Baren blockerar signaler för sin händelseloop. Ärvs det går programmet inte att avbryta.
            let mut none = std::mem::zeroed();
            libc::sigemptyset(&mut none);
            libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
            Ok(())
        });
    }
    command.spawn()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, sync::mpsc, time::Duration};

    #[test]
    fn tells_how_it_went() {
        let outcome = |line: &str| {
            let (tx, rx) = mpsc::channel();
            run_then(line, move |result| tx.send(result).unwrap());
            rx.recv_timeout(Duration::from_secs(5)).unwrap()
        };
        assert_eq!(outcome("echo pratar >&2"), Ok(()));
        assert_eq!(outcome("echo först >&2; echo sist >&2; echo >&2; exit 3"), Err("sist".into()));
        assert_eq!(outcome("exit 3"), Err("exit status: 3".into()));
    }

    #[test]
    fn child_can_be_interrupted_even_if_the_bar_blocks_signals() {
        // Samma läge som i baren, där calloop blockerar signalerna.
        unsafe {
            let mut set = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, libc::SIGTERM);
            libc::sigaddset(&mut set, libc::SIGINT);
            libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        }
        let out = std::env::temp_dir().join(format!("topbar-test-{}", std::process::id()));
        run(&format!("grep SigBlk /proc/self/status > {0}.tmp && mv {0}.tmp {0}", out.display()));
        for _ in 0..100 {
            if out.exists() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let blocked = fs::read_to_string(&out).unwrap();
        fs::remove_file(&out).unwrap();
        assert_eq!(blocked.split_whitespace().last(), Some("0000000000000000"));
    }
}

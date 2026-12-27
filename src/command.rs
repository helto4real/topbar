//! Startar programmen bakom klicken.

use std::{
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    thread,
};

/// Kör en skalrad helt fristående från baren.
pub fn run(line: &str) {
    if line.trim().is_empty() {
        return;
    }
    let mut command = Command::new("/bin/sh");
    command.args(["-c", line]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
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
    match command.spawn() {
        // Någon måste ta emot slutkoden, annars blir processen kvar som zombie.
        Ok(mut child) => drop(thread::spawn(move || child.wait())),
        Err(e) => eprintln!("topbar: kunde inte köra \"{line}\": {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::Duration};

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

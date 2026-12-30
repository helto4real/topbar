//! Startar programmen bakom klicken.

use std::{
    io::{self, Read},
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd},
        unix::{net::UnixStream, process::CommandExt},
    },
    process::{Child, ChildStdout, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Mer än så läser ingen av ett svar.
const ANSWER_LIMIT: usize = 4096;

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
    detach(&mut command).spawn()
}

/// Egen session, och signalerna som baren blockerar släpps fram igen.
fn detach(command: &mut Command) -> &mut Command {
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
        })
    }
}

/// Raden körs med en vakt bredvid sig. Vakten sover på ett rör som baren håller öppet. Försvinner
/// baren, även med SIGKILL, stängs röret och vakten tar med sig hela processgruppen.
const GUARDED: &str = r#"exec 3<&0 </dev/null
{ read -r _; kill -KILL 0; } <&3 3<&- >&- 2>&- &
exec 3<&-
exec /bin/sh -c "$1""#;

/// Ett kommando som baren läser från. Till skillnad från `run` får det aldrig överleva baren:
/// när den här släpps är kommandot och allt det har startat borta.
pub struct Leash {
    child: Child,
    output: ChildStdout,
    killed: bool,
}

/// Vad som avbröt väntan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Någon ringde på klockan, eller släppte den.
    Bell,
    /// Det finns att läsa, eller så har kommandot slutat skriva.
    Output,
    Timeout,
}

impl Leash {
    pub fn start(line: &str) -> io::Result<Self> {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", GUARDED, "topbar", line]);
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = detach(&mut command).spawn()?;
        // Röret till vakten ligger kvar i `child.stdin` och stängs med den.
        let output = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
        Ok(Self { child, output, killed: false })
    }

    /// Sover tills det händer något. Klockan går före det som finns att läsa.
    pub fn wait(&self, bell: &UnixStream, limit: Option<Duration>) -> io::Result<Event> {
        wait(bell, Some(self.output.as_fd()), limit)
    }

    /// Noll när kommandot har slutat skriva.
    pub fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.output.read(buffer)
    }

    /// Dödar det som är kvar och berättar hur kommandot slutade.
    pub fn end(mut self) -> io::Result<ExitStatus> {
        self.kill()
    }

    fn kill(&mut self) -> io::Result<ExitStatus> {
        // Bara en gång: efter `wait` är numret ledigt och kan tillhöra någon annan.
        if !self.killed {
            self.killed = true;
            // SAFETY: gruppen är kommandots egen, och numret är upptaget tills `wait` har körts.
            unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) };
        }
        self.child.wait()
    }
}

impl Drop for Leash {
    fn drop(&mut self) {
        let _ = self.kill();
    }
}

/// Kör en rad och lämnar det den skrev, oavsett slutkod. Den som vill avbryta släpper sin ände av
/// klockan.
pub fn answer(line: &str, bell: &UnixStream, limit: Duration) -> io::Result<String> {
    let deadline = Instant::now() + limit;
    let mut leash = Leash::start(line)?;
    let mut answer = Vec::new();
    let mut chunk = [0; 256];
    loop {
        match leash.wait(bell, Some(deadline.saturating_duration_since(Instant::now())))? {
            Event::Bell => return Err(io::ErrorKind::Interrupted.into()),
            Event::Timeout => return Err(io::ErrorKind::TimedOut.into()),
            Event::Output => match leash.read(&mut chunk)? {
                0 => return String::from_utf8(answer).map_err(io::Error::other),
                n if answer.len() + n > ANSWER_LIMIT => return Err(io::ErrorKind::FileTooLarge.into()),
                n => answer.extend_from_slice(&chunk[..n]),
            },
        }
    }
}

/// Sover tills någon ringer på klockan, det finns att läsa eller tiden är ute.
pub fn wait(bell: &UnixStream, output: Option<BorrowedFd>, limit: Option<Duration>) -> io::Result<Event> {
    let deadline = limit.map(|limit| Instant::now() + limit);
    // Ett negativt nummer hoppas över.
    let slot = |fd: i32| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    let mut slots = [slot(bell.as_raw_fd()), slot(output.map_or(-1, |output| output.as_raw_fd()))];
    loop {
        let left = deadline.map_or(-1, |deadline| {
            let left = deadline.saturating_duration_since(Instant::now());
            left.as_micros().div_ceil(1000).try_into().unwrap_or(i32::MAX)
        });
        // SAFETY: `slots` lever under hela anropet och längden stämmer.
        match unsafe { libc::poll(slots.as_mut_ptr(), slots.len() as libc::nfds_t, left) } {
            0 => return Ok(Event::Timeout),
            1.. if slots[0].revents != 0 => return Ok(Event::Bell),
            1.. => return Ok(Event::Output),
            _ => {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
    }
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

    const LONG: Duration = Duration::from_secs(10);

    /// En process som har tagits emot av någon annan kan ligga kvar en stund som zombie.
    fn is_alive(pid: u32) -> bool {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        stat.rsplit(") ").next().is_some_and(|rest| !rest.is_empty() && !rest.starts_with(['Z', 'X']))
    }

    fn wait_until_gone(pids: &[u32]) {
        let started = Instant::now();
        while pids.iter().any(|&pid| is_alive(pid)) {
            assert!(started.elapsed() < LONG, "kvar: {pids:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Ett kommando som i sin tur har startat något, och numren på alla inblandade.
    fn family(bell: &UnixStream) -> (Leash, Vec<u32>) {
        let mut leash = Leash::start("sleep 1000 & echo $$ $!; wait; exit 1").unwrap();
        assert_eq!(leash.wait(bell, Some(LONG)).unwrap(), Event::Output);
        let mut buffer = [0; 64];
        let n = leash.read(&mut buffer).unwrap();
        let text = std::str::from_utf8(&buffer[..n]).unwrap();
        let mut pids: Vec<u32> = text.split_whitespace().map(|pid| pid.parse().unwrap()).collect();
        assert_eq!((pids.len(), pids[0]), (2, leash.child.id()));
        // Vakten är också barn till kommandot.
        let children = fs::read_to_string(format!("/proc/{0}/task/{0}/children", pids[0])).unwrap();
        pids.extend(children.split_whitespace().map(|pid| pid.parse::<u32>().unwrap()));
        assert_eq!(pids.len(), 4, "{children}");
        assert!(pids.iter().all(|&pid| is_alive(pid)));
        (leash, pids)
    }

    #[test]
    fn nothing_is_left_when_the_leash_is_dropped() {
        let (bell, _other) = UnixStream::pair().unwrap();
        let (leash, pids) = family(&bell);
        drop(leash);
        wait_until_gone(&pids);
    }

    /// När baren dödas hinner den inte göra något själv. Kärnan stänger röret till vakten.
    #[test]
    fn nothing_is_left_when_the_bar_is_killed() {
        let (bell, _other) = UnixStream::pair().unwrap();
        let (mut leash, pids) = family(&bell);
        drop(leash.child.stdin.take());
        wait_until_gone(&pids);
    }

    #[test]
    fn answers_whatever_the_exit_code_but_not_forever() {
        let (bell, other) = UnixStream::pair().unwrap();
        assert_eq!(answer("echo 1234; exit 1", &bell, LONG).unwrap(), "1234\n");
        assert_eq!(answer("exit 1", &bell, LONG).unwrap(), "");
        assert_eq!(answer("/finns/inte", &bell, LONG).unwrap(), "");
        let kind = |line, limit| answer(line, &bell, limit).unwrap_err().kind();
        assert_eq!(kind("echo 1; sleep 1000", Duration::from_millis(50)), io::ErrorKind::TimedOut);
        assert_eq!(kind("yes", LONG), io::ErrorKind::FileTooLarge);
        drop(other);
        assert_eq!(kind("sleep 1000", LONG), io::ErrorKind::Interrupted);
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

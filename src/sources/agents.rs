//! Agenterna i ttymux: hur många som väntar på användaren, arbetar och är klara.
//!
//! `ttymux ctl agents --follow` skriver en rad när något ändras, så ingen behöver fråga. En ttymux
//! som saknas eller är för gammal är inget fel. Då visas ingenting.

use super::Changes;
use crate::{
    command::{self, Event, Leash},
    state::{Agents, Update},
};
use calloop::channel::Sender;
use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    sync::{Arc, Mutex, PoisonError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// En rad är drygt hundra tecken. Det här är mer än den någonsin behöver.
const LINE_LIMIT: usize = 4096;
/// Så länge får ett klick hålla på.
const VISIT_LIMIT: Duration = Duration::from_secs(10);

/// Hur länge källan väntar innan kommandot startas igen.
#[derive(Debug, Clone, Copy)]
struct Pace {
    /// Första gången något som fungerade tog slut. Sedan dubbelt så länge för varje gång.
    soon: Duration,
    /// Det längsta, och det enda för ett kommando som aldrig har gett några antal.
    seldom: Duration,
}

const PACE: Pace = Pace { soon: Duration::from_secs(1), seldom: Duration::from_secs(60) };

impl Pace {
    /// `before` är förra pausen, om det inte har fungerat sedan dess.
    fn next(self, before: Option<Duration>, worked: bool) -> Duration {
        match before {
            _ if !worked => self.seldom,
            None => self.soon,
            Some(before) => (before * 2).min(self.seldom),
        }
    }
}

/// Barens ände: bestämmer vilket kommando källan kör.
pub struct Control {
    command: Arc<Mutex<String>>,
    bell: UnixStream,
}

impl Control {
    /// Gäller genast. Ett oförändrat kommando som går bra får fortsätta, men ett som väntar på
    /// att startas igen startas nu.
    pub fn set(&self, command: &str) {
        *self.command.lock().unwrap_or_else(PoisonError::into_inner) = command.to_owned();
        // Är röret fullt ringer det redan.
        let _ = (&self.bell).write(&[0]);
    }
}

/// Trådens ände.
pub struct Source {
    command: Arc<Mutex<String>>,
    bell: UnixStream,
    pace: Pace,
}

pub fn source(command: &str) -> io::Result<(Control, Source)> {
    let command = Arc::new(Mutex::new(command.to_owned()));
    let (near, far) = UnixStream::pair()?;
    near.set_nonblocking(true)?;
    far.set_nonblocking(true)?;
    let control = Control { command: Arc::clone(&command), bell: near };
    Ok((control, Source { command, bell: far, pace: PACE }))
}

impl Source {
    fn command(&self) -> String {
        self.command.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Tystar klockan. `false` när baren är borta.
    fn answer_bell(&self) -> bool {
        let mut rings = [0; 64];
        loop {
            match (&self.bell).read(&mut rings) {
                Ok(0) => return false,
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return e.kind() == io::ErrorKind::WouldBlock,
            }
        }
    }
}

/// Varför kommandot inte följs längre.
enum End {
    BarGone,
    /// Inställningen är en annan.
    Changed,
    Broken {
        /// Det har gett antal som gick att läsa.
        worked: bool,
        why: String,
    },
}

pub fn run(updates: &Sender<Update>, source: &Source) {
    let mut changes = Changes::new();
    let mut pause: Option<Duration> = None;
    loop {
        let command = source.command();
        let started = Instant::now();
        let end = if command.trim().is_empty() {
            None
        } else {
            Some(follow(updates, &mut changes, source, &command))
        };
        if matches!(end, Some(End::BarGone)) || !changes.send(updates, None, Update::Agents) {
            return;
        }
        let limit = match end {
            Some(End::Broken { worked, why }) => {
                if worked && started.elapsed() >= source.pace.seldom {
                    pause = None;
                }
                let next = source.pace.next(pause, worked);
                // En rad räcker. Den som saknar ttymux ska inte få en i minuten.
                if pause.replace(next).is_none() {
                    eprintln!("topbar: no agents from \"{command}\" ({why}), will keep trying");
                }
                Some(next)
            }
            Some(_) => {
                pause = None;
                continue;
            }
            None => None,
        };
        match command::wait(&source.bell, None, limit) {
            Ok(Event::Bell) if !source.answer_bell() => return,
            Ok(Event::Bell) => pause = None,
            Ok(_) => {}
            Err(e) => {
                eprintln!("topbar: stopped counting agents: {e}");
                return;
            }
        }
    }
}

/// Kör kommandot och skickar vidare det som det skriver, tills något tar slut.
fn follow(
    updates: &Sender<Update>,
    changes: &mut Changes<Option<Agents>>,
    source: &Source,
    command: &str,
) -> End {
    let broken = |worked, why: String| End::Broken { worked, why };
    let mut leash = match Leash::start(command) {
        Ok(leash) => leash,
        Err(e) => return broken(false, e.to_string()),
    };
    let mut lines = Lines::default();
    let mut worked = false;
    let mut chunk = [0; 4096];
    loop {
        match leash.wait(&source.bell, None) {
            Ok(Event::Bell) if !source.answer_bell() => return End::BarGone,
            Ok(Event::Bell) if source.command() != command => return End::Changed,
            Ok(Event::Bell | Event::Timeout) => continue,
            Ok(Event::Output) => {}
            Err(e) => return broken(worked, e.to_string()),
        }
        let length = match leash.read(&mut chunk) {
            Ok(0) => {
                return broken(
                    worked,
                    leash.end().map_or_else(|e| e.to_string(), |status| status.to_string()),
                );
            }
            Ok(length) => length,
            Err(e) => return broken(worked, e.to_string()),
        };
        // Kom det flera på en gång är det bara den sista som gäller.
        let mut latest = None;
        lines.feed(&chunk[..length], |line| {
            let counts = line.and_then(parse);
            worked |= counts.is_some();
            // En rad som inte går att läsa betyder att vi inte vet. Gamla antal vore en gissning.
            latest = Some(counts.flatten());
        });
        if let Some(agents) = latest
            && !changes.send(updates, agents, Update::Agents)
        {
            return End::BarGone;
        }
    }
}

/// Delar upp det som kommer i rader, utan att spara mer än en rad får vara lång.
#[derive(Default)]
struct Lines {
    line: Vec<u8>,
    is_too_long: bool,
}

impl Lines {
    /// Ger varje färdig rad, eller `None` för en som var för lång. Tomma rader hoppas över.
    fn feed(&mut self, bytes: &[u8], mut each: impl FnMut(Option<&[u8]>)) {
        for part in bytes.split_inclusive(|&byte| byte == b'\n') {
            let (text, is_whole) = part.strip_suffix(b"\n").map_or((part, false), |text| (text, true));
            self.is_too_long |= self.line.len() + text.len() > LINE_LIMIT;
            if self.is_too_long {
                self.line.clear();
            } else {
                self.line.extend_from_slice(text);
            }
            if !is_whole {
                continue;
            }
            if self.is_too_long {
                each(None);
            } else if !self.line.trim_ascii().is_empty() {
                each(Some(&self.line));
            }
            self.line.clear();
            self.is_too_long = false;
        }
    }
}

/// Yttre `None` är en rad som inte går att läsa, inre är att ttymux inte är igång.
fn parse(line: &[u8]) -> Option<Option<Agents>> {
    match line.trim_ascii() {
        b"null" => Some(None),
        // En lista med tal skulle annars räknas som fälten i tur och ordning.
        line if line.starts_with(b"{") => serde_json::from_slice(line).ok().map(Some),
        _ => None,
    }
}

/// Ett klick på roboten: kommandot byter till agenten i ttymux, och sedan får dess fönster fokus.
/// Släpps det i förtid avbryts kommandot.
pub struct Visit {
    thread: JoinHandle<()>,
    _bell: UnixStream,
}

impl Visit {
    pub fn start(
        command: &str,
        focus: impl FnOnce(u32) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Self> {
        let (near, far) = UnixStream::pair()?;
        let command = command.to_owned();
        let thread = thread::Builder::new().name("visit".into()).spawn(move || {
            let result = command::answer(&command, &far, VISIT_LIMIT)
                .and_then(|answer| window_pid(&answer).map_or(Ok(()), focus));
            match result {
                Err(e) if e.kind() != io::ErrorKind::Interrupted => {
                    eprintln!("topbar: could not go to the agent: {e}");
                }
                _ => {}
            }
        })?;
        Ok(Self { thread, _bell: near })
    }

    pub fn is_over(&self) -> bool {
        self.thread.is_finished()
    }
}

/// Bara ett ensamt tal räknas. Utan fönster skriver ttymux ingenting.
fn window_pid(answer: &str) -> Option<u32> {
    let digits = answer.trim_ascii();
    let is_number = digits.bytes().all(|byte| byte.is_ascii_digit());
    digits.parse().ok().filter(|&pid| is_number && pid > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use calloop::channel::{self, Channel};
    use std::{
        env, fs,
        path::PathBuf,
        sync::{
            atomic::{AtomicU32, Ordering},
            mpsc,
        },
    };

    const LONG: Duration = Duration::from_secs(10);
    /// Så länge det är tyst när inget mer ska komma.
    const QUIET: Duration = Duration::from_millis(150);

    fn working(working: u32) -> Option<Agents> {
        Some(Agents { working, ..Agents::default() })
    }

    /// Källan i en egen tråd, med ett kommando som testet bestämmer.
    struct Rig {
        control: Option<Control>,
        inbox: Channel<Update>,
        thread: Option<JoinHandle<()>>,
    }

    impl Rig {
        fn new(command: &str, pace: Pace) -> Self {
            let (control, mut source) = source(command).unwrap();
            source.pace = pace;
            let (updates, inbox) = channel::channel();
            let thread = thread::spawn(move || run(&updates, &source));
            Self { control: Some(control), inbox, thread: Some(thread) }
        }

        fn set(&self, command: &str) {
            self.control.as_ref().unwrap().set(command);
        }

        fn next_within(&self, limit: Duration) -> Option<Option<Agents>> {
            let started = Instant::now();
            loop {
                match self.inbox.try_recv() {
                    Ok(Update::Agents(agents)) => return Some(agents),
                    Ok(other) => panic!("{other:?}"),
                    Err(_) if started.elapsed() > limit => return None,
                    Err(_) => thread::sleep(Duration::from_millis(2)),
                }
            }
        }

        fn next(&self) -> Option<Agents> {
            self.next_within(LONG).expect("inget kom")
        }
    }

    impl Drop for Rig {
        /// Källan ska alltid sluta när baren är borta, vad den än höll på med.
        fn drop(&mut self) {
            drop(self.control.take());
            self.thread.take().unwrap().join().unwrap();
        }
    }

    /// Långa pauser: det som händer i testet beror inte på att något startas om.
    const SLOW: Pace = Pace { soon: LONG, seldom: LONG };

    /// En fil som ett kommando skriver en rad i varje gång det körs.
    struct Tally(PathBuf);

    impl Tally {
        fn new() -> Self {
            static NUMBER: AtomicU32 = AtomicU32::new(0);
            let name =
                format!("topbar-agents-{}-{}", std::process::id(), NUMBER.fetch_add(1, Ordering::Relaxed));
            Self(env::temp_dir().join(name))
        }

        fn count(&self) -> usize {
            fs::read_to_string(&self.0).unwrap_or_default().lines().count()
        }

        fn wait_for(&self, count: usize) {
            let started = Instant::now();
            while self.count() < count {
                assert!(started.elapsed() < LONG, "kördes bara {} gånger", self.count());
                thread::sleep(Duration::from_millis(2));
            }
        }
    }

    impl Drop for Tally {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    #[test]
    fn reads_the_numbers_and_only_the_numbers() {
        let line = br#"{"waiting": 1, "working": 3, "subagents": 2, "done": 4, "failed": 5}"#;
        let all = Agents { waiting: 1, working: 3, subagents: 2, done: 4, failed: 5 };
        assert_eq!(parse(line), Some(Some(all)));
        assert_eq!(parse(b" {\"working\": 3, \"new\": {\"a\": [1]}}\r"), Some(working(3)));
        assert_eq!(parse(b"{}"), Some(Some(Agents::default())));
        assert_eq!(parse(b"null"), Some(None));
        assert_eq!(parse(b"{\"working\": 4294967295}"), Some(working(u32::MAX)));
        for odd in [
            "",
            "3",
            "nullnull",
            "[1, 2, 3, 4, 5]",
            "{\"working\": -1}",
            "{\"working\": 1.5}",
            "{\"working\": \"3\"}",
            "{\"working\": true}",
            "{\"working\": 4294967296}",
            "{\"working\": 1e99}",
            "{\"working\": 3",
            "{\"working\": 3} {\"working\": 4}",
            "error: unknown command 'agents'",
        ] {
            assert_eq!(parse(odd.as_bytes()), None, "{odd}");
        }
        assert_eq!(parse(b"{\"working\": \xff}"), None);
    }

    #[test]
    fn lines_can_come_in_pieces_and_never_grow_without_end() {
        let mut lines = Lines::default();
        let mut feed = |bytes: &[u8]| {
            let mut found = Vec::new();
            lines.feed(bytes, |line| found.push(line.map(|line| String::from_utf8(line.to_vec()).unwrap())));
            assert!(lines.line.len() <= LINE_LIMIT);
            found
        };
        let line = |text: &str| Some(text.to_owned());
        assert_eq!(feed(b"ab"), []);
        assert_eq!(feed(b"c\n\n \nde\nf"), [line("abc"), line("de")]);
        assert_eq!(feed(b"\n"), [line("f")]);
        for _ in 0..5 {
            assert_eq!(feed(&[b'x'; 1000]), []);
        }
        assert_eq!(feed(b"slut\nny\n"), [None, line("ny")]);
        let full = "x".repeat(LINE_LIMIT);
        assert_eq!(feed(format!("{full}\n{full}x\n").as_bytes()), [line(&full), None]);
    }

    #[test]
    fn tries_soon_and_then_more_and_more_seldom() {
        let mut pause = None;
        let pauses: Vec<_> = (0..8)
            .map(|_| {
                pause = Some(PACE.next(pause, true));
                pause.unwrap().as_secs()
            })
            .collect();
        assert_eq!(pauses, [1, 2, 4, 8, 16, 32, 60, 60]);
        // Har det aldrig fungerat är det ingen brådska.
        assert_eq!(PACE.next(None, false), PACE.seldom);
        assert_eq!(PACE.next(Some(PACE.soon), false), PACE.seldom);
    }

    #[test]
    fn follows_what_the_command_prints_until_it_ends() {
        let tally = Tally::new();
        // Raderna kommer en i taget: nästa skrivs först när testet har sett den förra.
        let line = format!(
            r#"next() {{ until [ -s "{0}" ] && [ "$(wc -l < "{0}")" -ge $1 ]; do sleep 0.01; done; }}
            echo '{{"working": 1}}'; next 1; echo null; next 2
            echo '{{"working": 2}}'; next 3; echo skräp; next 4; echo '{{"working": 3}}'; next 5"#,
            tally.0.display()
        );
        let rig = Rig::new(&line, SLOW);
        let go_on = |count: usize| fs::write(&tally.0, "x\n".repeat(count)).unwrap();
        for (count, expected) in [working(1), None, working(2), None, working(3)].into_iter().enumerate() {
            assert_eq!(rig.next(), expected);
            go_on(count + 1);
        }
        // Kommandot är slut, och då är antalen inte längre att lita på.
        assert_eq!(rig.next(), None);
    }

    #[test]
    fn only_the_last_of_many_lines_matters_and_repeats_are_silent() {
        let rig = Rig::new(r#"echo '{"working": 2}'; echo '{"working": 2}'; exec sleep 1000"#, SLOW);
        assert_eq!(rig.next(), working(2));
        assert_eq!(rig.next_within(QUIET), None);
    }

    #[test]
    fn missing_and_old_versions_are_left_alone() {
        for command in ["/finns/inte/ttymux ctl agents --follow", "echo 'unknown command' >&2; exit 2"] {
            let tally = Tally::new();
            let line = format!("echo x >> '{}'; {command}", tally.0.display());
            let rig = Rig::new(&line, Pace { soon: Duration::from_millis(1), seldom: LONG });
            assert_eq!(rig.next(), None);
            tally.wait_for(1);
            assert_eq!(rig.next_within(QUIET), None);
            assert_eq!(tally.count(), 1, "{command}");
            // Den som läser om inställningarna vill se om det går nu.
            rig.set(&line);
            tally.wait_for(2);
        }
    }

    #[test]
    fn starts_again_when_something_that_worked_ends() {
        let tally = Tally::new();
        let line = format!("echo x >> '{}'; echo '{{\"working\": 1}}'", tally.0.display());
        let rig = Rig::new(&line, Pace { soon: Duration::from_millis(1), seldom: Duration::from_millis(20) });
        for _ in 0..4 {
            assert_eq!(rig.next(), working(1));
            assert_eq!(rig.next(), None);
        }
        assert!(tally.count() >= 4);
    }

    #[test]
    fn a_new_command_counts_at_once() {
        let rig = Rig::new("echo '{\"working\": 1}'; exec sleep 1000", SLOW);
        assert_eq!(rig.next(), working(1));
        // Samma igen: den som går bra får vara i fred.
        rig.set("echo '{\"working\": 1}'; exec sleep 1000");
        assert_eq!(rig.next_within(QUIET), None);
        rig.set("echo '{\"working\": 2}'; exec sleep 1000");
        assert_eq!(rig.next(), None);
        assert_eq!(rig.next(), working(2));
        rig.set(" ");
        assert_eq!(rig.next(), None);
        assert_eq!(rig.next_within(QUIET), None);
        rig.set("echo '{\"working\": 3}'");
        assert_eq!(rig.next(), working(3));
    }

    #[test]
    fn the_old_command_is_gone_after_a_reload() {
        let rig = Rig::new("echo \"{\\\"working\\\": $$}\"; sleep 1000 & wait", SLOW);
        let pid = rig.next().unwrap().working;
        let process = PathBuf::from(format!("/proc/{pid}"));
        assert!(process.exists());
        rig.set("");
        assert_eq!(rig.next(), None);
        assert!(!process.exists());
    }

    #[test]
    fn a_window_is_a_number_and_nothing_else() {
        assert_eq!(window_pid("1234\n"), Some(1234));
        for odd in ["", "\n", "0", "-1", "+5", "12 34", "12\n34", "0x12", "4294967296", "12; reboot", "١٢"]
        {
            assert_eq!(window_pid(odd), None, "{odd}");
        }
    }

    #[test]
    fn a_click_focuses_the_window_that_was_printed() {
        let visit = |command: &str| {
            let (tx, rx) = mpsc::channel();
            let visit = Visit::start(command, move |pid| {
                tx.send(pid).unwrap();
                Ok(())
            })
            .unwrap();
            let pid = rx.recv_timeout(LONG).ok();
            visit.thread.join().unwrap();
            pid
        };
        assert_eq!(visit("echo 1234"), Some(1234));
        // Ingen väntade, men fönstret ska fram ändå.
        assert_eq!(visit("echo 1234; exit 1"), Some(1234));
        assert_eq!(visit("exit 1"), None);
        assert_eq!(visit("echo hej"), None);
    }

    #[test]
    fn a_click_can_be_called_off() {
        let Visit { thread, _bell } = Visit::start("sleep 1000", |_| panic!("inget fönster")).unwrap();
        assert!(!thread.is_finished());
        drop(_bell);
        thread.join().unwrap();
    }
}

//! Vem som har GPU:n i Imagines proxy, och vad som väntar.
//!
//! Frågar proxyns samordnare `{"status":true}`. Den svarar bara med fasta ord och tal, loggar inte
//! frågan och ger den ingen plats i kön.

use super::Changes;
use crate::state::{Holder, Kind, Queue, Update};
use calloop::channel::Sender;
use serde::Deserialize;
use std::{
    env,
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const POLL: Duration = Duration::from_secs(1);
/// När proxyn är av eller inte svarar räcker det att fråga mer sällan.
const IDLE_POLL: Duration = Duration::from_secs(5);
const ANSWER_WAIT: Duration = Duration::from_secs(3);
const ANSWER_LIMIT: usize = 65536;

pub fn run(updates: &Sender<Update>) {
    let path = socket_path();
    let mut changes = Changes::new();
    loop {
        let started = Instant::now();
        let queue = ask(&path, ANSWER_WAIT);
        let resting = matches!(queue.holder, Holder::Off | Holder::Unavailable);
        if !changes.send(updates, queue, Update::Queue) {
            return;
        }
        thread::sleep(if resting { IDLE_POLL } else { POLL }.saturating_sub(started.elapsed()));
    }
}

/// Samma förval och variabler som Imagines startskript.
fn socket_path() -> PathBuf {
    let set = |name| env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    set("ST_PROXY_COORDINATOR_SOCKET").or_else(|| set("IMAGINE_COORDINATOR_SOCKET")).unwrap_or_else(|| {
        // SAFETY: getuid kan inte misslyckas.
        let runtime = set("XDG_RUNTIME_DIR")
            .unwrap_or_else(|| format!("/run/user/{}", unsafe { libc::getuid() }).into());
        runtime.join("imagine/gpu.sock")
    })
}

fn ask(path: &Path, wait: Duration) -> Queue {
    match UnixStream::connect(path) {
        Ok(stream) => {
            let answer = exchange(stream, wait).ok();
            answer.and_then(|line| parse(&line)).unwrap_or(Queue::plain(Holder::Unavailable))
        }
        // Ingen sockel, eller en som en död proxy har lämnat efter sig.
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => {
            Queue::plain(Holder::Off)
        }
        Err(_) => Queue::plain(Holder::Unavailable),
    }
}

fn exchange(mut stream: UnixStream, wait: Duration) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + wait;
    stream.set_write_timeout(Some(wait))?;
    stream.write_all(b"{\"status\":true}\n")?;
    let mut answer = Vec::new();
    let mut chunk = [0; 4096];
    while !answer.ends_with(b"\n") {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || answer.len() >= ANSWER_LIMIT {
            return Err(io::ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(left))?;
        match stream.read(&mut chunk)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => answer.extend_from_slice(&chunk[..n]),
        }
    }
    Ok(answer)
}

#[derive(Deserialize)]
struct Answer {
    state: String,
    age_seconds: u64,
    stalled: bool,
    waiting: u64,
    next: Vec<Run>,
}

#[derive(Deserialize)]
struct Run {
    kind: String,
    count: u64,
}

/// Ett svar med kända ord, annars `None`.
fn parse(line: &[u8]) -> Option<Queue> {
    let answer: Answer = serde_json::from_slice(line).ok()?;
    let kind = |word: &str| match word {
        "imagine" => Some(Kind::Imagine),
        "comfy" => Some(Kind::Comfy),
        "llm" => Some(Kind::Llm),
        _ => None,
    };
    let holder = match answer.state.as_str() {
        "free" => Holder::Free,
        "loading_llm" => Holder::LoadingLlm,
        "unloading_llm" => Holder::UnloadingLlm,
        "switching" => Holder::Switching,
        "failed" => Holder::Failed,
        "stopped" => Holder::Stopped,
        "unavailable" => Holder::Unavailable,
        word => match word.strip_suffix("_idle") {
            Some(word) => Holder::Idle(kind(word)?),
            None => Holder::Busy(kind(word)?),
        },
    };
    let next = answer.next.iter().map(|run| Some((kind(&run.kind)?, run.count))).collect::<Option<_>>()?;
    Some(Queue { holder, age: answer.age_seconds, stalled: answer.stalled, waiting: answer.waiting, next })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::BufRead, io::BufReader, os::unix::net::UnixListener};

    const LLM: &str = r#"{"state":"llm","age_seconds":12,"stalled":false,"waiting":3,"next":[{"kind":"comfy","count":1},{"kind":"imagine","count":2}]}"#;

    #[test]
    fn reads_a_full_answer() {
        let queue = parse(LLM.as_bytes()).unwrap();
        assert_eq!(queue.holder, Holder::Busy(Kind::Llm));
        assert_eq!((queue.age, queue.waiting), (12, 3));
        assert_eq!(queue.next, vec![(Kind::Comfy, 1), (Kind::Imagine, 2)]);
    }

    #[test]
    fn unknown_words_are_refused() {
        for (from, to) in [("llm", "dans"), ("llm", "off"), ("comfy", "dans"), ("12", "-1"), ("false", "0")] {
            assert_eq!(parse(LLM.replacen(from, to, 1).as_bytes()), None, "{to}");
        }
    }

    #[test]
    fn asks_over_the_socket_and_notices_when_it_is_gone() {
        let path = env::temp_dir().join(format!("topbar-queue-{}.sock", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut question = String::new();
            BufReader::new(stream.try_clone().unwrap()).read_line(&mut question).unwrap();
            // Svaret kommer i två bitar.
            let (first, last) = LLM.split_at(20);
            stream.write_all(first.as_bytes()).unwrap();
            thread::sleep(Duration::from_millis(30));
            stream.write_all(format!("{last}\n").as_bytes()).unwrap();
            // Nästa fråga får inget svar alls.
            let silent = listener.accept().unwrap();
            thread::sleep(Duration::from_millis(200));
            drop(silent);
            question
        });
        assert_eq!(ask(&path, ANSWER_WAIT).holder, Holder::Busy(Kind::Llm));
        assert_eq!(ask(&path, Duration::from_millis(50)).holder, Holder::Unavailable);
        assert_eq!(server.join().unwrap(), "{\"status\":true}\n");
        // Sockelfilen ligger kvar men ingen lyssnar.
        assert_eq!(ask(&path, ANSWER_WAIT).holder, Holder::Off);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(ask(&path, ANSWER_WAIT).holder, Holder::Off);
    }
}

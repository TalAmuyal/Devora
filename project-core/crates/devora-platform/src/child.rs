//! A child process that can be stopped or time out: its spawn in a process group of its own, its output's readers, and
//! killing the whole group, which takes what the child started with it.
//!
//! The group is killed only while the child is unreaped: until then its process ID, which is the group's, can't have
//! gone to anyone else, and reaping it and forgetting it happen under one lock, so no kill can come after.

use std::io::{self, BufRead, BufReader, Read};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::clock::MonotonicClock;

/// How often a run looks whether its child has exited, or has to be stopped.
const POLL: Duration = Duration::from_millis(50);
/// How long the readers of a run that was stopped or timed out may take to finish, once its group is killed: a process
/// that left the group can hold the pipes open past it.
const READERS_GRACE: Duration = Duration::from_secs(1);
/// How much of a collected stream a run keeps, from its end, so that a chatty child can't grow it without end.
pub const COLLECTED_LIMIT: usize = 64 * 1024;

/// What becomes of one of the child's output streams.
pub enum Stream {
    /// Discarded (`/dev/null`).
    Ignored,
    /// Kept, its last `COLLECTED_LIMIT` bytes, in `Ended`.
    Collected,
    /// Each line handed over as it's read, from the stream's reader thread.
    Lines(Arc<dyn Fn(String) + Send + Sync>),
}

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    Exited(ExitStatus),
    /// Its stop was requested.
    Stopped,
    TimedOut,
}

/// A run that ended, with what its `Collected` streams kept (empty for the others).
#[derive(Debug)]
pub struct Ended {
    pub how: How,
    pub stdout: String,
    pub stderr: String,
}

/// A run's time limit, on `clock`.
pub struct Timeout<'a> {
    pub after: Duration,
    pub clock: &'a dyn MonotonicClock,
}

/// The process group of a run, which can be killed from another thread while the run waits.
#[derive(Clone)]
pub struct ProcessGroup {
    leader: Arc<Mutex<Option<Child>>>,
}

impl ProcessGroup {
    /// Kills the whole group, if its leader hasn't been reaped yet; after that, it does nothing.
    pub fn kill(&self) {
        if let Ok(mut leader) = self.leader.lock() {
            if let Some(child) = leader.as_mut() {
                kill_group(child);
            }
        }
    }
}

/// A child process running in a process group of its own.
pub struct ChildRun {
    group: ProcessGroup,
    readers: Vec<JoinHandle<()>>,
    stdout: Arc<Mutex<Vec<u8>>>,
    stderr: Arc<Mutex<Vec<u8>>>,
}

impl ChildRun {
    /// Spawns `command` with no input, in a process group of its own, its output streams as given.
    pub fn spawn(command: &mut Command, stdout: Stream, stderr: Stream) -> io::Result<ChildRun> {
        command.stdin(Stdio::null());
        Self::start(command, stdout, stderr).map(|(run, _)| run)
    }

    /// [`Self::spawn`] with the child's input piped, handed back beside the run: dropping it ends the child's input.
    pub fn spawn_with_input(
        command: &mut Command,
        stdout: Stream,
        stderr: Stream,
    ) -> io::Result<(ChildRun, ChildStdin)> {
        command.stdin(Stdio::piped());
        let (run, input) = Self::start(command, stdout, stderr)?;
        match input {
            Some(input) => Ok((run, input)),
            None => {
                run.end();
                Err(io::Error::other("the child's input isn't piped"))
            }
        }
    }

    fn start(
        command: &mut Command,
        stdout: Stream,
        stderr: Stream,
    ) -> io::Result<(ChildRun, Option<ChildStdin>)> {
        command
            .stdout(stdio(&stdout))
            .stderr(stdio(&stderr))
            .process_group(0);
        let mut child = command.spawn()?;
        let input = child.stdin.take();
        let kept = (
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(Mutex::new(Vec::new())),
        );
        let mut readers = Vec::new();
        if let Some(pipe) = child.stdout.take() {
            readers.push(read(Box::new(pipe), stdout, kept.0.clone()));
        }
        if let Some(pipe) = child.stderr.take() {
            readers.push(read(Box::new(pipe), stderr, kept.1.clone()));
        }
        let run = ChildRun {
            group: ProcessGroup {
                leader: Arc::new(Mutex::new(Some(child))),
            },
            readers,
            stdout: kept.0,
            stderr: kept.1,
        };
        Ok((run, input))
    }

    /// The run's process group, to kill it from elsewhere at once, rather than at the run's next look at `stop`.
    pub fn group(&self) -> ProcessGroup {
        self.group.clone()
    }

    /// Waits until the child exits, `stop` is set or `timeout` passes; a stop or a timeout kills the group. Either way
    /// the child is reaped, and its output read to the end before it returns, with two exceptions, which leave the
    /// readers to end by themselves when the pipes close:
    /// - After the exit, a process the child left in the background can hold the pipes open for as long as it lives,
    ///   so a stop or the timeout still ends the wait (`Stopped`, `TimedOut`), killing nothing: the group's leader is
    ///   reaped, and its ID may have gone to someone else.
    /// - After a kill, the readers get `READERS_GRACE`, for a process that left the group.
    ///
    /// An error reading the clock kills the group too; an error waiting for the child doesn't, since the child may have
    /// been reaped.
    pub fn wait(self, stop: &AtomicBool, timeout: Option<Timeout>) -> io::Result<Ended> {
        let started = match &timeout {
            Some(timeout) => Some(self.now(timeout.clock)?),
            None => None,
        };
        let how = loop {
            if stop.load(Ordering::Acquire) {
                self.end();
                break How::Stopped;
            }
            if let (Some(timeout), Some(started)) = (&timeout, started) {
                let now = self.now(timeout.clock)?;
                if now.saturating_sub(started) >= timeout.after {
                    self.end();
                    break How::TimedOut;
                }
            }
            if let Some(status) = self.reaped()? {
                break How::Exited(status);
            }
            thread::sleep(POLL);
        };
        let killed = Instant::now();
        let mut how = how;
        while !self.readers.iter().all(JoinHandle::is_finished) {
            if let How::Exited(_) = how {
                if stop.load(Ordering::Acquire) {
                    how = How::Stopped;
                    break;
                }
                if let (Some(timeout), Some(started)) = (&timeout, started) {
                    if self.now(timeout.clock)?.saturating_sub(started) >= timeout.after {
                        how = How::TimedOut;
                        break;
                    }
                }
            } else if killed.elapsed() >= READERS_GRACE {
                break;
            }
            thread::sleep(POLL);
        }
        let text = |kept: &Mutex<Vec<u8>>| {
            String::from_utf8_lossy(&kept.lock().unwrap_or_else(|e| e.into_inner())).into_owned()
        };
        Ok(Ended {
            how,
            stdout: text(&self.stdout),
            stderr: text(&self.stderr),
        })
    }

    /// The clock's time; failing to read it ends the run, since its time limit can't be kept.
    fn now(&self, clock: &dyn MonotonicClock) -> io::Result<Duration> {
        clock.now().map_err(|error| {
            self.end();
            io::Error::other(format!("its clock failed: {error}"))
        })
    }

    /// The child's exit status once it has exited, which reaps it; an error leaves it forgotten, unkilled.
    fn reaped(&self) -> io::Result<Option<ExitStatus>> {
        let mut leader = self.group.leader.lock().unwrap_or_else(|e| e.into_inner());
        let Some(child) = leader.as_mut() else {
            return Err(io::Error::other("the child was already reaped"));
        };
        match child.try_wait() {
            Ok(Some(status)) => {
                *leader = None;
                Ok(Some(status))
            }
            Ok(None) => Ok(None),
            Err(error) => {
                *leader = None;
                Err(error)
            }
        }
    }

    /// Kills the group and reaps the child.
    fn end(&self) {
        let mut leader = self.group.leader.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut child) = leader.take() {
            kill_group(&mut child);
            let _ = child.wait();
        }
    }
}

fn stdio(stream: &Stream) -> Stdio {
    match stream {
        Stream::Ignored => Stdio::null(),
        Stream::Collected | Stream::Lines(_) => Stdio::piped(),
    }
}

/// Reads a stream to its end on a thread of its own, keeping what `Collected` keeps in `kept`.
fn read(
    mut pipe: Box<dyn Read + Send>,
    stream: Stream,
    kept: Arc<Mutex<Vec<u8>>>,
) -> JoinHandle<()> {
    thread::spawn(move || match stream {
        Stream::Ignored => {}
        Stream::Lines(line) => {
            for text in BufReader::new(pipe).lines() {
                match text {
                    Ok(text) => line(text),
                    Err(_) => break,
                }
            }
        }
        Stream::Collected => {
            let mut buffer = [0u8; 8192];
            loop {
                match pipe.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
                        kept.extend_from_slice(&buffer[..read]);
                        if kept.len() > COLLECTED_LIMIT {
                            let excess = kept.len() - COLLECTED_LIMIT;
                            kept.drain(..excess);
                        }
                    }
                }
            }
        }
    })
}

/// Kills the child's whole group, then the child itself, should it have left the group.
fn kill_group(child: &mut Child) {
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        // SAFETY: `kill` has no memory-safety preconditions; a negative pid names the process group, which is the
        // unreaped child's own.
        unsafe { libc::kill(-pid, libc::SIGKILL) };
    }
    let _ = child.kill();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn sh(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    fn alive(pid: i32) -> bool {
        // SAFETY: signal 0 only checks that the process exists.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    /// A clock the test moves.
    struct FakeClock(AtomicU64);

    impl MonotonicClock for FakeClock {
        fn now(&self) -> io::Result<Duration> {
            Ok(Duration::from_millis(self.0.load(Ordering::SeqCst)))
        }
    }

    #[test]
    fn an_exit_is_reported_with_its_output_read_to_the_end() {
        // More than a pipe's buffer, so the child blocks until it's read, and the run must read while it waits.
        let run = ChildRun::spawn(
            &mut sh("i=0; while [ $i -lt 20000 ]; do echo line-$i; i=$((i+1)); done; echo done >&2; exit 3"),
            Stream::Collected,
            Stream::Collected,
        )
        .unwrap();
        let ended = run.wait(&AtomicBool::new(false), None).unwrap();
        assert_eq!(ended.how, How::Exited(ended_with(3)));
        assert!(
            ended.stdout.ends_with("line-19999\n"),
            "{}",
            &ended.stdout[ended.stdout.len() - 40..]
        );
        assert_eq!(
            ended.stdout.len(),
            COLLECTED_LIMIT,
            "what's kept is bounded"
        );
        assert_eq!(ended.stderr, "done\n");
    }

    #[test]
    fn every_line_reaches_the_handler() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let seen = lines.clone();
        let run = ChildRun::spawn(
            &mut sh("i=0; while [ $i -lt 5000 ]; do echo line-$i; i=$((i+1)); done"),
            Stream::Lines(Arc::new(move |line| seen.lock().unwrap().push(line))),
            Stream::Ignored,
        )
        .unwrap();
        let ended = run.wait(&AtomicBool::new(false), None).unwrap();
        assert!(matches!(ended.how, How::Exited(status) if status.success()));
        let lines = lines.lock().unwrap();
        assert_eq!(lines.len(), 5000);
        assert_eq!(lines[4999], "line-4999");
    }

    #[test]
    fn a_child_with_input_reads_what_is_written_and_ends_when_it_is_dropped() {
        let (run, mut input) =
            ChildRun::spawn_with_input(&mut sh("cat"), Stream::Collected, Stream::Ignored).unwrap();
        use std::io::Write;
        input.write_all(b"one\ntwo\n").unwrap();
        drop(input);
        let ended = run.wait(&AtomicBool::new(false), None).unwrap();
        assert!(matches!(ended.how, How::Exited(status) if status.success()));
        assert_eq!(ended.stdout, "one\ntwo\n");
    }

    #[test]
    fn a_stop_mid_output_kills_the_child_and_keeps_what_it_printed() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let seen = lines.clone();
        let run = ChildRun::spawn(
            &mut sh("echo before; sleep 30; echo after"),
            Stream::Lines(Arc::new(move |line| seen.lock().unwrap().push(line))),
            Stream::Ignored,
        )
        .unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let waiting = {
            let stop = stop.clone();
            thread::spawn(move || run.wait(&stop, None))
        };
        while lines.lock().unwrap().is_empty() {
            thread::sleep(Duration::from_millis(10));
        }
        let asked = Instant::now();
        stop.store(true, Ordering::Release);
        let ended = waiting.join().unwrap().unwrap();
        assert_eq!(ended.how, How::Stopped);
        assert!(
            asked.elapsed() < Duration::from_secs(3),
            "the stop took {:?}",
            asked.elapsed()
        );
        assert_eq!(*lines.lock().unwrap(), ["before"]);
    }

    #[test]
    fn a_stop_kills_what_the_child_started_too() {
        // The grandchild holds the output pipe: unless it's killed with the child, reading to the end waits for it.
        let lines = Arc::new(Mutex::new(Vec::new()));
        let seen = lines.clone();
        let run = ChildRun::spawn(
            &mut sh("sleep 30 & echo $!; wait"),
            Stream::Lines(Arc::new(move |line| seen.lock().unwrap().push(line))),
            Stream::Ignored,
        )
        .unwrap();
        let group = run.group();
        let stop = AtomicBool::new(false);
        let waiting = thread::spawn(move || run.wait(&stop, None));
        let grandchild = loop {
            if let Some(pid) = lines.lock().unwrap().first() {
                break pid.parse::<i32>().unwrap();
            }
            thread::sleep(Duration::from_millis(10));
        };
        let asked = Instant::now();
        group.kill();
        let ended = waiting.join().unwrap().unwrap();
        assert!(
            matches!(ended.how, How::Exited(status) if !status.success()),
            "{:?}",
            ended.how
        );
        assert!(
            asked.elapsed() < Duration::from_secs(3),
            "the kill took {:?}",
            asked.elapsed()
        );
        assert!(
            !alive(grandchild),
            "the grandchild {grandchild} outlived the kill"
        );
    }

    #[test]
    fn a_stop_ends_the_wait_for_output_a_background_process_holds_after_the_exit() {
        // `sh` exits at once, but the `sleep` it leaves holds the output pipe for 30 s: only the stop ends the wait.
        let lines = Arc::new(Mutex::new(Vec::new()));
        let seen = lines.clone();
        let run = ChildRun::spawn(
            &mut sh("sleep 30 & echo $$ $!"),
            Stream::Lines(Arc::new(move |line| seen.lock().unwrap().push(line))),
            Stream::Ignored,
        )
        .unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let waiting = {
            let stop = stop.clone();
            thread::spawn(move || run.wait(&stop, None))
        };
        let (shell, background) = loop {
            if let Some(line) = lines.lock().unwrap().first() {
                let (shell, background) = line.split_once(' ').unwrap();
                break (
                    shell.parse::<i32>().unwrap(),
                    background.parse::<i32>().unwrap(),
                );
            }
            thread::sleep(Duration::from_millis(10));
        };
        // Once the run has reaped the shell, which exits at once, the wait is on the pipe alone.
        while alive(shell) {
            thread::sleep(Duration::from_millis(10));
        }
        let asked = Instant::now();
        stop.store(true, Ordering::Release);
        let ended = waiting.join().unwrap().unwrap();
        assert_eq!(ended.how, How::Stopped);
        assert!(
            asked.elapsed() < Duration::from_secs(3),
            "the stop took {:?}",
            asked.elapsed()
        );
        assert!(
            alive(background),
            "nothing is killed once the child is reaped"
        );
        // SAFETY: the test's own background process, which it ends.
        unsafe { libc::kill(background, libc::SIGKILL) };
    }

    #[test]
    fn a_run_past_its_time_limit_is_killed() {
        let clock = FakeClock(AtomicU64::new(0));
        let run = ChildRun::spawn(
            &mut sh("echo started >&2; sleep 30"),
            Stream::Ignored,
            Stream::Collected,
        )
        .unwrap();
        let ended = thread::scope(|scope| {
            let waiting = scope.spawn(|| {
                run.wait(
                    &AtomicBool::new(false),
                    Some(Timeout {
                        after: Duration::from_secs(60),
                        clock: &clock,
                    }),
                )
            });
            thread::sleep(Duration::from_millis(200));
            clock.0.store(60_000, Ordering::SeqCst);
            waiting.join().unwrap().unwrap()
        });
        assert_eq!(ended.how, How::TimedOut);
        assert_eq!(ended.stderr, "started\n");
    }

    #[test]
    fn the_group_is_not_killed_once_its_child_has_been_reaped() {
        let run = ChildRun::spawn(&mut sh("exit 0"), Stream::Ignored, Stream::Ignored).unwrap();
        let group = run.group();
        run.wait(&AtomicBool::new(false), None).unwrap();
        assert!(
            group.leader.lock().unwrap().is_none(),
            "the reaped child is forgotten, so nothing can be killed"
        );
        group.kill();
    }

    fn ended_with(code: i32) -> ExitStatus {
        use std::os::unix::process::ExitStatusExt;
        ExitStatus::from_raw(code << 8)
    }
}

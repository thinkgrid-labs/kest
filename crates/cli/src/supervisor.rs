//! Starts workers, and stops them when they take too long.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use kest_core::{BackendError, Description, ProjectRequest};

use crate::worker::{self, Request, Response, Verified, VerifyRequest};

/// Longest answer accepted from a worker, in bytes.
const MAX_RESPONSE: u64 = 512 << 20;

/// Runs the compiler. A trait so that tests can put a compiler of their own behind the command.
pub(crate) trait Engine {
    fn describe(&mut self, project: &ProjectRequest) -> Result<Description, BackendError>;
    fn verify(&mut self, request: VerifyRequest) -> Result<Verified, BackendError>;
}

/// What a command may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    /// For the whole command.
    pub(crate) timeout: Duration,
    /// For each worker, in MiB. Workers run one after another.
    pub(crate) memory: usize,
}

/// Runs the compiler in worker processes.
pub(crate) struct Workers {
    limits: Limits,
    /// Absent when the timeout is too long to represent, which is as good as none.
    deadline: Option<Instant>,
    /// Has answered only questions about configuration, so it can still take a project.
    idle: Option<Worker>,
}

impl Workers {
    pub(crate) fn new(limits: Limits) -> Self {
        Self { limits, deadline: Instant::now().checked_add(limits.timeout), idle: None }
    }

    fn take(&mut self) -> Result<Worker, BackendError> {
        // A run goes on after a project that failed, and must not start a compiler for each of the others in vain.
        if self.deadline.is_some_and(|deadline| deadline <= Instant::now()) {
            return Err(too_late(self.limits));
        }
        if let Some(worker) = self.idle.take() {
            return Ok(worker);
        }
        let program = std::env::current_exe().map_err(|error| unavailable(&error))?;
        let mut command = Command::new(program);
        command.arg(worker::COMMAND).arg(self.limits.memory.to_string());
        Worker::start(command)
    }
}

fn unavailable(error: &std::io::Error) -> BackendError {
    BackendError::Unavailable(format!("cannot start a worker process: {error}"))
}

impl Engine for Workers {
    fn describe(&mut self, project: &ProjectRequest) -> Result<Description, BackendError> {
        let mut worker = self.take()?;
        match worker.ask(&Request::Describe(project.clone()), self.limits, self.deadline)? {
            Response::Described(description) => {
                self.idle = Some(worker);
                Ok(description)
            }
            Response::Failed(error) => Err(error),
            Response::Verified(_) => Err(confused()),
        }
    }

    fn verify(&mut self, request: VerifyRequest) -> Result<Verified, BackendError> {
        // The worker ends here, which returns the memory of the project it loaded.
        let mut worker = self.take()?;
        match worker.ask(&Request::Verify(Box::new(request)), self.limits, self.deadline)? {
            Response::Verified(verified) => Ok(*verified),
            Response::Failed(error) => Err(error),
            Response::Described(_) => Err(confused()),
        }
    }
}

fn too_late(limits: Limits) -> BackendError {
    BackendError::LimitExceeded(format!(
        "not finished after {} s; raise the limit with `--timeout <seconds>` if the project needs longer",
        limits.timeout.as_secs()
    ))
}

fn confused() -> BackendError {
    BackendError::Failed("a worker process gave an answer to another question".to_owned())
}

/// One worker process. It is stopped when this is dropped.
struct Worker {
    child: Child,
    /// Kept open: a worker ends itself when its input closes, so none outlives this process.
    requests: ChildStdin,
    responses: Receiver<std::io::Result<String>>,
}

impl Worker {
    fn start(mut command: Command) -> Result<Self, BackendError> {
        let mut child =
            command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|error| unavailable(&error))?;
        let (Some(requests), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(BackendError::Unavailable("a worker process has no pipes".to_owned()));
        };
        let (sender, responses) = mpsc::channel();
        std::thread::spawn(move || {
            let mut output = BufReader::new(output);
            loop {
                let mut line = String::new();
                let read = output.by_ref().take(MAX_RESPONSE).read_line(&mut line);
                let done = !matches!(read, Ok(length) if length > 0);
                if sender.send(read.map(|_| line)).is_err() || done {
                    break;
                }
            }
        });
        Ok(Self { child, requests, responses })
    }

    fn ask(&mut self, request: &Request, limits: Limits, deadline: Option<Instant>) -> Result<Response, BackendError> {
        let mut line = serde_json::to_string(request)
            .map_err(|error| BackendError::Failed(format!("cannot write a request: {error}")))?;
        line.push('\n');
        // A worker that is already gone is explained by how it ended, below.
        let sent = self.requests.write_all(line.as_bytes()).and_then(|()| self.requests.flush());
        let left = deadline.map_or(limits.timeout, |deadline| deadline.saturating_duration_since(Instant::now()));
        match self.responses.recv_timeout(left) {
            Ok(Ok(answer)) if sent.is_ok() && answer.ends_with('\n') => serde_json::from_str(&answer)
                .map_err(|error| BackendError::Failed(format!("a worker process gave an invalid answer: {error}"))),
            Err(RecvTimeoutError::Timeout) => Err(too_late(limits)),
            _ => Err(self.how_it_ended(limits)),
        }
    }

    fn how_it_ended(&mut self, limits: Limits) -> BackendError {
        // Its output has closed, so it is ending. One that is not is stopped.
        let mut status = None;
        for _ in 0..100 {
            status = self.child.try_wait().ok().flatten();
            if status.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let code = status.as_ref().and_then(ExitStatus::code).and_then(|code| u8::try_from(code).ok());
        match (code, status) {
            (Some(worker::EXIT_MEMORY), _) => BackendError::LimitExceeded(format!(
                "more than {} MiB of memory used; raise the limit with `--memory <MiB>` if the project needs more",
                limits.memory
            )),
            (Some(worker::EXIT_UNMEASURED), _) => {
                BackendError::Unavailable("memory use cannot be measured here, so no limit can be enforced".to_owned())
            }
            (_, Some(status)) => BackendError::Failed(format!("the compiler process ended early ({status})")),
            (_, None) => BackendError::Failed("the compiler process stopped answering".to_owned()),
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // It may have ended already. Waiting keeps no dead process behind.
        let _already_gone = self.child.kill();
        let _already_reaped = self.child.wait();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Asks a stand-in worker that runs `script`.
    fn ask(script: &str) -> Result<Response, BackendError> {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        let limits = Limits { timeout: Duration::from_millis(1500), memory: 64 };
        let request = Request::Describe(ProjectRequest {
            working_directory: "/".into(),
            config_file: "/tsconfig.json".into(),
            mode: kest_core::Mode::Enforced,
            mounts: vec![],
            masked: vec![],
            type_tests: vec![],
        });
        Worker::start(command)?.ask(&request, limits, Instant::now().checked_add(limits.timeout))
    }

    #[test]
    fn a_worker_that_ends_without_an_answer_is_an_error() {
        for script in
            ["exit 0", "exit 1", "kill -SEGV $$", "kill -KILL $$", "read x; exit 0", "printf '{\"Described\"'"]
        {
            assert!(matches!(ask(script), Err(BackendError::Failed(_))), "{script}");
        }
        assert!(matches!(ask("read x; exit 86"), Err(BackendError::LimitExceeded(why)) if why.contains("64 MiB")));
        assert!(matches!(ask("exit 87"), Err(BackendError::Unavailable(_))));
    }

    #[test]
    fn nonsense_is_an_error() {
        for script in ["read x; echo", "read x; echo passed", "read x; echo '{\"Verified\":{}}'", "read x; cat /bin/sh"]
        {
            assert!(matches!(ask(script), Err(BackendError::Failed(_))), "{script}");
        }
    }

    #[test]
    fn a_worker_that_hangs_is_stopped() {
        let started = Instant::now();
        assert!(matches!(ask("exec sleep 600"), Err(BackendError::LimitExceeded(why)) if why.contains("--timeout")));
        // A worker that is not stopped would be waited for. The bound leaves room for a busy machine.
        assert!(started.elapsed() < Duration::from_secs(120));
    }
}

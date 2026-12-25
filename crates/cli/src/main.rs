//! Command-line entry point.

mod args;
mod commit;
mod coverage;
mod explain;
mod init;
mod project;
mod run;
mod supervisor;
mod worker;

use std::process::ExitCode;

// The allocator of musl costs the compiler up to three times the CPU time. Elsewhere the system's is as good.
#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: mimalloc_safe::MiMalloc = mimalloc_safe::MiMalloc;

/// Type checking recurses deeply on nested types; the compiler's own command line uses the same size. It is reserved
/// address space, not memory in use.
const WORKER_STACK: usize = 512 << 20;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|name| name == worker::COMMAND) {
        let limit = args.next().and_then(|limit| limit.to_str()?.parse().ok());
        let Some(limit) = limit else { return ExitCode::from(run::EXIT_USAGE) };
        let spawned = std::thread::Builder::new().stack_size(WORKER_STACK).spawn(move || worker::main(limit));
        return spawned.ok().and_then(|thread| thread.join().ok()).unwrap_or(ExitCode::from(run::EXIT_NO_VERDICT));
    }
    // A panic ends the process with a code of its own; it must not look like a verdict.
    std::panic::catch_unwind(run::main).unwrap_or(ExitCode::from(run::EXIT_NO_VERDICT))
}

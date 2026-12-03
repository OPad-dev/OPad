use anyhow::{bail, Result};
use opad_ipc::{send_request, IpcRequest, IpcResponse, IpcStream};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

/// How a command ended, as the process exit code. 0 is success and 2 is
/// clap's own, for a command line it could not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fault {
    /// Anything that went wrong and is not one of the others
    Failed = 1,
    /// The OPad service (opad-daemon) is not running or did not answer
    ServiceUnavailable = 3,
    /// The service or the pad said no: mid-map, an invalid value, a pad that
    /// is waiting for a decision
    Rejected = 4,
    /// The command needs a pad and none is connected
    NoPad = 5,
}

impl Fault {
    /// The `kind` of a `--json` error
    pub(crate) fn name(self) -> &'static str {
        match self {
            Fault::Failed => "failed",
            Fault::ServiceUnavailable => "service_unavailable",
            Fault::Rejected => "rejected",
            Fault::NoPad => "no_pad",
        }
    }
}

/// An error that carries its exit code
#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) fault: Fault,
    pub(crate) message: String,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

pub(crate) fn rejected(message: impl Into<String>) -> anyhow::Error {
    Failure {
        fault: Fault::Rejected,
        message: message.into(),
    }
    .into()
}

pub(crate) fn fault_of(error: &anyhow::Error) -> Fault {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<Failure>())
        .map_or(Fault::Failed, |f| f.fault)
}

/// Why a command that needs the pad was refused. Without a pad that is the
/// reason whatever words the service used, so the service is asked instead
/// of its message being read.
/// A reply other than the one asked for: a refusal keeps its exit code
/// (rejected 4, no pad 5) instead of reading as success or a plain failure
/// (D6-05)
pub(crate) async fn not_ok(stream: &mut IpcStream, resp: IpcResponse) -> anyhow::Error {
    match resp {
        IpcResponse::OperationRejected { reason } | IpcResponse::OperationDeferred { reason } => {
            rejected(reason)
        }
        IpcResponse::Error(e) => refusal(stream, Fault::Failed, e).await,
        other => anyhow::anyhow!("Unexpected response from daemon: {other:?}"),
    }
}

pub(crate) async fn refusal(
    stream: &mut IpcStream,
    fault: Fault,
    message: String,
) -> anyhow::Error {
    let no_pad = matches!(
        send_request(stream, &IpcRequest::GetStatus).await,
        Ok(IpcResponse::Status {
            device_connected: false,
            ..
        })
    );
    Failure {
        fault: if no_pad { Fault::NoPad } else { fault },
        message,
    }
    .into()
}

/// `--json`: stdout carries one JSON result and nothing else
pub(crate) static JSON: AtomicBool = AtomicBool::new(false);

pub(crate) fn json_mode() -> bool {
    JSON.load(Ordering::Relaxed)
}

/// A line for a person. With `--json` it goes to stderr, so stdout stays JSON.
macro_rules! say {
    ($($arg:tt)*) => {
        if $crate::output::json_mode() {
            eprintln!($($arg)*)
        } else {
            println!($($arg)*)
        }
    };
}
pub(crate) use say;

/// `say!` without the line end
macro_rules! say_inline {
    ($($arg:tt)*) => {
        if $crate::output::json_mode() {
            eprint!($($arg)*)
        } else {
            print!($($arg)*)
        }
    };
}
pub(crate) use say_inline;

/// The result of a command, for `--json`. Says nothing without it.
pub(crate) fn emit(value: serde_json::Value) {
    if json_mode() {
        println!("{}", value);
    }
}

/// A reply as JSON without the wrapper that names its kind
pub(crate) fn unwrapped(reply: &impl serde::Serialize) -> serde_json::Value {
    match serde_json::to_value(reply) {
        Ok(serde_json::Value::Object(map)) if map.len() == 1 => {
            map.into_iter().next().map(|(_, v)| v).unwrap_or_default()
        }
        Ok(value) => value,
        Err(_) => serde_json::Value::Null,
    }
}

/// Asks a y/N question on the terminal; true only for "y"/"yes". Without a
/// terminal to ask on, fails with `non_tty_msg` rather than guessing.
pub(crate) fn confirm(prompt: &str, non_tty_msg: &str) -> Result<bool> {
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() {
        bail!("{}", non_tty_msg);
    }
    say_inline!("{}", prompt);
    std::io::stdout().flush()?;
    let mut input = String::new();
    std::io::stdin().read_line(&mut input)?;
    let answer = input.trim().to_lowercase();
    Ok(answer == "y" || answer == "yes")
}

/// The daemon connection, for the commands that cannot work without one.
pub(crate) fn daemon(stream: &mut Option<IpcStream>) -> Result<&mut IpcStream> {
    stream.as_mut().ok_or_else(|| {
        Failure {
            fault: Fault::ServiceUnavailable,
            message: "Failed to connect to opad-daemon. Is the daemon running?".into(),
        }
        .into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_of_failure_has_its_own_exit_code() {
        let plain = anyhow::anyhow!("the pad said something odd");
        assert_eq!(fault_of(&plain) as u8, 1);
        assert_eq!(fault_of(&rejected("mid-map")) as u8, 4);
        // The code survives the context a caller adds on top
        let wrapped = rejected("mid-map").context("could not sync");
        assert_eq!(fault_of(&wrapped), Fault::Rejected);
        let mut none = None;
        let Err(unavailable) = daemon(&mut none) else {
            panic!("there is no connection");
        };
        assert_eq!(fault_of(&unavailable) as u8, 3);
        assert_eq!(Fault::NoPad as u8, 5);
        assert_eq!(Fault::NoPad.name(), "no_pad");
    }

    #[test]
    fn a_json_reply_loses_the_wrapper_that_names_its_kind() {
        let reply = IpcResponse::OperationRejected {
            reason: "mid-map".into(),
        };
        assert_eq!(
            unwrapped(&reply),
            serde_json::json!({ "reason": "mid-map" })
        );
    }
}

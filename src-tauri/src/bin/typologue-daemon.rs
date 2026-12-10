use std::{
    env,
    ffi::OsString,
    io::{self, BufRead, BufWriter, Write},
    path::PathBuf,
    process::ExitCode,
    sync::{
        Mutex,
        mpsc::{self, SyncSender, TrySendError},
    },
    thread,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use typologue::{Application, Failure, Request};

const VERSION: u32 = 1;
const MAX_REQUEST_BYTES: usize = 96 * 1024 * 1024;
const MAX_ID_BYTES: usize = 128;
const PENDING_WAITS: usize = 4;
const WAIT_WORKERS: usize = 4;
const PENDING_SPEECH: usize = 1;
const USAGE: &str = "Usage: typologue-daemon [--pack PATH] --data-dir PATH";

struct Locations {
    pack: Option<PathBuf>,
    data: PathBuf,
}

enum Command {
    Serve(Locations),
    Help,
    Version,
}

#[derive(Deserialize)]
struct Envelope {
    version: u32,
    id: String,
    request: Option<Value>,
}

struct Work {
    id: String,
    request: Request,
}

#[derive(Serialize)]
struct Reply {
    version: u32,
    id: Option<String>,
    #[serde(flatten)]
    payload: Payload,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Payload {
    Result(Value),
    Error(ReplyError),
}

#[derive(Serialize)]
#[serde(untagged)]
enum ReplyError {
    Engine(Failure),
    Wire(WireError),
}

#[derive(Serialize)]
struct WireError {
    code: &'static str,
    retryable: bool,
    detail: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
enum Frame {
    Request,
    Oversized,
    Unfinished,
    Eof,
}

fn command(args: impl IntoIterator<Item = OsString>) -> Result<Command, &'static str> {
    let mut args = args.into_iter().peekable();
    if args
        .peek()
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        args.next();
        return if args.next().is_none() {
            Ok(Command::Help)
        } else {
            Err("--help takes no arguments")
        };
    }
    if args.peek().is_some_and(|arg| arg == "--version") {
        args.next();
        return if args.next().is_none() {
            Ok(Command::Version)
        } else {
            Err("--version takes no arguments")
        };
    }
    let mut pack = None;
    let mut data = None;
    while let Some(flag) = args.next() {
        let location = match flag.to_str() {
            Some("--pack") => &mut pack,
            Some("--data-dir") => &mut data,
            _ => return Err("expected --pack or --data-dir"),
        };
        if location.is_some() {
            return Err("each location may be provided once");
        }
        let value = args
            .next()
            .filter(|value| !value.is_empty())
            .ok_or("missing location path")?;
        *location = Some(PathBuf::from(value));
    }
    let data = data.ok_or("--data-dir is required")?;
    Ok(Command::Serve(Locations { pack, data }))
}

fn read_frame(input: &mut impl BufRead, line: &mut Vec<u8>, limit: usize) -> io::Result<Frame> {
    line.clear();
    let mut oversized = false;
    loop {
        let buffer = match input.fill_buf() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if buffer.is_empty() {
            return Ok(if oversized {
                Frame::Oversized
            } else if line.is_empty() {
                Frame::Eof
            } else {
                Frame::Unfinished
            });
        }
        let newline = buffer.iter().position(|byte| *byte == b'\n');
        let length = newline.unwrap_or(buffer.len());
        if !oversized {
            if length > limit - line.len() {
                oversized = true;
                line.clear();
            } else {
                if line.len() + length > line.capacity() {
                    let capacity = line
                        .capacity()
                        .saturating_mul(2)
                        .max(line.len() + length)
                        .min(limit);
                    line.reserve_exact(capacity - line.len());
                }
                line.extend_from_slice(&buffer[..length]);
            }
        }
        input.consume(length + usize::from(newline.is_some()));
        if newline.is_some() {
            return Ok(if oversized {
                Frame::Oversized
            } else {
                Frame::Request
            });
        }
    }
}

fn wire_error(
    id: Option<String>,
    code: &'static str,
    retryable: bool,
    detail: &'static str,
) -> Reply {
    Reply {
        version: VERSION,
        id,
        payload: Payload::Error(ReplyError::Wire(WireError {
            code,
            retryable,
            detail,
        })),
    }
}

fn decode(line: &[u8]) -> Result<Work, Reply> {
    let envelope = serde_json::from_slice::<Envelope>(line)
        .map_err(|_| wire_error(None, "invalid_request", false, "invalid request envelope"))?;
    let id = envelope.id;
    if id.is_empty() || id.len() > MAX_ID_BYTES || id.chars().any(char::is_control) {
        return Err(wire_error(
            None,
            "invalid_request",
            false,
            "invalid request ID",
        ));
    }
    if envelope.version != VERSION {
        return Err(wire_error(
            Some(id),
            "unsupported_version",
            false,
            "unsupported daemon envelope version",
        ));
    }
    match serde_json::from_value(envelope.request.unwrap_or(Value::Null)) {
        Ok(request) => Ok(Work { id, request }),
        Err(_) => Err(wire_error(
            Some(id),
            "invalid_request",
            false,
            "invalid engine operation or payload",
        )),
    }
}

fn reply(application: &Application, work: Work) -> Reply {
    let payload = match application.dispatch(work.request) {
        Ok(value) => Payload::Result(value),
        Err(error) => Payload::Error(ReplyError::Engine(error)),
    };
    Reply {
        version: VERSION,
        id: Some(work.id),
        payload,
    }
}

fn send(output: &Mutex<impl Write>, reply: Reply) -> io::Result<()> {
    let mut output = output
        .lock()
        .map_err(|_| io::Error::other("daemon output lock failed"))?;
    serde_json::to_writer(&mut *output, &reply)?;
    output.write_all(b"\n")?;
    output.flush()
}

fn enqueue(
    worker: &SyncSender<Work>,
    output: &Mutex<impl Write>,
    work: Work,
    busy: &'static str,
) -> io::Result<()> {
    match worker.try_send(work) {
        Ok(()) => Ok(()),
        Err(TrySendError::Full(work)) => {
            send(output, wire_error(Some(work.id), "busy", true, busy))
        }
        Err(TrySendError::Disconnected(_)) => {
            Err(io::Error::other("daemon response worker stopped"))
        }
    }
}

fn foreground(
    application: &Application,
    mut input: impl BufRead,
    output: &Mutex<impl Write>,
    waits: SyncSender<Work>,
    speech: SyncSender<Work>,
    providers: SyncSender<Work>,
) -> io::Result<()> {
    let mut line = Vec::with_capacity(8192);
    loop {
        let work = match read_frame(&mut input, &mut line, MAX_REQUEST_BYTES)? {
            Frame::Eof => return Ok(()),
            Frame::Request => decode(&line),
            Frame::Unfinished => Err(wire_error(
                None,
                "invalid_request",
                false,
                "request line needs a newline",
            )),
            Frame::Oversized => Err(wire_error(
                None,
                "request_too_large",
                false,
                "request line exceeds 96 MiB",
            )),
        };
        if line.capacity() > 1024 * 1024 {
            line.clear();
            line.shrink_to(8192);
        }
        match work {
            Ok(work)
                if matches!(
                    &work.request,
                    Request::WaitForOverview(_) | Request::WaitForAnalysis(_)
                ) =>
            {
                enqueue(&waits, output, work, "too many pending analysis waits")?;
            }
            Ok(work)
                if matches!(
                    &work.request,
                    Request::Speak(_)
                        | Request::SpeakPersonalSource(_)
                        | Request::SpeakPersonalWord(_)
                        | Request::SpeakOverview(_)
                        | Request::SpeakDiscoverSummary(_)
                        | Request::PreviewSystemVoice(_)
                ) =>
            {
                enqueue(&speech, output, work, "too many pending speech requests")?;
            }
            Ok(work)
                if matches!(
                    &work.request,
                    Request::TestRemoteProviderProfile(_)
                        | Request::FetchRemoteProviderModels(_)
                        | Request::StartProviderSubscriptionAuth(_)
                        | Request::PollProviderSubscriptionAuth(_)
                        | Request::ResolveWordSpelling(_)
                ) =>
            {
                enqueue(
                    &providers,
                    output,
                    work,
                    "too many pending provider requests",
                )?
            }
            Ok(work) => send(output, reply(application, work))?,
            Err(reply) => send(output, reply)?,
        }
    }
}

fn serve(
    application: &Application,
    input: impl BufRead,
    output: impl Write + Send,
) -> io::Result<()> {
    let output = Mutex::new(BufWriter::new(output));
    let (waits, wait_requests) = mpsc::sync_channel(PENDING_WAITS);
    let wait_requests = Mutex::new(wait_requests);
    thread::scope(|scope| {
        let (speech, speech_requests) = mpsc::sync_channel(PENDING_SPEECH);
        let mut wait_workers = Vec::with_capacity(WAIT_WORKERS);
        for index in 0..WAIT_WORKERS {
            wait_workers.push(
                thread::Builder::new()
                    .name(format!("daemon-analysis-wait-{index}"))
                    .spawn_scoped(scope, || {
                        loop {
                            let work = wait_requests
                                .lock()
                                .map_err(|_| {
                                    io::Error::other("analysis request queue lock failed")
                                })?
                                .recv();
                            let Ok(work) = work else {
                                return Ok(());
                            };
                            send(&output, reply(application, work))?;
                        }
                    })?,
            );
        }
        let speech_worker = thread::Builder::new()
            .name("daemon-speech".into())
            .spawn_scoped(scope, || {
                for work in speech_requests {
                    send(&output, reply(application, work))?;
                }
                Ok(())
            })?;
        // Network-bound provider operations share the engine dispatcher with Tauri.
        let (providers, requests) = mpsc::sync_channel(4);
        let provider_worker = thread::Builder::new()
            .name("daemon-provider".into())
            .spawn_scoped(scope, || {
                for work in requests {
                    send(&output, reply(application, work))?;
                }
                Ok(())
            })?;
        let foreground = foreground(application, input, &output, waits, speech, providers);
        let providing = provider_worker
            .join()
            .map_err(|_| io::Error::other("provider worker panicked"))?;
        let mut waiting = Ok(());
        for worker in wait_workers {
            let result = worker
                .join()
                .map_err(|_| io::Error::other("analysis response worker panicked"))?;
            waiting = waiting.and(result);
        }
        let speaking = speech_worker
            .join()
            .map_err(|_| io::Error::other("speech response worker panicked"))?;
        foreground.and(waiting).and(speaking).and(providing)
    })
}

fn main() -> ExitCode {
    let command = match command(env::args_os().skip(1)) {
        Ok(command) => command,
        Err(error) => {
            eprintln!("{error}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let locations = match command {
        Command::Serve(locations) => locations,
        Command::Help => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Command::Version => {
            println!(
                "typologue-daemon {} (envelope {VERSION})",
                env!("CARGO_PKG_VERSION")
            );
            return ExitCode::SUCCESS;
        }
    };
    let application = match locations.pack.as_deref() {
        Some(pack) => Application::open(pack, &locations.data),
        None => Application::open_optional(None, &locations.data),
    };
    let application = match application {
        Ok(application) => application,
        Err(error) => {
            eprintln!("Unable to open Typologue profile: {error}");
            return ExitCode::FAILURE;
        }
    };
    let served = serve(&application, io::stdin().lock(), io::stdout());
    let shutdown = application.shutdown();
    if let Err(error) = served
        && error.kind() != io::ErrorKind::BrokenPipe
    {
        eprintln!("Daemon transport: {error}");
        return ExitCode::FAILURE;
    }
    if let Err(error) = shutdown {
        eprintln!("Daemon shutdown: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use std::io::{BufReader, Cursor};

    use super::*;

    #[test]
    fn provider_operations_use_the_shared_engine_protocol() {
        use serde_json::json;
        for operation in ["getTaskModelRoutes", "listRemoteProviderProfiles"] {
            let frame = json!({"version":1,"id":"read","request":{"operation":operation}});
            assert!(decode(&serde_json::to_vec(&frame).unwrap()).is_ok());
        }
        for (operation, payload) in [
            ("listRemoteProviderProfiles", json!({})),
            (
                "saveRemoteProviderProfile",
                json!({"profile":{"name":"Gateway","protocol":"openai_compatible","defaultModel":"test"}}),
            ),
            ("deleteRemoteProviderProfile", json!({"profileId":"p"})),
            (
                "testRemoteProviderProfile",
                json!({"profileId":"p","model":"test"}),
            ),
            ("fetchRemoteProviderModels", json!({"profileId":"p"})),
            ("startProviderSubscriptionAuth", json!({"profileId":"p"})),
            ("pollProviderSubscriptionAuth", json!({"authSessionId":"s"})),
            ("signOutProviderSubscription", json!({"profileId":"p"})),
            ("getTaskModelRoutes", json!({})),
            (
                "saveTaskModelRoutes",
                json!({"fallbackToLocal":true,"routes":{}}),
            ),
            (
                "resolveWordSpelling",
                json!({"language":"en","surface":"reading"}),
            ),
        ] {
            let frame = json!({"version":1,"id":"remote","request":{"operation":operation,"payload":payload}});
            assert!(
                decode(&serde_json::to_vec(&frame).unwrap()).is_ok(),
                "{operation}"
            );
        }
    }

    #[test]
    fn frame_limit_keeps_delimiters_and_recovers_across_buffers() {
        let raw = Cursor::new(b"1234\n123456789\n{}\r\npartial");
        let mut input = BufReader::with_capacity(3, raw);
        let mut line = Vec::new();
        assert_eq!(
            read_frame(&mut input, &mut line, 4).unwrap(),
            Frame::Request
        );
        assert_eq!(line, b"1234");
        assert_eq!(
            read_frame(&mut input, &mut line, 4).unwrap(),
            Frame::Oversized
        );
        assert!(line.is_empty());
        assert!(line.capacity() <= 4);
        assert_eq!(
            read_frame(&mut input, &mut line, 4).unwrap(),
            Frame::Request
        );
        assert_eq!(line, b"{}\r");
        assert_eq!(
            read_frame(&mut input, &mut line, 9).unwrap(),
            Frame::Unfinished
        );
        assert_eq!(read_frame(&mut input, &mut line, 9).unwrap(), Frame::Eof);
    }

    #[test]
    fn malformed_operation_retains_id_and_valid_reply_shape() {
        let Err(reply) =
            decode(br#"{"version":1,"id":"valid-id","request":{"operation":"missing"}}"#)
        else {
            panic!("unknown operation accepted")
        };
        let value = serde_json::to_value(reply).unwrap();
        assert_eq!(value["id"], "valid-id");
        assert_eq!(value["error"]["code"], "invalid_request");
        assert_eq!(value["error"]["retryable"], false);
        assert!(value.get("result").is_none());
    }
}

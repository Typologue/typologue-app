use std::{
    io::{self, Read, Write},
    net::Shutdown,
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(crate) fn capture(
    mut command: Command,
    input: Option<&[u8]>,
    limit: usize,
    timeout: Duration,
) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + timeout;
    let stdin = if let Some(input) = input {
        // The small input fits in the socket buffer. Preload it and close the
        // write side so the child can read ordinary UTF-8 from stdin to EOF.
        let (mut sender, receiver) = UnixStream::pair()?;
        sender.set_write_timeout(Some(remaining(deadline)?))?;
        sender.write_all(input)?;
        sender.shutdown(Shutdown::Write)?;
        Stdio::from(OwnedFd::from(receiver))
    } else {
        Stdio::null()
    };
    let (mut reader, writer) = UnixStream::pair()?;
    let mut child = command
        .stdin(stdin)
        .stdout(Stdio::from(OwnedFd::from(writer)))
        .stderr(Stdio::null())
        .spawn()?;
    drop(command);
    let answer = read_output(&mut reader, limit, deadline).and_then(|bytes| {
        loop {
            if let Some(status) = child.try_wait()? {
                return if status.success() {
                    Ok(bytes)
                } else {
                    Err(io::Error::other("local process failed"))
                };
            }
            std::thread::sleep(remaining(deadline)?.min(Duration::from_millis(5)));
        }
    });
    if answer.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    answer
}

pub(in crate::platform) fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|time| !time.is_zero())
        .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "local process timed out"))
}

fn read_output(reader: &mut UnixStream, limit: usize, deadline: Instant) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        reader.set_read_timeout(Some(remaining(deadline)?))?;
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(bytes),
            Ok(size) if size <= limit - bytes.len() => bytes.extend_from_slice(&buffer[..size]),
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "local process output exceeded its size limit",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "local process timed out",
                ));
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_preserves_stdin_and_bounds_output_and_runtime() {
        let text = b"--stdout; $(no shell)\n";
        let copied = capture(
            Command::new("/bin/cat"),
            Some(text),
            128,
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(copied, text);
        let overflow =
            capture(Command::new("/bin/yes"), None, 128, Duration::from_secs(1)).unwrap_err();
        assert_eq!(overflow.kind(), io::ErrorKind::InvalidData);
        let mut sleeper = Command::new("/bin/sleep");
        sleeper.arg("2");
        let start = Instant::now();
        let timeout = capture(sleeper, None, 128, Duration::from_millis(60)).unwrap_err();
        assert_eq!(timeout.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}

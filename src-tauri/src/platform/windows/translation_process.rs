use std::{
    ffi::c_void,
    fs::File,
    io::{self, Read, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
        process::CommandExt,
    },
    process::{ChildStdout, Command, Stdio},
    ptr,
    time::{Duration, Instant},
};

use crate::sentence_translation::MAX_TEXT_BYTES;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const INPUT_PIPE_CAPACITY: u32 = 4096;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreatePipe(
        read: *mut RawHandle,
        write: *mut RawHandle,
        attributes: *mut c_void,
        size: u32,
    ) -> i32;
    fn PeekNamedPipe(
        pipe: RawHandle,
        buffer: *mut c_void,
        size: u32,
        read: *mut u32,
        available: *mut u32,
        remaining_in_message: *mut u32,
    ) -> i32;
}

pub(in crate::platform) fn capture(
    mut command: Command,
    input: Option<&[u8]>,
    limit: usize,
    timeout: Duration,
) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + timeout;
    let stdin = match input {
        Some(input) => input_pipe(input)?,
        None => Stdio::null(),
    };
    let mut child = command
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    drop(command);
    let mut reader = child.stdout.take().expect("child stdout is piped");
    let answer = read_output(&mut reader, limit, deadline).and_then(|bytes| {
        loop {
            if let Some(status) = child.try_wait()? {
                return if status.success() {
                    Ok(bytes)
                } else {
                    Err(io::Error::other("local process failed"))
                };
            }
            wait_to_poll(deadline)?;
        }
    });
    if answer.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    answer
}

fn input_pipe(input: &[u8]) -> io::Result<Stdio> {
    if input.len() > MAX_TEXT_BYTES || input.len() > INPUT_PIPE_CAPACITY as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "local process input exceeded its size limit",
        ));
    }
    let mut reader = ptr::null_mut();
    let mut writer = ptr::null_mut();
    // Null attributes create private, non-inheritable handles. Command duplicates the reader.
    if unsafe {
        CreatePipe(
            &mut reader,
            &mut writer,
            ptr::null_mut(),
            INPUT_PIPE_CAPACITY,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // CreatePipe returned two distinct, owned handles.
    let reader = unsafe { OwnedHandle::from_raw_handle(reader) };
    let mut writer = unsafe { File::from_raw_handle(writer) };
    // The bounded sentence fits in the pipe, and dropping the writer sends EOF.
    writer.write_all(input)?;
    Ok(Stdio::from(reader))
}

fn read_output(reader: &mut ChildStdout, limit: usize, deadline: Instant) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        if Instant::now() >= deadline {
            return Err(timed_out());
        }
        let mut available = 0;
        // This is the only reader. Read only bytes that the pipe reports as buffered.
        let peeked = unsafe {
            PeekNamedPipe(
                reader.as_raw_handle(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                &mut available,
                ptr::null_mut(),
            )
        };
        if peeked == 0 {
            let error = io::Error::last_os_error();
            return if error.kind() == io::ErrorKind::BrokenPipe {
                Ok(bytes)
            } else {
                Err(error)
            };
        }
        let available = available as usize;
        if available == 0 {
            wait_to_poll(deadline)?;
            continue;
        }
        if available > limit - bytes.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "local process output exceeded its size limit",
            ));
        }
        let count = available.min(buffer.len());
        let read = reader.read(&mut buffer[..count])?;
        if read == 0 {
            return Ok(bytes);
        }
        bytes.extend_from_slice(&buffer[..read]);
    }
}

fn wait_to_poll(deadline: Instant) -> io::Result<()> {
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .filter(|remaining| !remaining.is_zero())
        .ok_or_else(timed_out)?;
    std::thread::sleep(remaining.min(Duration::from_millis(5)));
    Ok(())
}

fn timed_out() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "local process timed out")
}

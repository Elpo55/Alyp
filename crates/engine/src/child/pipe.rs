pub(super) use platform::open;

#[cfg(windows)]
mod platform {
    use std::{
        fs::{File, OpenOptions},
        io::{self, Read},
        os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle},
        process::Child,
        ptr::null,
    };
    use windows_sys::Win32::{
        Foundation::{
            ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_OPERATION_ABORTED,
            ERROR_PIPE_NOT_CONNECTED, GetLastError, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
        },
        Storage::FileSystem::{
            FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_INBOUND, ReadFile,
        },
        System::{
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
            Pipes::{CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS},
            Threading::{CreateEventW, INFINITE, WaitForMultipleObjects},
        },
    };

    pub struct Pipe(OwnedHandle);

    pub struct Reader {
        pipe: OwnedHandle,
        process: OwnedHandle,
        event: OwnedHandle,
    }

    pub fn open() -> io::Result<(Pipe, File)> {
        let path = format!(r"\\.\pipe\alyp-{}", uuid::Uuid::new_v4().simple());
        let name: Vec<_> = path.encode_utf16().chain([0]).collect();
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                PIPE_REJECT_REMOTE_CLIENTS,
                1,
                0,
                65536,
                0,
                null(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let pipe = Pipe(unsafe { OwnedHandle::from_raw_handle(handle) });
        let writer = OpenOptions::new().write(true).open(path)?;
        Ok((pipe, writer))
    }

    impl Pipe {
        pub fn attach(self, child: &Child) -> io::Result<Reader> {
            let process = child.as_handle().try_clone_to_owned()?;
            let event = unsafe { CreateEventW(null(), 1, 0, null()) };
            if event.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Reader {
                pipe: self.0,
                process,
                event: unsafe { OwnedHandle::from_raw_handle(event) },
            })
        }
    }

    fn failure(code: u32) -> io::Result<usize> {
        match code {
            ERROR_BROKEN_PIPE
            | ERROR_NO_DATA
            | ERROR_PIPE_NOT_CONNECTED
            | ERROR_OPERATION_ABORTED => Ok(0),
            _ => Err(io::Error::from_raw_os_error(code as i32)),
        }
    }

    impl Read for Reader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let pipe = self.pipe.as_raw_handle();
            let handles = [self.event.as_raw_handle(), self.process.as_raw_handle()];
            let mut op = OVERLAPPED {
                hEvent: handles[0],
                ..Default::default()
            };
            let mut count = 0;
            let size = buf.len().min(u32::MAX as usize) as u32;
            unsafe {
                if ReadFile(pipe, buf.as_mut_ptr(), size, &mut count, &raw mut op) != 0 {
                    return Ok(count as usize);
                }
                let code = GetLastError();
                if code != ERROR_IO_PENDING {
                    return failure(code);
                }
                if WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) != WAIT_OBJECT_0 {
                    CancelIoEx(pipe, &raw const op);
                }
                if GetOverlappedResult(pipe, &raw const op, &mut count, 1) == 0 {
                    return failure(GetLastError());
                }
            }
            Ok(count as usize)
        }
    }
}

#[cfg(unix)]
mod platform {
    use std::{
        io::{self, PipeReader, PipeWriter, Read},
        os::fd::AsRawFd,
        process::Child,
    };

    pub struct Pipe(PipeReader);

    pub struct Reader {
        pipe: PipeReader,
        pid: libc::id_t,
    }

    pub fn open() -> io::Result<(Pipe, PipeWriter)> {
        let (reader, writer) = io::pipe()?;
        Ok((Pipe(reader), writer))
    }

    impl Pipe {
        pub fn attach(self, child: &Child) -> io::Result<Reader> {
            Ok(Reader {
                pipe: self.0,
                pid: child.id(),
            })
        }
    }

    impl Reader {
        fn ended(&self) -> io::Result<bool> {
            let mut info = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
            let flags = libc::WNOHANG | libc::WNOWAIT | libc::WEXITED;
            if unsafe { libc::waitid(libc::P_PID, self.pid, &mut info, flags) } == 0 {
                return Ok(unsafe { info.si_pid() } != 0);
            }
            let error = io::Error::last_os_error();
            match error.raw_os_error() {
                Some(libc::ECHILD) => Ok(true),
                Some(libc::EINTR) => Ok(false),
                _ => Err(error),
            }
        }
    }

    impl Read for Reader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            let mut fd = libc::pollfd {
                fd: self.pipe.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            loop {
                match unsafe { libc::poll(&mut fd, 1, 75) } {
                    -1 => {
                        let error = io::Error::last_os_error();
                        if error.kind() != io::ErrorKind::Interrupted {
                            return Err(error);
                        }
                    }
                    0 if self.ended()? => return Ok(0),
                    0 => continue,
                    _ => return self.pipe.read(buf),
                }
            }
        }
    }
}

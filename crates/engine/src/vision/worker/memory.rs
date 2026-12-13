use super::MAP;
use anyhow::{Result, ensure};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;
use uuid::Uuid;
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, INVALID_HANDLE_VALUE},
    System::Memory::{
        CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS,
        MapViewOfFile, OpenFileMappingW, PAGE_READWRITE, UnmapViewOfFile,
    },
};

const CAPACITY: usize = MAP.0 * MAP.1 * 3;
const ACCESS: u32 = FILE_MAP_READ | FILE_MAP_WRITE;

pub(super) struct Buffer {
    _handle: OwnedHandle,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

impl Buffer {
    pub fn open(id: Uuid, create: bool) -> Result<Self> {
        let name = format!("Local\\Alyp-{}\0", id.simple())
            .encode_utf16()
            .collect::<Vec<_>>();
        let handle = unsafe {
            let raw = if create {
                CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    ptr::null(),
                    PAGE_READWRITE,
                    0,
                    CAPACITY as u32,
                    name.as_ptr(),
                )
            } else {
                OpenFileMappingW(ACCESS, 0, name.as_ptr())
            };
            if raw.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            let handle = OwnedHandle::from_raw_handle(raw);
            ensure!(
                !create || GetLastError() != ERROR_ALREADY_EXISTS,
                "Duplicate vision buffer"
            );
            handle
        };
        let view = unsafe { MapViewOfFile(handle.as_raw_handle(), ACCESS, 0, 0, CAPACITY) };
        if view.Value.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        Ok(Self {
            _handle: handle,
            view,
        })
    }

    pub fn send(&mut self, data: &[u8]) -> Result<()> {
        ensure!(data.len() <= CAPACITY, "Vision input is too large");
        unsafe {
            ptr::copy_nonoverlapping(data.as_ptr(), self.view.Value.cast(), data.len());
        }
        Ok(())
    }

    pub fn receive(&self, out: &mut [u8]) -> Result<()> {
        ensure!(out.len() <= CAPACITY, "Vision output is too large");
        unsafe {
            ptr::copy_nonoverlapping(self.view.Value.cast(), out.as_mut_ptr(), out.len());
        }
        Ok(())
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe {
            UnmapViewOfFile(self.view);
        }
    }
}

//! The console's DirectStorage (`XCRDAPI.dll`): a factory that opens files
//! and creates request queues and status arrays the title polls. Its
//! interfaces have grown since 2020 (new interface ids, new slots); the
//! slots here are the ones the title calls, read from its call
//! sites. Slots nobody has needed yet log their offset.
//!
//! Submitted requests of every queue run on one pool of workers, as the
//! console's hardware runs them: in parallel, started in queue order,
//! queues served by weighted round robin over their priorities (about 10x
//! per level, counted in bytes), with at most the staging buffer's worth of
//! compressed source in flight. Each request reads its source (a file or
//! memory), inflates zlib data and/or unpacks BCPack data, and writes the
//! destination, an address (a request whose destination is physical pages
//! fails, [`execute`]). Completion is what stays
//! in order: a status entry is written once every request enqueued before
//! it on its queue has finished, with the first failure (in queue order)
//! since the previous status entry, or success.
//!
//! A BCPack request from a file is served from the decoded-result store
//! when it holds the same request's bytes, and its decoded bytes are kept
//! there when not ([`store`]); every other request is decoded.
//! Diagnostics builds count the requests and their time ([`stats`]).
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::{CStr, c_char, c_void};
use std::os::windows::fs::FileExt;
use std::os::windows::io::FromRawHandle;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};

use larp_formats::bcpack::{self, Tables};
use larp_gpu::mips::Destination;

mod destinations;
mod stats;
mod store;

use stats::{Phase, Served, Stamp};

use super::xasync::{E_INVALIDARG, E_NOTIMPL, E_PENDING};
use super::xgameruntime::{Guid, HRESULT, Methods, Object, S_OK, add_ref, missing, put};
use crate::{HleModule, hle_export};

/// The factory interface the title asks for.
const FACTORY: Guid = Guid::new(
    0x6295_9d11,
    0xd45f,
    0x4884,
    [0xa0, 0xa3, 0xf7, 0x86, 0x2e, 0xa2, 0x43, 0xae],
);
const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_HANDLE_EOF)`: the source ends early.
const END_OF_FILE: HRESULT = 0x8007_0026_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_INVALID_DATA)`: a bad compressed stream.
const INVALID_DATA: HRESULT = 0x8007_000D_u32 as i32;

type Out = *mut *mut c_void;

static FACTORY_OBJECT: Object = Object::new("dstorage factory", &FACTORY_VTABLE);

pub extern "system" fn DStorageGetFactory(iid: *const Guid, out: Out) -> HRESULT {
    // SAFETY: the title passes a GUID (null tolerated).
    match unsafe { iid.as_ref() } {
        Some(&iid) if iid == FACTORY => {
            put(out, std::ptr::from_ref(&FACTORY_OBJECT).cast_mut().cast())
        }
        iid => {
            tracing::warn!(iid = ?iid.map(Guid::to_string), "DStorageGetFactory: unknown interface");
            E_NOINTERFACE
        }
    }
}

/// One of our objects with state: the runtime's object header (method
/// table first), a reference count, then `T`.
#[repr(C)]
struct Instance<T> {
    base: Object,
    refs: AtomicU32,
    state: T,
}

impl<T> Instance<T> {
    fn create(base: Object, state: T) -> *mut c_void {
        Box::into_raw(Box::new(Instance {
            base,
            refs: AtomicU32::new(1),
            state,
        }))
        .cast()
    }
}

extern "system" fn add_ref_instance<T>(this: *const Instance<T>) -> u32 {
    // SAFETY: an instance we created and the title still holds.
    unsafe { &*this }.refs.fetch_add(1, Ordering::Relaxed) + 1
}

extern "system" fn release<T>(this: *mut Instance<T>) -> u32 {
    // SAFETY: as above.
    let left = unsafe { &*this }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference; created by `Instance::create`.
        drop(unsafe { Box::from_raw(this) });
    }
    left
}

fn iid_text(iid: *const Guid) -> String {
    // SAFETY: the title passes a GUID (null tolerated).
    unsafe { iid.as_ref() }.map_or_else(|| "null".into(), Guid::to_string)
}

/// `HRESULT_FROM_WIN32` of a host error.
fn from_win32(error: &std::io::Error) -> HRESULT {
    error
        .raw_os_error()
        .map_or(E_INVALIDARG, |e| (0x8007_0000 | (e as u32 & 0xffff)) as i32)
}

// The factory.

type Factory = *const Object;

/// Opens `path` for reading; the file object owns the handle.
extern "system" fn open_file(_: Factory, path: *const u16, iid: *const Guid, out: Out) -> HRESULT {
    const GENERIC_READ: u32 = 0x8000_0000;
    const FILE_SHARE_READ: u32 = 1;
    const OPEN_EXISTING: u32 = 3;
    if path.is_null() {
        return E_INVALIDARG;
    }
    // Goes through `files`, so paths on our virtual drives work too.
    let handle = super::files::CreateFileW(
        path,
        GENERIC_READ,
        FILE_SHARE_READ,
        std::ptr::null(),
        OPEN_EXISTING,
        0,
        std::ptr::null_mut(),
    );
    // SAFETY: the title passes a NUL-terminated path.
    let name = unsafe {
        let len = (0..).take_while(|&i| *path.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(path, len))
    };
    if handle as isize == -1 {
        let error = std::io::Error::last_os_error();
        tracing::warn!(path = name, %error, "dstorage: opening a file failed");
        return from_win32(&error);
    }
    tracing::debug!(path = name, iid = iid_text(iid), "dstorage: file opened");
    // SAFETY: a handle we just opened and nobody else owns.
    let first = unsafe { std::fs::File::from_raw_handle(handle) };
    let id = store::FileId::of(&name, &first);
    let detected_hdd = detect_rotational_hdd(&first);
    // Unknown storage is treated conservatively as HDD to avoid seek storms.
    let is_hdd = detected_hdd.unwrap_or(true);
    tracing::info!(path = name, is_hdd, detection_known = detected_hdd.is_some(), "dstorage: storage device type detected");
    let files = Files::new(first);
    let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), File {
        files, cache_id: NEXT_HDD_FILE_ID.fetch_add(1, Ordering::Relaxed),
        is_hdd, path: name.into(), id,
    });
    put(out, file)
}

/// `(capacity, name, iid, out)`.
extern "system" fn create_status_array(
    _: Factory,
    capacity: u32,
    name: *const c_char,
    iid: *const Guid,
    out: Out,
) -> HRESULT {
    tracing::debug!(
        capacity,
        name = text(name),
        iid = iid_text(iid),
        "dstorage: status array"
    );
    let entries = (0..capacity).map(|_| AtomicI32::new(S_OK)).collect();
    let array = Instance::create(
        Object::new("dstorage status array", &STATUS_VTABLE),
        StatusArray { entries },
    );
    put(out, array)
}

/// The queue's description: as in 2020 (source type, capacity, priority,
/// name), plus a field the title sets to 1.
#[repr(C)]
struct QueueDesc {
    source_type: u64,
    capacity: u16,
    priority: i8,
    name: *const c_char,
    unknown: u64,
}

extern "system" fn create_queue(
    _: Factory,
    desc: *const QueueDesc,
    iid: *const Guid,
    out: Out,
) -> HRESULT {
    // SAFETY: the title passes its description (null tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    let name = text(desc.name);
    tracing::debug!(
        source = desc.source_type,
        capacity = desc.capacity,
        priority = desc.priority,
        name,
        unknown = desc.unknown,
        iid = iid_text(iid),
        "dstorage: queue"
    );
    let Some(scheduler) = scheduler() else {
        return E_OUTOFMEMORY;
    };
    let mut lanes = scheduler.lock();
    let id = lanes.next_id;
    lanes.next_id += 1;
    let lane = Lane::new(desc.priority, desc.capacity);
    lanes.lanes.insert(id, lane);
    drop(lanes);
    put(
        out,
        Instance::create(Object::new("dstorage queue", &QUEUE_VTABLE), Queue { id }),
    )
}

fn staging_override() -> Option<u64> {
    static BYTES: OnceLock<Option<u64>> = OnceLock::new();
    *BYTES.get_or_init(|| {
        std::env::var("LARP_DSTORAGE_STAGING_MB")
            .or_else(|_| std::env::var("DARNER_DSTORAGE_STAGING_MB"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .filter(|mb| *mb != 0)
            .map(|mb| mb.clamp(32, 2048) << 20)
    })
}

/// The title asks for 32 MiB and stops if this fails.
extern "system" fn set_staging_buffer_size(_: Factory, size: u32) -> HRESULT {
    // Match Hydra: keep at least 256 MiB available for in-flight compressed
    // requests; the title normally asks for only 32 MiB. An explicit override
    // can raise or lower this floor (32..=2048 MiB).
    let effective = u64::from(size).max(staging_override().unwrap_or(STAGING));
    tracing::debug!(requested = size, effective, "dstorage: staging buffer size");
    if let Some(scheduler) = scheduler() {
        scheduler.lock().staging = effective;
    }
    S_OK
}

fn text(name: *const c_char) -> String {
    if name.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated name from the title.
    unsafe { CStr::from_ptr(name) }
        .to_string_lossy()
        .into_owned()
}

static FACTORY_VTABLE: Methods<16> = Methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    missing::<3> as *const (),            // 0x18 (2020: queue creation)
    open_file as *const (),               // 0x20
    create_status_array as *const (),     // 0x28
    missing::<6> as *const (),            // 0x30 (2020: CPU affinity)
    missing::<7> as *const (),            // 0x38 (2020: debug flags)
    set_staging_buffer_size as *const (), // 0x40
    missing::<9> as *const (),
    create_queue as *const (), // 0x50
    missing::<11> as *const (),
    missing::<12> as *const (),
    missing::<13> as *const (),
    missing::<14> as *const (),
    missing::<15> as *const (),
]);

// Files.


/// Query the Windows storage stack for the device's seek-penalty property.
/// A positive result identifies a rotational HDD; a negative result is SSD
/// or other non-rotational storage. Unknown devices conservatively fall back
/// to the fixed-drive type.
fn detect_rotational_hdd(file: &std::fs::File) -> Option<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, GetFinalPathNameByHandleW, GetVolumePathNameW,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
    const STORAGE_DEVICE_SEEK_PENALTY_PROPERTY: u32 = 7;
    const PROPERTY_STANDARD_QUERY: u32 = 0;

    #[repr(C)]
    struct StoragePropertyQuery {
        property_id: u32,
        query_type: u32,
        additional_parameters: [u8; 1],
    }
    #[repr(C)]
    struct StorageDeviceSeekPenaltyDescriptor {
        version: u32,
        size: u32,
        incurs_seek_penalty: u8,
        _padding: [u8; 3],
    }

    let mut final_path = [0u16; 1024];
    let length = unsafe {
        GetFinalPathNameByHandleW(file.as_raw_handle() as _, final_path.as_mut_ptr(), final_path.len() as u32, 0)
    };
    if length == 0 || length as usize >= final_path.len() {
        return None;
    }
    let mut volume_root = [0u16; 1024];
    let ok = unsafe {
        GetVolumePathNameW(final_path.as_ptr(), volume_root.as_mut_ptr(), volume_root.len() as u32)
    };
    if ok == 0 {
        return None;
    }
    let root_len = volume_root.iter().position(|c| *c == 0).unwrap_or(volume_root.len());
    let root = String::from_utf16_lossy(&volume_root[..root_len]);
    let device = if let Some(path) = root.strip_prefix("\\\\?\\") {
        format!("\\\\.\\{}", path.trim_end_matches('\\'))
    } else if root.as_bytes().get(1) == Some(&b':') {
        format!("\\\\.\\{}", &root[..2])
    } else {
        // Network and unusual volume paths cannot be mapped reliably here.
        return None;
    };
    let device_wide: Vec<u16> = device.encode_utf16().chain(std::iter::once(0)).collect();
    let handle = unsafe {
        CreateFileW(device_wide.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut())
    };
    if handle as isize == -1 {
        return None;
    }

    let query = StoragePropertyQuery {
        property_id: STORAGE_DEVICE_SEEK_PENALTY_PROPERTY,
        query_type: PROPERTY_STANDARD_QUERY,
        additional_parameters: [0],
    };
    let mut descriptor = StorageDeviceSeekPenaltyDescriptor {
        version: 0, size: 0, incurs_seek_penalty: 0, _padding: [0; 3],
    };
    let mut returned = 0u32;
    let queried = unsafe {
        DeviceIoControl(handle, IOCTL_STORAGE_QUERY_PROPERTY,
            (&query as *const StoragePropertyQuery).cast(), std::mem::size_of::<StoragePropertyQuery>() as u32,
            (&mut descriptor as *mut StorageDeviceSeekPenaltyDescriptor).cast(),
            std::mem::size_of::<StorageDeviceSeekPenaltyDescriptor>() as u32,
            &mut returned, std::ptr::null_mut())
    };
    unsafe { CloseHandle(handle); }
    (queried != 0).then_some(descriptor.incurs_seek_penalty != 0)
}

static NEXT_HDD_FILE_ID: AtomicU64 = AtomicU64::new(1);

/// File handles used by DirectStorage workers. A separate handle per worker
/// avoids serializing unrelated reads through one synchronous Windows handle.
/// Windows file-read strategy, matching Hydra's four selectable modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Io {
    One,
    Handles,
    Overlapped,
    Direct,
    /// Select direct unbuffered reads for HDDs and buffered per-worker handles for SSDs.
    Auto,
}

impl Io {
    fn chosen() -> Self {
        static CHOSEN: OnceLock<Io> = OnceLock::new();
        *CHOSEN.get_or_init(|| {
            let value = std::env::var("LARP_DSTORAGE_IO").unwrap_or_default();
            let io = match value.trim().to_ascii_lowercase().as_str() {
                "one" => Io::One,
                "overlapped" => Io::Overlapped,
                "direct" => Io::Direct,
                "auto" | "" => Io::Auto,
                "handles" => Io::Handles,
                other => {
                    tracing::warn!(value = other, "dstorage: invalid LARP_DSTORAGE_IO; using handles");
                    Io::Handles
                }
            };
            tracing::info!(?io, "dstorage: file I/O strategy (LARP_DSTORAGE_IO)");
            io
        })
    }
}

struct Files {
    first: std::fs::File,
    others: Box<[OnceLock<Option<std::fs::File>>]>,
    direct_others: Box<[OnceLock<Option<std::fs::File>>]>,
    io: Io,
}

impl Files {
    fn new(first: std::fs::File) -> Self {
        let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
        let io = Io::chosen();
        let handles = match io {
            Io::One => 0,
            Io::Overlapped => 1,
            Io::Handles | Io::Direct | Io::Auto => workers,
        };
        tracing::debug!(?io, handles, "dstorage: file handles initialized");
        Self {
            first,
            others: (0..handles).map(|_| OnceLock::new()).collect(),
            direct_others: (0..if matches!(io, Io::Direct | Io::Auto) { workers } else { 0 })
                .map(|_| OnceLock::new()).collect(),
            io,
        }
    }

    fn for_thread(&self) -> &std::fs::File {
        if self.others.is_empty() {
            return &self.first;
        }
        let index = if self.io == Io::Overlapped { 0 } else { this_thread() % self.others.len() };
        self.others[index]
            .get_or_init(|| reopen_with_flags(&self.first, if self.io == Io::Overlapped { FILE_FLAG_OVERLAPPED } else { 0 }))
            .as_ref()
            .unwrap_or(&self.first)
    }

    fn read_at(&self, out: &mut [u8], offset: u64, is_hdd: bool) -> std::io::Result<usize> {
        match self.io {
            Io::One => self.first.seek_read(out, offset),
            Io::Handles => self.for_thread().seek_read(out, offset),
            Io::Overlapped => read_overlapped(self.for_thread(), out, offset),
            Io::Direct | Io::Auto if is_hdd => {
                let index = this_thread() % self.direct_others.len();
                let direct = self.direct_others[index]
                    .get_or_init(|| reopen_with_flags(&self.first, FILE_FLAG_OVERLAPPED | FILE_FLAG_NO_BUFFERING));
                if let Some(file) = direct.as_ref() {
                    match read_direct(file, out, offset) {
                        Ok(Some(n)) => return Ok(n),
                        Ok(None) => {}
                        Err(error) => {
                            static WARNED: AtomicBool = AtomicBool::new(false);
                            if !WARNED.swap(true, Ordering::Relaxed) {
                                tracing::warn!(%error, "dstorage: direct I/O failed; falling back to buffered overlapped reads");
                            }
                        }
                    }
                }
                read_overlapped(self.for_thread(), out, offset)
            }
            Io::Direct | Io::Auto => self.for_thread().seek_read(out, offset),
        }
    }
}

const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;

/// Opens a per-worker handle with Windows unbuffered + overlapped I/O.
fn reopen_with_flags(file: &std::fs::File, flags: u32) -> Option<std::fs::File> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{GENERIC_READ, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, ReOpenFile};

    // SAFETY: the original handle is owned by Files and remains open.
    let handle = unsafe { ReOpenFile(file.as_raw_handle(), GENERIC_READ, FILE_SHARE_READ, flags) };
    if handle == INVALID_HANDLE_VALUE {
        let error = std::io::Error::last_os_error();
        tracing::warn!(%error, "dstorage: direct-I/O handle unavailable; using buffered reads");
        return None;
    }
    // SAFETY: this is a newly opened handle owned by this File.
    Some(unsafe { std::fs::File::from_raw_handle(handle) })
}

/// Issue one overlapped Windows read and wait for its completion. Each worker
/// owns a thread-local event; the buffer and OVERLAPPED stay alive until done.
fn read_overlapped(file: &std::fs::File, out: &mut [u8], offset: u64) -> std::io::Result<usize> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_HANDLE_EOF, ERROR_IO_PENDING, HANDLE};
    use windows_sys::Win32::Storage::FileSystem::ReadFile;
    use windows_sys::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Threading::CreateEventW;
    struct Event(HANDLE);
    impl Drop for Event {
        fn drop(&mut self) { unsafe { CloseHandle(self.0) }; }
    }
    thread_local! {
        static DONE: Event = Event(unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) });
    }
    DONE.with(|done| {
        if done.0.is_null() { return Err(std::io::Error::last_os_error()); }
        let mut overlapped = OVERLAPPED { hEvent: done.0, ..Default::default() };
        overlapped.Anonymous.Anonymous.Offset = offset as u32;
        overlapped.Anonymous.Anonymous.OffsetHigh = (offset >> 32) as u32;
        let len = out.len().min(1 << 30) as u32;
        let mut n = 0u32;
        let mut ok = unsafe {
            ReadFile(file.as_raw_handle(), out.as_mut_ptr(), len, std::ptr::null_mut(), &mut overlapped)
        } != 0;
        let mut error = std::io::Error::last_os_error();
        if ok || error.raw_os_error() == Some(ERROR_IO_PENDING as i32) {
            ok = unsafe { GetOverlappedResult(file.as_raw_handle(), &overlapped, &mut n, 1) } != 0;
            error = std::io::Error::last_os_error();
        }
        match error.raw_os_error() {
            _ if ok => Ok(n as usize),
            Some(code) if code == ERROR_HANDLE_EOF as i32 => Ok(0),
            _ => Err(error),
        }
    })
}

/// Reads a sector-aligned span through a FILE_FLAG_NO_BUFFERING handle.
/// Returns None for unaligned EOF tails or requests too large for the bounded
/// scratch buffer; the caller then retries through the normal cached handle.
fn read_direct(file: &std::fs::File, out: &mut [u8], offset: u64) -> std::io::Result<Option<usize>> {
    const SECTOR: usize = 4096;
    const MAX_READ: usize = 1 << 20;
    if out.is_empty() {
        return Ok(Some(0));
    }
    let end = offset.checked_add(out.len() as u64).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "direct read range overflow")
    })?;
    let file_len = file.metadata()?.len();
    if end > file_len {
        return Ok(None);
    }
    let sector = SECTOR as u64;
    let aligned_start = offset & !(sector - 1);
    let aligned_end = end.checked_add(sector - 1).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "direct read alignment overflow")
    })? & !(sector - 1);
    if aligned_end > file_len {
        return Ok(None);
    }
    let aligned_len = usize::try_from(aligned_end - aligned_start).unwrap_or(usize::MAX);
    if aligned_len == 0 || aligned_len > MAX_READ {
        return Ok(None);
    }
    let before = (offset - aligned_start) as usize;
    thread_local! {
        static BUFFER: std::cell::RefCell<Vec<u8>> =
            std::cell::RefCell::new(vec![0; MAX_READ + SECTOR]);
    }
    BUFFER.with_borrow_mut(|buffer| {
        let skip = buffer.as_ptr().align_offset(SECTOR);
        let aligned = &mut buffer[skip..skip + aligned_len];
        let mut done = 0usize;
        while done < aligned_len {
            match read_overlapped(file, &mut aligned[done..], aligned_start + done as u64) {
                Ok(0) => return Ok(None),
                Ok(n) if n % SECTOR == 0 || done + n == aligned_len => done += n,
                Ok(_) => return Ok(None),
                Err(error) => return Err(error),
            }
        }
        out.copy_from_slice(&aligned[before..before + out.len()]);
        Ok(Some(out.len()))
    })
}

/// A number for this thread, stable for its lifetime.
fn this_thread() -> usize {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    thread_local! {
        static NUMBER: usize = NEXT.fetch_add(1, Ordering::Relaxed) as usize;
    }
    NUMBER.with(|number| *number)
}

/// Opens another read handle to the same file; falls back to the original
/// handle if Windows refuses the reopen.
fn reopen(file: &std::fs::File) -> Option<std::fs::File> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{GENERIC_READ, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, ReOpenFile};

    // SAFETY: the original handle is owned by Files and remains open.
    let handle = unsafe {
        ReOpenFile(file.as_raw_handle(), GENERIC_READ, FILE_SHARE_READ, 0)
    };
    if handle == INVALID_HANDLE_VALUE {
        tracing::warn!(
            error = %std::io::Error::last_os_error(),
            "dstorage: could not open a per-worker file handle; using the original handle"
        );
        return None;
    }
    // SAFETY: this is a newly opened handle owned by this File.
    Some(unsafe { std::fs::File::from_raw_handle(handle) })
}

struct File {
    files: Files,
    /// Unique for this open handle; prevents cache aliasing after allocator reuse.
    cache_id: u64,
    /// Whether Windows reports rotational seek penalty for this file's volume.
    is_hdd: bool,
    /// Original title path, used only to classify storage requests.
    path: Box<str>,
    /// What the decoded-result store knows it by (`None`: its size and
    /// time could not be read; nothing of it is stored).
    id: Option<store::FileId>,
}

static FILE_VTABLE: Methods<8> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<File> as *const (),
    release::<File> as *const (),
    missing::<3> as *const (),
    missing::<4> as *const (),
    missing::<5> as *const (),
    missing::<6> as *const (),
    missing::<7> as *const (),
]);

// Status arrays.

struct StatusArray {
    entries: Box<[AtomicI32]>,
}

type Array = *mut Instance<StatusArray>;

/// The result of the requests before entry `index`: pending, the first
/// failure, or success.
extern "system" fn status_result(this: Array, index: u32) -> HRESULT {
    // SAFETY: an array we created and the title still holds.
    let entries = &unsafe { &*this }.state.entries;
    entries
        .get(index as usize)
        .map_or(E_INVALIDARG, |e| e.load(Ordering::Acquire))
}

/// The title polls this (entry 0, a `Sleep(1)` loop) and never
/// reads the result itself.
extern "system" fn is_complete(this: Array, index: u32) -> bool {
    status_result(this, index) != E_PENDING
}

static STATUS_VTABLE: Methods<5> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<StatusArray> as *const (),
    release::<StatusArray> as *const (),
    is_complete as *const (),   // 0x18
    status_result as *const (), // 0x20
]);

// Queues.

/// A queue object: its lane in the scheduler.
struct Queue {
    id: u64,
}

impl Drop for Queue {
    fn drop(&mut self) {
        close_lane(self.id);
    }
}

type QueueRef = *const Instance<Queue>;

/// Every queue's requests, run by a pool of workers.
struct Scheduler {
    lanes: Mutex<Lanes>,
    /// Requests to start, or staging space freed.
    work: Condvar,
    /// A request finished (for full queues and `close`).
    finished: Condvar,
}

/// Priority weights per class (low, normal, high and real-time), as the
/// console's: about 10x per level, counted against request sizes.
const COST: [u64; 3] = [100, 10, 1];
/// The console's default staging buffer.
const STAGING: u64 = 256 << 20;

struct Lanes {
    lanes: HashMap<u64, Lane>,
    destinations: destinations::Destinations,
    next_id: u64,
    /// Submission order over all queues.
    next_seq: u64,
    /// Bytes of staging held by running requests, and the limit.
    staged: u64,
    staging: u64,
    /// A start waited for staging space since the last finish.
    starved: bool,
    /// HDD background admission is enforced before a worker is occupied.
    hdd_background_running: usize,
    hdd_background_window_start: std::time::Instant,
    hdd_background_bytes: u64,
    hdd_background_throttled: bool,
    /// Weighted round robin: each class's virtual time (bytes × cost), and
    /// the time of the last start; within a class, the lane clock of the
    /// last start.
    clock: [u64; 3],
    now: u64,
    lane_now: [u64; 3],
}

/// A queue's requests in the scheduler.
struct Lane {
    class: usize,
    capacity: usize,
    /// Bytes started, for round robin among the lanes of a class.
    clock: u64,
    /// Enqueued, not yet submitted.
    unsubmitted: Vec<Command>,
    /// Submitted, by sequence number: reads not started (with when they
    /// were submitted, and their destination: [`Command::Read`]), status
    /// entries not written, reads running, and failures not yet reported.
    reads: VecDeque<(u64, Request, Stamp, Option<Destination>)>,
    statuses: VecDeque<(u64, Status)>,
    /// Reads running, each with its destination range if it names an
    /// address ([`Request::address_destination`]).
    running: BTreeMap<u64, Option<(usize, usize)>>,
    failures: BTreeMap<u64, HRESULT>,
    closed: bool,
}

// SAFETY: requests point into title memory and our own objects, which stay
// valid until the title has seen them complete; status arrays count their
// references atomically.
unsafe impl Send for Lane {}

/// A read a worker runs.
struct Job {
    lane: u64,
    seq: u64,
    request: Request,
    /// Its destination ([`Command::Read`]), taken when it has run.
    into: Option<Destination>,
    staging: u64,
    hdd_background: bool,
    queued: Stamp,
}

// SAFETY: as for `Lane`.
unsafe impl Send for Job {}

#[derive(Clone, Copy)]
enum WorkerKind {
    Any,
    Fast,
    Hdd,
}

fn request_is_hdd(request: &Request) -> bool {
    if request.options & MEMORY_SOURCE != 0 { return false; }
    // SAFETY: file requests point to an Instance<File> created by open_file.
    let file = unsafe { &*request.source.cast::<Instance<File>>() };
    hdd_storage_mode(&file.state)
}

fn worker_accepts(request: &Request, worker: WorkerKind) -> bool {
    match worker {
        WorkerKind::Any => true,
        WorkerKind::Fast => !request_is_hdd(request),
        WorkerKind::Hdd => request_is_hdd(request),
    }
}

/// Read physical RAM so the default worker pool does not compete with
/// the game's renderer and asset decompression for memory bandwidth.
#[cfg(windows)]
fn total_ram_gib() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut mem = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        // SAFETY: MEMORYSTATUSEX is a plain Win32 POD struct.
        ..unsafe { std::mem::zeroed() }
    };
    // SAFETY: dwLength is initialized and Windows fills the structure.
    (unsafe { GlobalMemoryStatusEx(&mut mem) } != 0 && mem.ullTotalPhys > 0)
        .then_some(mem.ullTotalPhys >> 30)
}

#[cfg(not(windows))]
fn total_ram_gib() -> Option<u64> {
    None
}

/// Hydra's conservative physical-RAM tiers for the default worker count.
/// Explicit LARP_DSTORAGE_WORKERS remains an intentional user override.
fn memory_cap(ram_gib: Option<u64>) -> usize {
    match ram_gib {
        Some(gb) if gb <= 16 => 4,
        Some(gb) if gb <= 24 => 6,
        Some(gb) if gb <= 32 => 12,
        Some(gb) if gb <= 64 => 16,
        Some(_) => 24,
        None => 8,
    }
}

fn dstorage_worker_priority() -> i32 {
    std::env::var("LARP_DSTORAGE_PRIORITY")
        .ok()
        .and_then(|v| v.trim().parse::<i32>().ok())
        .map_or(-1, |p| p.clamp(-2, 2))
}

/// The scheduler, with its workers started on first use; `None` if not
/// even one worker could start.
fn scheduler() -> Option<&'static Scheduler> {
    static SCHEDULER: OnceLock<Option<Scheduler>> = OnceLock::new();
    static STARTED: std::sync::Once = std::sync::Once::new();
    let scheduler = SCHEDULER
        .get_or_init(|| {
            Some(Scheduler {
                lanes: Mutex::new(Lanes {
                    lanes: HashMap::new(),
                    destinations: Default::default(),
                    next_id: 0,
                    next_seq: 0,
                    staged: 0,
                    staging: staging_override().unwrap_or(STAGING),
                    starved: false,
                    hdd_background_running: 0,
                    hdd_background_window_start: std::time::Instant::now(),
                    hdd_background_bytes: 0,
                    hdd_background_throttled: false,
                    clock: [0; 3],
                    now: 0,
                    lane_now: [0; 3],
                }),
                work: Condvar::new(),
                finished: Condvar::new(),
            })
        })
        .as_ref()?;
    STARTED.call_once(|| {
        let default_workers = std::thread::available_parallelism().map_or(4, |n| n.get());
        let ram_gib = total_ram_gib();
        let ram_cap = memory_cap(ram_gib);
        let workers = std::env::var("LARP_DSTORAGE_WORKERS")
            .or_else(|_| std::env::var("DARNER_DSTORAGE_WORKERS"))
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .map(|n| n.clamp(1, 64))
            .unwrap_or(default_workers.min(ram_cap).max(1));
        let priority = dstorage_worker_priority();
        let mut started = 0usize;
        let mut hdd_started = 0usize;
        let mut fast_started = 0usize;
        if workers == 1 {
            started += usize::from(
                std::thread::Builder::new()
                    .name("dstorage any".into())
                    .spawn(move || work(scheduler, WorkerKind::Any, priority))
                    .is_ok(),
            );
        } else {
            // Match Hydra's small-memory worker budget more closely: allow up
            // to four HDD jobs to overlap disk waits with CPU decompression,
            // while the HDD arbiter still serializes physical seeks. Keep at
            // least one worker for fast-storage and memory-source requests.
            // LARP_DSTORAGE_HDD_WORKERS can tune this for slower/faster CPUs.
            let default_hdd_workers = workers.saturating_sub(1).min(4).max(1);
            let hdd_target = std::env::var("LARP_DSTORAGE_HDD_WORKERS")
                .ok()
                .and_then(|value| value.trim().parse::<usize>().ok())
                .map(|count| count.clamp(1, workers.saturating_sub(1).max(1)))
                .unwrap_or(default_hdd_workers);
            for i in 0..hdd_target {
                hdd_started += usize::from(
                    std::thread::Builder::new()
                        .name(format!("dstorage hdd {i}"))
                        .spawn(move || work(scheduler, WorkerKind::Hdd, priority))
                        .is_ok(),
                );
            }
            if hdd_started == 0 {
                // Preserve HDD handling if dedicated thread creation fails.
                started += usize::from(
                    std::thread::Builder::new()
                        .name("dstorage fallback".into())
                        .spawn(move || work(scheduler, WorkerKind::Any, priority))
                        .is_ok(),
                );
                for i in 0..workers.saturating_sub(1) {
                    fast_started += usize::from(
                        std::thread::Builder::new()
                            .name(format!("dstorage fast {i}"))
                            .spawn(move || work(scheduler, WorkerKind::Fast, priority))
                            .is_ok(),
                    );
                }
            } else {
                tracing::info!(workers, ram_gib = ?ram_gib, ram_cap, priority, hdd_workers = hdd_target, "dstorage: worker pool configured (LARP_DSTORAGE_WORKERS, LARP_DSTORAGE_PRIORITY)");
                for i in 0..workers.saturating_sub(hdd_started) {
                    fast_started += usize::from(
                        std::thread::Builder::new()
                            .name(format!("dstorage fast {i}"))
                            .spawn(move || work(scheduler, WorkerKind::Fast, priority))
                            .is_ok(),
                    );
                }
            }
            started += hdd_started + fast_started;
        }
        tracing::debug!(workers = started, hdd_workers = hdd_started, fast_workers = fast_started, "dstorage: workers");
        #[cfg(feature = "diagnostics")]
        larp_gpu::on_report(stats::report);
    });
    Some(scheduler)
}

impl Scheduler {
    fn lock(&self) -> MutexGuard<'_, Lanes> {
        self.lanes.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Keeps BCPack requests' decoded bytes in `dir` (a folder of the cache)
/// across runs ([`store`]).
pub fn use_cache(dir: std::path::PathBuf) {
    store::open(dir);
}

/// Requests waiting for a worker and running, over every queue.
#[cfg(feature = "diagnostics")]
fn depth_now() -> (usize, usize) {
    let Some(scheduler) = scheduler() else {
        return (0, 0);
    };
    let lanes = scheduler.lock();
    lanes
        .lanes
        .values()
        .fold((0, 0), |(w, r), l| (w + l.reads.len(), r + l.running.len()))
}

/// A worker: runs the next read of the most deserving queue.
fn work(scheduler: &'static Scheduler, worker: WorkerKind, priority: i32) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority};
        // Keep storage workers below the game thread by default; allow tuning
        // from -2 (lowest) to 2 (highest) for measured CPU-bound workloads.
        let _ = SetThreadPriority(GetCurrentThread(), priority);
    }
    let mut lanes = scheduler.lock();
    loop {
        let Some(mut job) = lanes.start(worker) else {
            if std::mem::take(&mut lanes.hdd_background_throttled) {
                let (next, _) = scheduler.work.wait_timeout(
                    lanes,
                    std::time::Duration::from_millis(5),
                ).unwrap_or_else(|e| e.into_inner());
                lanes = next;
            } else {
                lanes = scheduler.work.wait(lanes).unwrap_or_else(|e| e.into_inner());
            }
            continue;
        };
        drop(lanes);
        stats::started(job.queued);
        let result = execute(&job.request, job.into.as_ref());
        // A read into a mip handle's transient buffer: its bytes are in
        // (or failed), and the buffer it completes is detiled and its copy
        // queued here, before the status entry after it is written
        // (`Lanes::finish`): a view the title writes after the status never
        // names a level whose copy is not queued. Its hold on the buffer's
        // memory goes with it.
        if let Some(into) = job.into.take() {
            larp_gpu::mips::landed(into, result.is_ok());
        }
        stats::finished(&job.request, *result.as_ref().unwrap_or(&Served::Failed));
        lanes = scheduler.lock();
        lanes.finish(&job, result.map(drop));
        if std::mem::take(&mut lanes.starved) || job.hdd_background {
            scheduler.work.notify_all();
        }
        scheduler.finished.notify_all();
    }
}


/// Combines the queue's declared priority with the archive's HDD priority.
fn hdd_effective_class(request: &Request, queue_class: usize) -> u8 {
    if request.options & MEMORY_SOURCE != 0 {
        return 3;
    }
    // SAFETY: file requests point to an Instance<File> created by open_file.
    let file = unsafe { &*request.source.cast::<Instance<File>>() };
    if !hdd_storage_mode(&file.state) {
        return queue_class.min(2) as u8;
    }
    let file_class = hdd_request_class(&file.state.path);
    if queue_class == 2 { file_class } else { file_class.max(queue_class as u8) }
}

impl Lanes {
    /// Starts the next read of the class with the least virtual time, from
    /// its lane that has started the fewest bytes, if the staging buffer
    /// has room for it (or nothing else holds any).
    fn start(&mut self, worker: WorkerKind) -> Option<Job> {
        // Hydra-style Soft admission: keep at most one background HDD request
        // occupying the storage pool and cap its admitted bytes to 8 MiB/50 ms.
        // A single request larger than the budget is allowed when the window is
        // otherwise empty, matching the previous gate's progress guarantee.
        if self.hdd_background_window_start.elapsed() >= std::time::Duration::from_millis(50) {
            self.hdd_background_window_start = std::time::Instant::now();
            self.hdd_background_bytes = 0;
        }
        let background_capacity = self.hdd_background_running == 0;
        let background_budget_waiting = self.hdd_background_running == 0
            && self.lanes.values().any(|lane| {
                lane.reads.front().is_some_and(|entry| {
                    worker_accepts(&entry.1, worker)
                        && request_is_hdd(&entry.1)
                        && hdd_effective_class(&entry.1, lane.class) < 2
                        && self.hdd_background_bytes > 0
                        && self.hdd_background_bytes.saturating_add(
                            u64::from(entry.1.source_size.max(entry.1.destination_size)).max(1)
                        ) > (8 << 20)
                })
            });
        self.hdd_background_throttled = background_budget_waiting;
        let busy = || self.lanes.iter().filter(|(_, lane)| {
            lane.reads.front().is_some_and(|entry| {
                if !worker_accepts(&entry.1, worker) { return false; }
                let background = request_is_hdd(&entry.1)
                    && hdd_effective_class(&entry.1, lane.class) < 2;
                if !background { return true; }
                let bytes = u64::from(entry.1.source_size.max(entry.1.destination_size)).max(1);
                let budget_available = self.hdd_background_bytes == 0
                    || self.hdd_background_bytes.saturating_add(bytes) <= (8 << 20);
                background_capacity && budget_available
            })
        });
        // File-aware priority is layered over the original weighted queue
        // scheduler; equal-priority work retains the existing fairness rules.
        let highest = busy().filter_map(|(_, lane)| {
            let request = &lane.reads.front()?.1;
            Some(hdd_effective_class(request, lane.class))
        }).max()?;
        let (_, class) = busy()
            .filter(|(_, lane)| {
                lane.reads.front().is_some_and(|r| hdd_effective_class(&r.1, lane.class) == highest)
            })
            .map(|(_, lane)| (self.clock[lane.class], lane.class))
            .min()?;
        let (_, _, id) = busy()
            .filter(|(_, lane)| lane.class == class
                && lane.reads.front().is_some_and(|r| hdd_effective_class(&r.1, lane.class) == highest))
            .filter_map(|(&id, lane)| Some((lane.clock, lane.reads.front()?.0, id)))
            .min()?;
        let lane = self.lanes.get_mut(&id)?;
        let front = &lane.reads.front()?.1;
        let hdd_background = request_is_hdd(front) && hdd_effective_class(front, lane.class) < 2;
        let background_bytes = u64::from(front.source_size.max(front.destination_size)).max(1);
        let staging = staging_bytes(front);
        if self.staged > 0 && self.staged + staging > self.staging {
            self.starved = true;
            stats::refused();
            return None;
        }
        let (seq, request, queued, into) = lane.reads.pop_front()?;
        lane.running.insert(seq, request.address_destination());
        self.staged += staging;
        if hdd_background {
            self.hdd_background_running += 1;
            self.hdd_background_bytes = self.hdd_background_bytes.saturating_add(background_bytes);
        }
        let size = u64::from(request.destination_size.max(request.source_size)).max(1);
        self.now = self.clock[class];
        self.clock[class] += size * COST[class];
        self.lane_now[class] = lane.clock;
        lane.clock += size;
        Some(Job {
            lane: id,
            seq,
            request,
            into,
            staging,
            hdd_background,
            queued,
        })
    }

    fn finish(&mut self, job: &Job, result: Result<(), HRESULT>) {
        self.staged -= job.staging;
        if job.hdd_background {
            self.hdd_background_running = self.hdd_background_running.saturating_sub(1);
        }
        if let Some(lane) = self.lanes.get_mut(&job.lane) {
            if let Some(dest) = lane.running.remove(&job.seq) { self.destinations.remove(dest); }
            if let Err(hr) = result {
                lane.failures.insert(job.seq, hr);
            }
            lane.flush();
        }
    }

    /// Moves a queue's enqueued commands to the workers (on the title's
    /// Submit, or because the queue fills).
    fn submit(&mut self, id: u64) {
        let Some(class) = self.lanes.get(&id).map(|l| l.class) else {
            return;
        };
        // A class that had nothing waiting starts from now, not from the
        // credit it left behind.
        if !self
            .lanes
            .values()
            .any(|l| l.class == class && !l.reads.is_empty())
        {
            self.clock[class] = self.clock[class].max(self.now);
        }
        let Some(lane) = self.lanes.get_mut(&id) else {
            return;
        };
        if lane.reads.is_empty() {
            lane.clock = lane.clock.max(self.lane_now[class]);
        }
        let now = Stamp::now();
        for command in std::mem::take(&mut lane.unsubmitted) {
            let seq = self.next_seq;
            self.next_seq += 1;
            match command {
                Command::Read(request, into) => lane.reads.push_back((seq, request, now, into)),
                Command::Status(mut status) => {
                    status.submitted = now;
                    lane.statuses.push_back((seq, status));
                }
            }
        }
        lane.flush();
        stats::depth(self.lanes.values().map(|l| l.reads.len()).sum());
    }
}

impl Lane {
    fn new(priority: i8, capacity: u16) -> Lane {
        Lane {
            class: priority.clamp(-1, 1).wrapping_add(1) as usize,
            capacity: usize::from(capacity),
            clock: 0,
            unsubmitted: Vec::new(),
            reads: VecDeque::new(),
            statuses: VecDeque::new(),
            running: BTreeMap::new(),
            failures: BTreeMap::new(),
            closed: false,
        }
    }

    /// Requests and status entries held, submitted or not.
    fn entries(&self) -> usize {
        self.unsubmitted.len() + self.reads.len() + self.statuses.len() + self.running.len()
    }

    /// Writes the status entries whose earlier reads have all finished.
    fn flush(&mut self) {
        while let Some(&(seq, _)) = self.statuses.front() {
            let waiting = self.reads.front().map(|r| r.0);
            if waiting.into_iter().chain(self.running.first_key_value().map(|r| *r.0)).any(|s| s < seq) {
                return;
            }
            let Some((_, status)) = self.statuses.pop_front() else {
                return;
            };
            let later = self.failures.split_off(&seq);
            let first = std::mem::replace(&mut self.failures, later)
                .into_values()
                .next();
            status
                .entry()
                .store(first.unwrap_or(S_OK), Ordering::Release);
            stats::status_written(status.submitted);
        }
    }
}

/// Staging bytes a request holds while it runs: what it buffers between
/// the file and the destination. Raw reads go straight to their
/// destination, memory sources need none (as on the console).
fn staging_bytes(request: &Request) -> u64 {
    let buffered = request.options & (ZLIB | BCPACK) != 0;
    if buffered && request.options & MEMORY_SOURCE == 0 {
        u64::from(request.source_size)
    } else {
        0
    }
}

/// Ends a queue: what was not started is dropped, and this waits for the
/// reads already running (they write title memory).
fn close_lane(id: u64) {
    let Some(scheduler) = scheduler() else {
        return;
    };
    let mut lanes = scheduler.lock();
    let Lanes { lanes: queues, destinations, .. } = &mut *lanes;
    let Some(lane) = queues.get_mut(&id) else {
        return;
    };
    lane.closed = true;
    for command in lane.unsubmitted.drain(..) {
        if let Command::Read(r, _) = command { destinations.remove(r.address_destination()); }
    }
    for (_, r, _, _) in lane.reads.drain(..) { destinations.remove(r.address_destination()); }
    lane.statuses.clear(); // releases their arrays
    while lanes.lanes.get(&id).is_some_and(|l| !l.running.is_empty()) {
        lanes = scheduler
            .finished
            .wait(lanes)
            .unwrap_or_else(|e| e.into_inner());
    }
    lanes.lanes.remove(&id);
    scheduler.finished.notify_all();
}

/// A read request as the title builds it, 0x48 bytes.
#[repr(C)]
#[derive(Clone, Copy)]
struct Request {
    options: u64,
    /// An address, or with `PAGE_DESTINATION` an array of 64 KiB page
    /// numbers (such a request fails, [`execute`]).
    destination: *mut c_void,
    /// With `PAGE_DESTINATION`, the low 16 bits are where in the first page
    /// the destination starts.
    _page_offset: u64,
    destination_size: u32,
    /// Our file object, or with `MEMORY_SOURCE` an address.
    source: *const c_void,
    offset: u64,
    source_size: u32,
    /// Compressed size between two decompression stages; unused here.
    intermediate_size: u32,
    /// Matched by cancellation; the title leaves it 0.
    tag: u64,
    name: *const c_char,
}

impl Request {
    /// The range of title memory the read writes, if it names it by address
    /// (not with `PAGE_DESTINATION`).
    fn address_destination(&self) -> Option<(usize, usize)> {
        (self.options & PAGE_DESTINATION == 0).then_some((self.destination as usize, self.destination_size as usize))
    }
}

/// Whether a read the layer serves, enqueued and not finished or dropped,
/// writes title memory in `[at, at + len)` by address: the streaming
/// allocator's question before it hands a released block out again
/// (`larp_gpu::pager` `install`).
pub fn destination_in_flight(at: usize, len: usize) -> bool {
    let Some(scheduler) = scheduler() else {
        return false;
    };
    scheduler.lock().destinations.meets(at, len)
}

// Request options.
/// Inflate zlib (RFC 1950) data.
const ZLIB: u64 = 1;
/// Bits 1-4: decode BCPack data of this BC format number (0: none).
const BCPACK: u64 = 0xf << 1;
/// The destination is physical pages: the title's streaming pager's pool
/// named its pages so, and it does not run (`larp_gpu::pager`), so every
/// read names its destination by address. A request with it fails, said
/// once ([`execute`]).
const PAGE_DESTINATION: u64 = 1 << 21;
const MEMORY_SOURCE: u64 = 1 << 22;
// Bits 5-20 select a further transform, bit 23 a source in physical pages;
// The title's packages need neither, so requests with them fail.

enum Command {
    /// A read, with where its address destination lies, asked at its
    /// enqueue (`larp_gpu::mips::destination`; none for page
    /// destinations): from then on the request names that memory, and one
    /// in a mip handle's transient buffer holds the buffer's memory until
    /// the request has run (`larp_gpu::mips::landed`) or is dropped
    /// unrun (a queue closed).
    Read(Request, Option<Destination>),
    Status(Status),
}


/// A status entry to write, holding a reference on its array.
struct Status {
    array: Array,
    index: u32,
    /// When the title submitted it.
    submitted: Stamp,
}

impl Drop for Status {
    fn drop(&mut self) {
        release(self.array);
    }
}

impl Status {
    fn entry(&self) -> &AtomicI32 {
        // SAFETY: we hold a reference; the index was checked when enqueued.
        &unsafe { &*self.array }.state.entries[self.index as usize]
    }
}

extern "system" fn enqueue_request(this: QueueRef, request: *const Request) {
    // SAFETY: the title passes its request (null tolerated).
    let Some(&request) = (unsafe { request.as_ref() }) else {
        return;
    };
    let into = request
        .address_destination()
        .map(|(at, len)| larp_gpu::mips::destination(at, len));
    queue(this, Command::Read(request, into));
}

extern "system" fn enqueue_status(this: QueueRef, array: Array, index: u32) {
    // SAFETY: the title passes an array we created (null tolerated).
    let Some(entries) = (unsafe { array.as_ref() }).map(|a| &a.state.entries) else {
        return;
    };
    let Some(entry) = entries.get(index as usize) else {
        tracing::warn!(index, "dstorage: status entry out of range");
        return;
    };
    entry.store(E_PENDING, Ordering::Release);
    add_ref_instance(array);
    queue(
        this,
        Command::Status(Status {
            array,
            index,
            submitted: Stamp::now(),
        }),
    );
}

/// Adds a command to the queue; blocks while the queue is full. A queue's
/// requests start at the title's Submit and not before.
///
/// The title fills a batch of up to 4,095 requests into a queue of 4,159
/// (`g_xmem_stream_batch_request_limit` 4095, set by sub_1428CB7D0; the
/// queue line in the log says its capacity) and only at its own Submit
/// (`xmem_pager_submit_vfn` 0x1400E88F0) makes their destinations: first
/// `xmem_pager_flush` 0x140F2C470 maps the batch's pages in its CPU window
/// (`XMemMapPhysicalPagesScatter`) and its GPU window (the page-mapping
/// copies) and writes each mapped page's physical frame into
/// `g_xmem_pager_page_frames` (`xmem_pager_set_page_frame` 0x1455AA6A0,
/// called only there), the array a page-destination request names; then
/// it enqueues the status entry and submits. A request started before
/// that reads the page array of the last mapping of those pages (no code
/// clears an entry when a page is unmapped: `xmem_pager_take_page_frame`
/// 0x14221BA60 leaves it) or zeros (`filled`), and an address destination
/// in the CPU window is written before its pages are mapped there: the
/// bytes go to the pages of the range's previous owner, and the pages the
/// title's resource gets keep what they held. The title sees the request
/// complete all the same and places the resource.
///
/// A queue submits on its own only when it is full and the title could
/// otherwise wait for room forever (never with the title's batches, which
/// fit).
fn queue(this: QueueRef, command: Command) {
    // SAFETY: a queue we created and the title still holds.
    let id = unsafe { &*this }.state.id;
    let Some(scheduler) = scheduler() else {
        return;
    };
    let mut lanes = scheduler.lock();
    loop {
        let Some(lane) = lanes.lanes.get(&id).filter(|l| !l.closed) else {
            return; // closed: dropped (a status releases its array)
        };
        // One slot stays free, as the console's count of empty slots says.
        if lane.entries() + 1 < lane.capacity.max(2) {
            break;
        }
        // Full with commands the title has not submitted: nothing would
        // ever make room. They go now.
        if !lane.unsubmitted.is_empty() {
            lanes.submit(id);
            scheduler.work.notify_all();
            continue;
        }
        lanes = scheduler
            .finished
            .wait(lanes)
            .unwrap_or_else(|e| e.into_inner());
    }
    let Lanes { lanes: queues, destinations, .. } = &mut *lanes;
    let Some(lane) = queues.get_mut(&id) else {
        return;
    };
    if let Command::Read(r, _) = &command { destinations.add(r.address_destination()); }
    lane.unsubmitted.push(command);
}

extern "system" fn submit(this: QueueRef) {
    let _zone = larp_tracy::zone!("dstorage: the title submits");
    // SAFETY: as above.
    let id = unsafe { &*this }.state.id;
    let Some(scheduler) = scheduler() else {
        return;
    };
    let mut lanes = scheduler.lock();
    let pending = lanes.lanes.get(&id).map_or(0, |l| l.unsubmitted.len());
    tracing::trace!(commands = pending, "dstorage: submit");
    lanes.submit(id);
    scheduler.work.notify_all();
}

/// Ends the queue whatever its reference count: what was not started never
/// completes, and this returns once the reads already running have
/// finished. The title calls this, not `Release`.
extern "system" fn close(this: QueueRef) {
    // SAFETY: as above.
    close_lane(unsafe { &*this }.state.id);
}

/// Says why a request failed; its result.
fn fail(request: &Request, hr: HRESULT, why: &str) -> HRESULT {
    tracing::warn!(
        options = format_args!("{:#x}", request.options),
        offset = request.offset,
        source_size = request.source_size,
        destination_size = request.destination_size,
        intermediate_size = request.intermediate_size,
        tag = request.tag,
        name = text(request.name),
        hr = format_args!("{:#010x}", hr as u32),
        "dstorage: request failed: {why}"
    );
    hr
}

/// Whether raw HDD reads should use the persistent SSD stream cache.
fn raw_cache_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("LARP_DSTORAGE_RAW_CACHE")
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "on" | "yes"))
            .unwrap_or(false)
    })
}

/// Maximum raw HDD read size admitted to the persistent SSD cache (1..=16 MiB).
fn raw_cache_max_bytes() -> usize {
    static MAX: OnceLock<usize> = OnceLock::new();
    *MAX.get_or_init(|| {
        std::env::var("LARP_DSTORAGE_RAW_CACHE_MAX_MB")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(4)
            .clamp(1, 16) * 1024 * 1024
    })
}

/// Stable key for Hydra's bounded ring SSD cache. File identity includes the
/// resolved archive basename, size and modification time; request identity
/// includes the exact transform and source/destination ranges.
fn hydra_cache_key(request: &Request) -> Option<super::bcpack_cache::CacheKey> {
    if request.options & MEMORY_SOURCE != 0 || request.source.is_null() {
        return None;
    }
    // SAFETY: file requests point to an Instance<File> created by open_file.
    let file = unsafe { &*request.source.cast::<Instance<File>>() };
    let file_id = super::bcpack_cache::file_cache_id(&file.state.files.first, &file.state.path);
    if file_id == 0 { return None; }
    let compressed = request.options & (ZLIB | BCPACK);
    if compressed == 0 {
        if !raw_cache_enabled() || !hdd_storage_mode(&file.state) || request.source_size == 0
            || request.source_size as usize > raw_cache_max_bytes()
            || request.source_size > request.destination_size { return None; }
        return Some(super::bcpack_cache::CacheKey {
            file_id, offset: request.offset, source_size: request.source_size,
            dest_size: request.source_size, transform: 0, intermediate_size: 0,
        });
    }
    Some(super::bcpack_cache::CacheKey {
        file_id, offset: request.offset, source_size: request.source_size,
        // The current larp-formats BCPack decoder has a single stable BC7
        // dictionary interpretation; there is no WD1 fix toggle in this tree.
        // Keep the transform key limited to the actual requested codecs.
        dest_size: request.destination_size, transform: compressed as u32,
        intermediate_size: if request.options & ZLIB != 0 { request.intermediate_size } else { 0 },
    })
}

/// Reads, inflates and/or unpacks, and writes one request; how it was
/// served.
fn execute(request: &Request, into: Option<&Destination>) -> Result<Served, HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: request", "{} B", request.destination_size);
    let options = request.options;
    let fail = |hr: HRESULT, why: &str| fail(request, hr, why);
    if options & PAGE_DESTINATION != 0 {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::error!(
                options = format_args!("{options:#x}"),
                destination_size = request.destination_size,
                name = text(request.name),
                "dstorage: requests that name their destination by physical pages are not supported: they fail \
                 with their destinations unwritten"
            );
        });
        return Err(E_NOTIMPL);
    }
    if options & !(ZLIB | BCPACK | MEMORY_SOURCE) != 0 {
        return Err(fail(E_NOTIMPL, "unsupported options"));
    }
    if request.source.is_null() || request.destination.is_null() {
        return Err(fail(E_INVALIDARG, "no source or destination"));
    }
    let bc = ((options & BCPACK) >> 1) as u8;
    let size = request.destination_size as usize;
    if options & (ZLIB | BCPACK) == 0 {
        if request.source_size > request.destination_size {
            return Err(fail(E_INVALIDARG, "source larger than destination"));
        }
        let size = request.source_size as usize;
        // Optional persistent raw-HDD cache. The cache directory should live
        // on SSD; misses still read the original archive and enqueue a bounded
        // background store write without blocking the streaming worker.
        let ring_cache = super::bcpack_cache::BcpackCache::global();
        let ring_key = ring_cache.and_then(|_| hydra_cache_key(request));
        if let (Some(cache), Some(key)) = (ring_cache, ring_key)
            && let Some(entry) = cache.lookup(&key)
        {
            let mut missed = false;
            let result = into_destination(request, into, size, |out| {
                if let Some(n) = cache.try_read_entry(&key, entry, out) && n == size { Ok(n) }
                else { missed = true; Err(E_PENDING) }
            });
            if !missed { result?; return Ok(Served::Stored); }
        }
        // The Hydra ring cache now owns raw HDD entries too; avoid duplicating
        // every payload in the legacy append-only store.
        let raw_wanted: Option<store::Wanted<'_>> = None;
        if let Some(wanted) = &raw_wanted
            && let Some(stored) = stats::timed(Phase::Store, || wanted.get())
            && stored.bytes().len() == size
        {
            let bytes = stored.bytes();
            stats::timed(Phase::Write, || {
                into_destination(request, into, size, |out| {
                    out.copy_from_slice(bytes);
                    Ok(size)
                })
            })?;
            return Ok(Served::Stored);
        }

        // A file read into a title address is bounced through host memory:
        // the copy faults into the guard like the title's own writes.
        let bounce = options & MEMORY_SOURCE == 0;
        let mut kept = None;
        let result = stats::timed(Phase::Write, || {
            into_destination(request, into, size, |out| {
                if !bounce {
                    return read_into(request, out).map(|()| size);
                }
                let mut data = vec![0; size];
                read_into(request, &mut data)?;
                out.copy_from_slice(&data);
                if let (Some(cache), Some(key)) = (ring_cache, ring_key) {
                    cache.enqueue_write(key, &data);
                }
                if let Some(wanted) = &raw_wanted {
                    kept = stats::timed(Phase::Store, || wanted.keep(&data));
                }
                Ok(size)
            })
        });
        result.map_err(|hr| fail(hr, "copying"))?;
        if let (Some(wanted), Some(kept)) = (raw_wanted, kept) {
            wanted.put(kept);
        }
        return Ok(Served::Plain);
    }
    let tables = if bc != 0 { Some(bcpack_tables()?) } else { None };
    // Hydra's bounded ring cache evicts old ranges automatically instead of
    // permanently stopping writes when the SSD cache reaches its cap.
    let ring_cache = super::bcpack_cache::BcpackCache::global();
    let ring_key = ring_cache.and_then(|_| hydra_cache_key(request));
    if let (Some(cache), Some(key)) = (ring_cache, ring_key)
        && let Some(entry) = cache.lookup(&key)
    {
        let mut missed = false;
        let result = into_destination(request, into, size, |out| {
            if let Some(n) = cache.try_read_entry(&key, entry, out) { Ok(n) }
            else { missed = true; Err(E_PENDING) }
        });
        if !missed { result?; return Ok(Served::Stored); }
    }
    // The store: a BCPack request from a file it holds is written from
    // there, through the same destination path as a decode.
    // The ring cache replaces the append-only decoded store for compressed
    // requests; keeping both would double the SSD footprint.
    let wanted: Option<store::Wanted<'_>> = None;
    let stored = wanted.as_ref().and_then(|w| stats::timed(Phase::Store, || w.get()));
    if let (Some(wanted), Some(stored)) = (&wanted, stored) {
        let bytes = stored.bytes();
        if store::check() {
            let mut decoded = vec![0; size];
            let n = unpacked_source(request, bc)
                .and_then(|source| unpack(request, bc, tables, &source, &mut decoded))
                .ok();
            wanted.checked(request, bytes, n.map(|n| &decoded[..n]));
        }
        let n = bytes.len().min(size);
        stats::timed(Phase::Write, || {
            into_destination(request, into, size, |out| {
                out[..n].copy_from_slice(&bytes[..n]);
                Ok(n)
            })
        })?;
        return Ok(Served::Stored);
    }
    let source = unpacked_source(request, bc)?;
    let mut kept = None;
    stats::timed(Phase::Write, || {
        into_destination(request, into, size, |out| {
            let n = unpack(request, bc, tables, &source, out)?;
            if let (Some(cache), Some(key)) = (ring_cache, ring_key) {
                cache.enqueue_write(key, &out[..n]);
            }
            if let Some(wanted) = &wanted {
                kept = stats::timed(Phase::Store, || wanted.keep(&out[..n]));
            }
            Ok(n)
        })
    })?;
    if let (Some(wanted), Some(kept)) = (wanted, kept) {
        wanted.put(kept);
    }
    tracing::trace!(
        options = format_args!("{options:#x}"),
        offset = request.offset,
        size,
        "dstorage: request done"
    );
    Ok(Served::Decoded)
}

/// The store's name for a request's file (none for a memory source).
fn file_id(request: &Request) -> Option<&store::FileId> {
    if request.options & MEMORY_SOURCE != 0 {
        return None;
    }
    // SAFETY: a file object we created; the title keeps it open until the
    // request completes.
    unsafe { &*request.source.cast::<Instance<File>>() }
        .state
        .id
        .as_ref()
}

/// A compressed request's source as the last stage takes it: read, and
/// with zlib before BCPack (the console's order) inflated.
fn unpacked_source(request: &Request, bc: u8) -> Result<Cow<'static, [u8]>, HRESULT> {
    let source = read_source(request).map_err(|hr| fail(request, hr, "reading the source"))?;
    if bc != 0 && request.options & ZLIB != 0 {
        let mut packed = vec![0; request.intermediate_size as usize];
        let n = inflate(&source, &mut packed).map_err(|hr| fail(request, hr, "zlib"))?;
        packed.truncate(n);
        return Ok(Cow::Owned(packed));
    }
    Ok(source)
}

/// The last stage into `out` (the destination's size): BCPack with
/// `tables`, else zlib. Returns the bytes it produced.
fn unpack(request: &Request, bc: u8, tables: Option<&Tables>, source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    match tables {
        Some(tables) => stats::timed(Phase::Unpack, || bcpack::decode(bc, source, out, tables))
            .map(|()| out.len())
            .map_err(|e| fail(request, INVALID_DATA, &e.to_string())),
        None => inflate(source, out).map_err(|hr| fail(request, hr, "zlib")),
    }
}

/// Inflates a zlib stream into `out`, returning the bytes written. A stream
/// that ends short of `out` passes: the title's chunks fill it exactly, and
/// nothing says that is required.
fn inflate(source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: inflate");
    stats::timed(Phase::Inflate, || inflate_into(source, out))
}

fn inflate_into(source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    thread_local! {
        static INFLATE: std::cell::RefCell<zlib_rs::Inflate> =
            std::cell::RefCell::new(zlib_rs::Inflate::new(true, 15));
    }
    INFLATE.with_borrow_mut(|state| {
        state.reset(true);
        // `Inflate::decompress` cannot distinguish a valid empty stream from
        // an insufficient buffer when `avail_out == 0`, so use a 1-byte scratch
        // destination and verify `written <= out_len` afterward.
        let out_len = out.len();
        let mut scratch = [0u8; 1];
        let dest = if out_len == 0 { &mut scratch[..] } else { out };
        let (mut in_pos, mut out_pos) = (0usize, 0usize);
        let status = loop {
            match state.decompress(
                &source[in_pos..],
                &mut dest[out_pos..],
                zlib_rs::InflateFlush::NoFlush,
            ) {
                Ok(zlib_rs::Status::StreamEnd) => break Ok(zlib_rs::Status::StreamEnd),
                Ok(zlib_rs::Status::Ok) => {
                    let next_in = state.total_in() as usize;
                    let next_out = state.total_out() as usize;
                    if next_in == in_pos && next_out == out_pos {
                        break Ok(zlib_rs::Status::BufError);
                    }
                    in_pos = next_in;
                    out_pos = next_out;
                }
                other => break other,
            }
        };
        let written = state.total_out() as usize;
        match status {
            Ok(zlib_rs::Status::StreamEnd) if written <= out_len => Ok(written),
            other => {
                tracing::debug!(?other, "dstorage: zlib stream");
                Err(INVALID_DATA)
            }
        }
    })
}

/// The BCPack format's constant tables, parsed once for the process. If
/// they do not parse every BCPack request fails: one warning, then debug.
fn bcpack_tables() -> Result<&'static Tables, HRESULT> {
    static TABLES: OnceLock<Result<Tables, String>> = OnceLock::new();
    static WARNED: AtomicBool = AtomicBool::new(false);
    match TABLES.get_or_init(load_bcpack_tables) {
        Ok(tables) => Ok(tables),
        Err(why) if !WARNED.swap(true, Ordering::Relaxed) => {
            tracing::warn!("dstorage: BCPack requests fail: {why}");
            Err(E_NOTIMPL)
        }
        Err(_) => {
            tracing::trace!("dstorage: BCPack request failed: no tables");
            Err(E_NOTIMPL)
        }
    }
}

/// The tables larp ships with.
fn load_bcpack_tables() -> Result<Tables, String> {
    Tables::builtin().map_err(|e| format!("the built-in BCPack tables: {e}"))
}

/// A compressed request's source: borrowed from memory, or read from the
/// file.
fn read_source(request: &Request) -> Result<Cow<'static, [u8]>, HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: read the source");
    let size = request.source_size as usize;
    if request.options & MEMORY_SOURCE != 0 {
        // SAFETY: the title's source holds `size` bytes until completion.
        let bytes = unsafe { std::slice::from_raw_parts(request.source.cast(), size) };
        return Ok(Cow::Borrowed(bytes));
    }
    let mut bytes = vec![0; size];
    read_into(request, &mut bytes)?;
    Ok(Cow::Owned(bytes))
}

/// Fills `out` (the source size) from the request's file or memory.
fn read_into(request: &Request, out: &mut [u8]) -> Result<(), HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: read");
    stats::timed(Phase::Read, || read_from(request, out))
}

/// Limits concurrent archive reads independently of the workers that decode them.
struct FileReadLimit {
    available: Mutex<usize>,
    ready: Condvar,
}

impl FileReadLimit {
    fn acquire(&self) -> FileReadPermit<'_> {
        let available = self.available.lock().unwrap_or_else(|e| e.into_inner());
        let mut available = self.ready.wait_while(available, |n| *n == 0).unwrap_or_else(|e| e.into_inner());
        *available -= 1;
        FileReadPermit(self)
    }
}

struct FileReadPermit<'a>(&'a FileReadLimit);

impl Drop for FileReadPermit<'_> {
    fn drop(&mut self) {
        *self.0.available.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.0.ready.notify_one();
    }
}

/// Opt-in HDD mode: serialize physical archive reads while leaving worker
/// threads free to decode requests in parallel. This avoids seek thrashing on
/// spinning disks without imposing the same limit on SSD users.
fn hdd_storage_mode(file: &File) -> bool {
    static OVERRIDE: OnceLock<Option<bool>> = OnceLock::new();
    let override_mode = *OVERRIDE.get_or_init(|| {
        std::env::var("LARP_DSTORAGE_HDD_MODE").ok().and_then(|value| {
            match value.trim().to_ascii_lowercase().as_str() {
                "1" | "on" | "true" | "soft" => Some(true),
                "0" | "off" | "false" => Some(false),
                "auto" => None,
                _ => {
                    tracing::warn!(%value, "dstorage: invalid LARP_DSTORAGE_HDD_MODE; using automatic device detection");
                    None
                }
            }
        })
    });
    override_mode.unwrap_or(file.is_hdd)
}


/// Classify DirectStorage reads for the HDD scheduler. Urgent world/collision
/// data must be served before general archives; media is background traffic.
fn hdd_request_class(path: &str) -> u8 {
    let lower = path.to_ascii_lowercase();
    let file = lower.rsplit(['\\', '/']).next().unwrap_or("");
    if file.contains("audio") || file.contains("movies") || file.contains("movie")
        || file.contains("sfx") || file.contains("speech") || file.contains("radio")
        || file.contains("cutscene") || lower.contains("/audio/") || lower.contains("\\audio\\")
        || lower.contains("/movies/") || lower.contains("\\movies\\")
    {
        return 0;
    }
    if file == "levels.rpf" || file == "data.rpf" || file == "packs.rpf"
        || file == "common.rpf" || file.contains("navmesh") || file.contains("collision")
        || file.contains("bounds") || file.contains("physics") || file.contains("roads")
        || file.ends_with(".ybn") || file.ends_with(".ybd") || file.ends_with(".ynv")
        || file.ends_with(".ynd") || file.contains("_col_")
    {
        return 2;
    }
    1
}

#[derive(Clone, Copy)]
struct HddWaiter {
    class: u8,
    file_id: u64,
    offset: u64,
    id: u64,
}

struct HddArbiterState {
    busy: bool,
    next_id: u64,
    granted: Option<u64>,
    last_file: u64,
    last_offset: u64,
    waiters: Vec<HddWaiter>,
}

struct HddArbiter {
    state: Mutex<HddArbiterState>,
    ready: Condvar,
}

struct HddArbiterGuard<'a> { arbiter: &'a HddArbiter, file_id: u64, next_offset: u64 }

impl HddArbiter {
    const fn new() -> Self {
        Self {
            state: Mutex::new(HddArbiterState {
                busy: false, next_id: 1, granted: None, last_file: 0,
                last_offset: 0, waiters: Vec::new(),
            }),
            ready: Condvar::new(),
        }
    }

    fn acquire(&self, class: u8, file_id: u64, offset: u64, len: usize) -> HddArbiterGuard<'_> {
        let next_offset = offset.saturating_add(len as u64);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.busy && state.granted.is_none() && state.waiters.is_empty() {
            state.busy = true;
            state.last_file = file_id;
            state.last_offset = offset;
            return HddArbiterGuard { arbiter: self, file_id, next_offset };
        }
        let id = state.next_id;
        state.next_id = state.next_id.wrapping_add(1).max(1);
        state.waiters.push(HddWaiter { class, file_id, offset, id });
        loop {
            if state.granted == Some(id) {
                state.granted = None;
                state.last_file = file_id;
                state.last_offset = offset;
                return HddArbiterGuard { arbiter: self, file_id, next_offset };
            }
            state = self.ready.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn release(&self, file_id: u64, next_offset: u64) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.last_file = file_id;
        state.last_offset = next_offset;
        if state.waiters.is_empty() {
            state.busy = false;
            state.granted = None;
            return;
        }
        let best = (0..state.waiters.len()).min_by_key(|&i| {
            let w = state.waiters[i];
            let same = w.file_id == state.last_file;
            let tier = if same && w.offset >= state.last_offset { 0u8 }
                else if same { 1 } else { 2 };
            (std::cmp::Reverse(w.class), tier, w.file_id, w.offset, w.id)
        }).unwrap_or(0);
        let winner = state.waiters.swap_remove(best);
        state.busy = true;
        state.granted = Some(winner.id);
        self.ready.notify_all();
    }
}

impl Drop for HddArbiterGuard<'_> {
    fn drop(&mut self) {
        self.arbiter.release(self.file_id, self.next_offset);
    }
}

static HDD_ARBITER: HddArbiter = HddArbiter::new();

/// A small, bounded sequential read-ahead cache for HDD archive reads.
/// 16 lazily allocated 256 KiB slots (4 MiB maximum), keyed by the opened
/// DirectStorage file object and 4 KiB-aligned offset.
const HDD_READAHEAD_SLOTS: usize = 16;
const HDD_READAHEAD_BLOCK: usize = 256 * 1024;
const HDD_READAHEAD_MAX_REQ: usize = 128 * 1024;
const HDD_READAHEAD_ALIGN_MASK: u64 = !4095u64;

struct HddReadAheadSlot {
    file_id: u64,
    base: u64,
    valid_len: usize,
    eof: bool,
    last_used: u64,
    data: Option<Box<[u8]>>,
}

struct HddReadAhead {
    slots: [HddReadAheadSlot; HDD_READAHEAD_SLOTS],
    tick: u64,
}

impl HddReadAhead {
    fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| HddReadAheadSlot {
                file_id: 0,
                base: 0,
                valid_len: 0,
                eof: false,
                last_used: 0,
                data: None,
            }),
            tick: 0,
        }
    }

    fn copy_cached(&mut self, file_id: u64, offset: u64, out: &mut [u8]) -> Option<usize> {
        let end = offset.checked_add(out.len() as u64)?;
        for slot in &mut self.slots {
            if slot.file_id != file_id || slot.valid_len == 0 || offset < slot.base {
                continue;
            }
            let slot_end = slot.base.saturating_add(slot.valid_len as u64);
            if end <= slot_end {
                self.tick = self.tick.wrapping_add(1);
                slot.last_used = self.tick;
                let start = (offset - slot.base) as usize;
                out.copy_from_slice(&slot.data.as_deref()?[start..start + out.len()]);
                return Some(out.len());
            }
            if slot.eof && offset < slot_end {
                self.tick = self.tick.wrapping_add(1);
                slot.last_used = self.tick;
                let start = (offset - slot.base) as usize;
                let n = (slot.valid_len - start).min(out.len());
                out[..n].copy_from_slice(&slot.data.as_deref()?[start..start + n]);
                return Some(n);
            }
            if slot.eof && offset >= slot_end && offset < slot_end.saturating_add(HDD_READAHEAD_BLOCK as u64) {
                self.tick = self.tick.wrapping_add(1);
                slot.last_used = self.tick;
                return Some(0);
            }
        }
        None
    }
}

static HDD_READAHEAD: OnceLock<Mutex<HddReadAhead>> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HddReadAheadMode {
    Off,
    Soft,
    Full,
}

fn hdd_read_ahead_mode_from(value: Option<&str>) -> HddReadAheadMode {
    match value.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("full" | "1" | "on" | "true") => HddReadAheadMode::Full,
        Some("off" | "0" | "false") => HddReadAheadMode::Off,
        Some("soft" | "2") | None => HddReadAheadMode::Soft,
        Some(_) => HddReadAheadMode::Soft,
    }
}

fn hdd_read_ahead_enabled_for(mode: HddReadAheadMode, path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let basename = lower.rsplit(['\\', '/']).next().unwrap_or("");
    match mode {
        HddReadAheadMode::Off => false,
        HddReadAheadMode::Full => true,
        HddReadAheadMode::Soft => basename.ends_with(".ttpf") || basename == "levels.rpf",
    }
}

/// Soft mirrors Hydra's selective archive read-ahead; Full enables the same
/// bounded 16 x 256 KiB RAM cache for every HDD archive (4 MiB maximum).
fn hdd_read_ahead_enabled(path: &str) -> bool {
    static MODE: OnceLock<HddReadAheadMode> = OnceLock::new();
    let mode = *MODE.get_or_init(|| {
        let raw = std::env::var("LARP_DSTORAGE_READAHEAD").ok();
        let mode = hdd_read_ahead_mode_from(raw.as_deref());
        tracing::info!(?mode, "dstorage: HDD read-ahead mode (LARP_DSTORAGE_READAHEAD)");
        mode
    });
    hdd_read_ahead_enabled_for(mode, path)
}

/// Returns Some(bytes read) when a small request is served by the HDD
/// read-ahead cache; None means the caller should use the ordinary read path.
fn hdd_read_ahead(file: &std::fs::File, file_id: u64, offset: u64, out: &mut [u8], is_hdd: bool) -> std::io::Result<Option<usize>> {
    if out.is_empty() || out.len() > HDD_READAHEAD_MAX_REQ {
        return Ok(None);
    }
    let base = offset & HDD_READAHEAD_ALIGN_MASK;
    let rel = usize::try_from(offset - base).unwrap_or(usize::MAX);
    if rel.checked_add(out.len()).map_or(true, |end| end > HDD_READAHEAD_BLOCK) {
        return Ok(None);
    }
    let cache = HDD_READAHEAD.get_or_init(|| Mutex::new(HddReadAhead::new()));
    if let Some(n) = cache.lock().unwrap_or_else(|e| e.into_inner()).copy_cached(file_id, offset, out) {
        return Ok(Some(n));
    }

    // Only cache misses touch the disk. The permit is released before any
    // decompression, so CPU work from other workers remains parallel.
    let _permit = file_read_limit(is_hdd).map(FileReadLimit::acquire);
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(n) = cache.copy_cached(file_id, offset, out) {
        return Ok(Some(n));
    }
    let slot_idx = cache.slots.iter().position(|s| s.file_id == file_id && s.base == base)
        .or_else(|| cache.slots.iter().position(|s| s.valid_len == 0 && !s.eof))
        .unwrap_or_else(|| cache.slots.iter().enumerate().min_by_key(|(_, s)| s.last_used).map_or(0, |(i, _)| i));
    let copied;
    {
        let slot = &mut cache.slots[slot_idx];
        slot.file_id = 0;
        slot.base = base;
        slot.valid_len = 0;
        slot.eof = false;
        let data = slot.data.get_or_insert_with(|| vec![0u8; HDD_READAHEAD_BLOCK].into_boxed_slice());
        let mut filled = 0usize;
        let mut eof = false;
        while filled < HDD_READAHEAD_BLOCK {
            match file.seek_read(&mut data[filled..], base + filled as u64)? {
                0 => { eof = true; break; }
                n => filled += n,
            }
        }
        if filled == 0 {
            return Ok(Some(0));
        }
        let available = filled.saturating_sub(rel);
        let n = available.min(out.len());
        out[..n].copy_from_slice(&data[rel..rel + n]);
        copied = n;
        slot.valid_len = filled;
        slot.eof = eof;
    }
    cache.tick = cache.tick.wrapping_add(1);
    cache.slots[slot_idx].file_id = file_id;
    cache.slots[slot_idx].last_used = cache.tick;
    Ok(Some(copied))
}

fn file_read_limit(is_hdd: bool) -> Option<&'static FileReadLimit> {
    static LIMITS: [OnceLock<Option<FileReadLimit>>; 2] = [OnceLock::new(), OnceLock::new()];
    let index = usize::from(is_hdd);
    LIMITS[index].get_or_init(|| {
        let reads = match std::env::var("LARP_DSTORAGE_FILE_READS") {
            Ok(value) => match value.trim().parse::<usize>() {
                Ok(reads @ 1..=64) => reads,
                _ => {
                    tracing::warn!(%value, "dstorage: LARP_DSTORAGE_FILE_READS must be between 1 and 64");
                    return None;
                }
            },
            Err(_) if is_hdd => 1,
            Err(_) => return None,
        };
        tracing::info!(reads, is_hdd, "dstorage: concurrent archive reads limited");
        Some(FileReadLimit { available: Mutex::new(reads), ready: Condvar::new() })
    }).as_ref()
}

fn read_from(request: &Request, out: &mut [u8]) -> Result<(), HRESULT> {
    if request.options & MEMORY_SOURCE != 0 {
        // SAFETY: the title's source holds `out.len()` bytes until completion.
        out.copy_from_slice(unsafe { std::slice::from_raw_parts(request.source.cast(), out.len()) });
        return Ok(());
    }
    // SAFETY: a file object we created; the title keeps it open.
    let instance = unsafe { &*request.source.cast::<Instance<File>>() };
    let files = &instance.state.files;
    let file = files.for_thread();
    let is_hdd = hdd_storage_mode(&instance.state);
    if !is_hdd {
        let _permit = file_read_limit(false).map(FileReadLimit::acquire);
        let mut done = 0;
        while done < out.len() {
            match files.read_at(&mut out[done..], request.offset + done as u64, false) {
                Ok(0) => return Err(END_OF_FILE),
                Ok(n) => done += n,
                Err(error) => return Err(from_win32(&error)),
            }
        }
        return Ok(());
    }

    let class = hdd_request_class(&instance.state.path);
    let file_id = instance.state.cache_id;
    // Match Hydra: Direct I/O and HDD read-ahead use different physical read paths.
    // Do not let the buffered read-ahead path bypass the forced unbuffered handle.
    let read_ahead_eligible = hdd_read_ahead_enabled(&instance.state.path)
        && !matches!(files.io, Io::Direct | Io::Auto);
    let mut done = 0usize;
    while done < out.len() {
        let chunk_len = (out.len() - done).min(512 * 1024);
        let chunk = &mut out[done..done + chunk_len];
        let offset = request.offset + done as u64;
        let _hdd = HDD_ARBITER.acquire(class, file_id, offset, chunk.len());
        let result = if read_ahead_eligible && chunk.len() <= HDD_READAHEAD_MAX_REQ {
            match hdd_read_ahead(file, file_id, offset, chunk, true) {
                Ok(Some(n)) if n == chunk.len() => Ok(n),
                Ok(Some(_)) => Ok(0),
                Ok(None) => file.seek_read(chunk, offset),
                Err(error) => Err(error),
            }
        } else {
            let _permit = file_read_limit(true).map(FileReadLimit::acquire);
            files.read_at(chunk, offset, true)
        };
        drop(_hdd);
        match result {
            Ok(0) => return Err(END_OF_FILE),
            Ok(n) => done += n,
            Err(error) => return Err(from_win32(&error)),
        }
    }
    Ok(())
}

/// Runs `fill` on the destination's first `len` bytes; `fill` returns how
/// many it produced. GPU-visible destinations are host memory like the
/// rest (GPU address = CPU address), so the address is written in place.
/// `into` is where the destination lies, asked at the request's enqueue
/// ([`Command::Read`]). One inside a mip handle's transient buffer
/// (`larp_gpu::mips::read_into`) is the layer's own memory: written
/// there, with nothing announced. One that is a handle, or that runs past
/// such a buffer, is no memory to write: the request fails.
fn into_destination(
    request: &Request,
    into: Option<&Destination>,
    len: usize,
    fill: impl FnOnce(&mut [u8]) -> Result<usize, HRESULT>,
) -> Result<(), HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: into the destination");
    match into {
        Some(Destination::Title) => {}
        Some(Destination::Buffer(_)) => {
            // SAFETY: the buffer holds the request's `destination_size`
            // bytes, at least `len`, and the request's hold keeps them until
            // it has run.
            let out = unsafe { std::slice::from_raw_parts_mut(request.destination.cast::<u8>(), len) };
            return fill(out).map(drop);
        }
        // (None: a page destination, which `execute` fails before.)
        Some(Destination::Refused) | None => return Err(E_INVALIDARG),
    }
    // Opens the guarded blocks. `fill` writes from user mode (a file read is
    // read beside first, see `execute`), so a block guarded again meanwhile
    // faults into the guard instead of failing the write.
    larp_gpu::kernel_write_begins(request.destination as usize, len);
    // SAFETY: the title's destination holds `destination_size` bytes, at
    // least `len`, and nothing else writes it until completion.
    let out = unsafe { std::slice::from_raw_parts_mut(request.destination.cast::<u8>(), len) };
    let done = fill(out);
    // The GPU side is told the bytes changed once they are in: `fill` reads
    // the file and decodes, and told before it a submission or a texture
    // drain that began meanwhile took the destination half written, with
    // nothing to tell it again. (After a failure too: part may be written.)
    larp_gpu::kernel_wrote(request.destination as usize, len);
    done.map(drop)
}

/// Slots by the 2020 order, which the argument shapes at
/// the title's call sites match (0x18, 0x20, 0x30 and 0x40 are called).
/// Spare slots follow, as on the factory: a method a newer interface adds
/// logs its offset instead of jumping into whatever lies past the table.
static QUEUE_VTABLE: Methods<16> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<Queue> as *const (),
    release::<Queue> as *const (),
    enqueue_request as *const (), // 0x18
    enqueue_status as *const (),  // 0x20
    missing::<5> as *const (),    // 0x28 (2020: fence signal)
    submit as *const (),          // 0x30
    missing::<7> as *const (),    // 0x38 (2020: cancel by tag)
    close as *const (),           // 0x40
    missing::<9> as *const (),    // 0x48 (2020: error event)
    missing::<10> as *const (),   // 0x50 (2020: error record)
    missing::<11> as *const (),   // 0x58 (2020: queue info)
    missing::<12> as *const (),
    missing::<13> as *const (),
    missing::<14> as *const (),
    missing::<15> as *const (),
]);

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "dstorage",
        dlls: &["xcrdapi.dll"],
        exports: vec![hle_export!(DStorageGetFactory)],
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    /// The queue's table has spare slots past the 2020 ones, each its own
    /// logging stub, so a newer method never jumps past the table.
    #[test]
    fn hdd_read_ahead_modes_match_soft_and_full_policy() {
        assert_eq!(hdd_read_ahead_mode_from(None), HddReadAheadMode::Soft);
        assert_eq!(hdd_read_ahead_mode_from(Some("soft")), HddReadAheadMode::Soft);
        assert_eq!(hdd_read_ahead_mode_from(Some("1")), HddReadAheadMode::Full);
        assert_eq!(hdd_read_ahead_mode_from(Some("full")), HddReadAheadMode::Full);
        assert_eq!(hdd_read_ahead_mode_from(Some("off")), HddReadAheadMode::Off);
        assert!(hdd_read_ahead_enabled_for(HddReadAheadMode::Soft, "G:\\levels.rpf"));
        assert!(hdd_read_ahead_enabled_for(HddReadAheadMode::Soft, "G:\\textures.ttpf"));
        assert!(!hdd_read_ahead_enabled_for(HddReadAheadMode::Soft, "G:\\audio.rpf"));
        assert!(hdd_read_ahead_enabled_for(HddReadAheadMode::Full, "G:\\audio.rpf"));
        assert!(!hdd_read_ahead_enabled_for(HddReadAheadMode::Off, "G:\\levels.rpf"));
    }

    #[test]
    fn the_queue_table_has_room_after_its_last_method() {
        let table = &QUEUE_VTABLE.0;
        assert!(table.len() >= 16, "{} slots", table.len());
        let spares = &table[12..];
        assert!(spares.iter().all(|f| !f.is_null()));
        for (i, f) in spares.iter().enumerate() {
            assert!(!spares[..i].contains(f), "spare slot {} repeats", 12 + i);
        }
    }

    fn queue_for_test() -> *mut Instance<Queue> {
        let desc = QueueDesc { source_type: 0, capacity: 8, priority: 0, name: std::ptr::null(), unknown: 1 };
        let mut raw = std::ptr::null_mut();
        assert_eq!(create_queue(std::ptr::null(), &desc, std::ptr::null(), &mut raw), S_OK);
        raw.cast()
    }

    #[test]
    fn cancelling_a_queue_leaves_an_overlapping_running_read_protected() {
        let (a, b) = (queue_for_test(), queue_for_test());
        let mut bytes = [0u8; 96];
        let source = [1u8; 32];
        let at = bytes.as_ptr() as usize;
        let r = Request {
            options: MEMORY_SOURCE, destination: bytes.as_mut_ptr().cast(), _page_offset: 0, destination_size: 32,
            source: source.as_ptr().cast(), offset: 0, source_size: 32, intermediate_size: 0, tag: 0, name: std::ptr::null(),
        };
        enqueue_request(a, &r);
        enqueue_request(b, &r);
        enqueue_request(b, &Request { destination: bytes[64..].as_mut_ptr().cast(), ..r });
        assert!(destination_in_flight(at + 64, 32));

        let scheduler = scheduler().unwrap();
        let job = {
            let mut lanes = scheduler.lock();
            // SAFETY: the test holds its newly created queue until `release`.
            let id = unsafe { (*a).state.id };
            lanes.submit(id);
            assert!(lanes.destinations.meets(at, 32));
            let job = lanes.start().expect("the submitted read");
            assert_eq!(job.lane, id);
            job
        };
        close(b);
        assert!(!destination_in_flight(at + 64, 32));
        assert!(destination_in_flight(at + 31, 1));
        scheduler.lock().finish(&job, Err(E_INVALIDARG));
        assert!(!destination_in_flight(at, 32));
        release(a);
        release(b);
    }
}

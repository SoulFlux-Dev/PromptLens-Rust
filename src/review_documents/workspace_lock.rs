//! OS-backed writer and deletion lock guard for review workspace transactions.
use super::*;

#[cfg(windows)]
thread_local! {
    // Win32 mutexes are recursive. Preserve the workspace guard's nonrecursive contract.
    static HELD_LOCKS: std::cell::RefCell<BTreeSet<String>> = Default::default();
}

pub(super) struct WorkspaceLock {
    #[cfg(unix)]
    _file: File,
    #[cfg(windows)]
    mutex: windows::Win32::Foundation::HANDLE,
    #[cfg(windows)]
    key: String,
    #[cfg(windows)]
    _directory: File,
    // Win32 mutex ownership must be released by its acquiring thread.
    #[cfg(windows)]
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}

impl WorkspaceLock {
    pub(super) fn acquire(workspace: &ReviewWorkspace) -> Result<Self, SmartPngError> {
        let path = workspace.owned("workspace.lock")?;
        let busy = || {
            error(
                "Review workspace is busy in another tab/process. Retry after its operation finishes.",
            )
        };
        #[cfg(windows)]
        {
            use std::os::windows::{
                fs::{MetadataExt, OpenOptionsExt},
                io::AsRawHandle,
            };
            use windows::Win32::{
                Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0},
                Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
                System::Threading::{CreateMutexW, WaitForSingleObject},
            };
            // A child file held open blocks Windows directory renames, even with delete
            // sharing. Pin only the directory, with full sharing, and lock its identity.
            let directory = OpenOptions::new()
                .access_mode(0x80) // FILE_READ_ATTRIBUTES
                .share_mode(7) // FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
                .custom_flags(0x02000000 | 0x00200000) // BACKUP_SEMANTICS | OPEN_REPARSE_POINT
                .open(path.parent().ok_or_else(|| error("Invalid workspace lock path"))?)
                .map_err(io)?;
            let metadata = directory.metadata().map_err(io)?;
            if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0 {
                return Err(error("Redirected workspace lock directory"));
            }
            let mut identity = BY_HANDLE_FILE_INFORMATION::default();
            // SAFETY: directory owns the handle and identity is a correctly sized output.
            unsafe { GetFileInformationByHandle(HANDLE(directory.as_raw_handle()), &mut identity) }
                .map_err(|err| error(err.to_string()))?;
            let key = format!(
                "Global\\SoulSnip.Workspace.{}.{}.{}",
                identity.dwVolumeSerialNumber, identity.nFileIndexHigh, identity.nFileIndexLow
            );
            if HELD_LOCKS.with(|held| held.borrow().contains(&key)) {
                return Err(busy());
            }
            let wide: Vec<u16> = key.encode_utf16().chain(Some(0)).collect();
            // SAFETY: wide is null-terminated and remains alive for this call. The
            // non-inherited handle is owned by the guard after a successful zero-time wait.
            let mutex = unsafe { CreateMutexW(None, false, windows::core::PCWSTR(wide.as_ptr())) }
                .map_err(|err| error(err.to_string()))?;
            let status = unsafe { WaitForSingleObject(mutex, 0) };
            if status != WAIT_OBJECT_0 && status != WAIT_ABANDONED {
                // SAFETY: `mutex` is a valid owned handle that was not acquired, so close it now.
                unsafe {
                    let _ = CloseHandle(mutex);
                }
                return Err(busy());
            }
            // Abandonment grants ownership too. Callers still validate the persisted catalog.
            HELD_LOCKS.with(|held| held.borrow_mut().insert(key.clone()));
            Ok(Self { mutex, key, _directory: directory, _thread: std::marker::PhantomData })
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            let mut options = OpenOptions::new();
            options.read(true).write(true).create(true).truncate(false);
            options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
            let file = options.open(&path).map_err(|_| busy())?;
            use std::os::fd::AsRawFd;
            // SAFETY: File owns the descriptor. Nonblocking exclusive flock lasts until close,
            // including after directory detachment. Never unlink a possibly replaced pathname.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
                return Err(busy());
            }
            Ok(Self { _file: file })
        }
    }
}

#[cfg(windows)]
impl Drop for WorkspaceLock {
    fn drop(&mut self) {
        use windows::Win32::{Foundation::CloseHandle, System::Threading::ReleaseMutex};
        // SAFETY: this guard owns the mutex on the current thread and is not Send.
        unsafe {
            let _ = ReleaseMutex(self.mutex);
            let _ = CloseHandle(self.mutex);
        }
        HELD_LOCKS.with(|held| held.borrow_mut().remove(&self.key));
    }
}

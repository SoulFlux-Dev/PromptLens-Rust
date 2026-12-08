//! Recoverable review workspace deletion and anchored filesystem access.
use super::*;
use std::ffi::{OsStr, OsString};
use std::io::Read;

#[cfg(test)]
type DeletionHook = std::cell::RefCell<Option<Box<dyn FnOnce(&Path)>>>;

#[cfg(test)]
thread_local! {
    static TEST_CLEANUP_FAILURE: std::cell::Cell<bool> = Default::default();
    static TEST_AFTER_VALIDATE: DeletionHook = Default::default();
    static TEST_BEFORE_DETACH: DeletionHook = Default::default();
    static TEST_BEFORE_EMPTY_REMOVE: DeletionHook = Default::default();
}

#[derive(Clone, Debug)]
pub struct PendingWorkspaceDeletion {
    pub ticket: PathBuf,
    id: String,
    pub last_error: String,
}

impl ReviewWorkspace {
    #[cfg(test)]
    pub(crate) fn fail_next_deletion_cleanup_for_test() {
        TEST_CLEANUP_FAILURE.with(|flag| flag.set(true));
    }
    /// The atomic move is the deletion transition. Cleanup failure yields a retry ticket.
    pub fn delete_directory(&self) -> Result<Option<PendingWorkspaceDeletion>, SmartPngError> {
        let root = self.root()?;
        if root.extension().and_then(|s| s.to_str()) != Some("soulsnip") {
            return Err(error("Deletion requires an owned .soulsnip folder."));
        }
        let parent =
            AnchoredDirectory::open(root.parent().ok_or_else(|| error("Invalid workspace root"))?)
                .map_err(io)?;
        // Retain the verified filesystem object, not just its mutable pathname.
        let mut source = parent.detachable_child(root.file_name().unwrap()).map_err(io)?;
        let lock = WorkspaceLock::acquire(self)?;
        self.assert_current()?;
        if source.read_bytes(OsStr::new("workspace.id")).map_err(io)?.as_deref()
            != Some(self.id.as_bytes())
            || source.read_bytes(OsStr::new(CATALOG)).map_err(io)? != self.disk_catalog
        {
            return Err(error("Workspace identity changed before deletion"));
        }
        // Reject already redirected descendants before committing any deletion.
        validate_tree(root)?;
        #[cfg(test)]
        TEST_AFTER_VALIDATE.with(|hook| {
            if let Some(hook) = hook.borrow_mut().take() {
                hook(root);
            }
        });
        let name = format!(".{}.delete.soulsnip", self.id);
        match parent.mkdir(OsStr::new(&name)) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(io(err)),
        }
        let ticket = parent.child(OsStr::new(&name)).map_err(io)?;
        let pending = PendingWorkspaceDeletion {
            ticket: ticket.path.clone(),
            id: self.id.clone(),
            last_error: String::new(),
        };
        if ticket.entries().map_err(io)?.is_empty() {
            let mut marker = ticket.file(OsStr::new("workspace.id"), true).map_err(io)?;
            marker.write_all(self.id.as_bytes()).map_err(io)?;
            marker.sync_all().map_err(io)?;
        } else {
            pending.verify_anchor(&ticket)?;
            if ticket
                .entries()
                .map_err(io)?
                .iter()
                .any(|name| name != "workspace.id" && name != "contents.identity")
            {
                return Err(error("A previous deletion is pending. Retry its cleanup first."));
            }
        }
        let identity = source.identity().map_err(io)?;
        match ticket.remove_file(OsStr::new("contents.identity")) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(io(err)),
        }
        let mut identity_file = ticket.file(OsStr::new("contents.identity"), true).map_err(io)?;
        identity_file.write_all(identity.as_bytes()).map_err(io)?;
        identity_file.sync_all().map_err(io)?;
        drop(identity_file);
        #[cfg(test)]
        TEST_BEFORE_DETACH.with(|hook| {
            if let Some(hook) = hook.borrow_mut().take() {
                hook(root);
            }
        });
        source
            .detach(&parent, root.file_name().unwrap(), &ticket, OsStr::new("contents.soulsnip"))
            .map_err(io)?;
        // Keep writer exclusion continuous from catalog validation through detachment.
        // Release by handle before cleanup, never through the original workspace pathname.
        drop(lock);
        let mut pending = pending;
        // No caller can continue writing a partially removed live workspace after this point.
        match pending.cleanup(&parent, ticket, Some(source)) {
            Ok(()) => Ok(None),
            Err(err) => {
                pending.last_error = err.to_string();
                Ok(Some(pending))
            }
        }
    }
}

fn validate_tree(root: &Path) -> Result<(), SmartPngError> {
    reject_redirect(root)?;
    for entry in fs::read_dir(root).map_err(io)? {
        let path = entry.map_err(io)?.path();
        reject_redirect(&path)?;
        if path.is_dir() {
            validate_tree(&path)?;
        }
    }
    Ok(())
}

impl PendingWorkspaceDeletion {
    pub fn discover(parent: &Path) -> Vec<Self> {
        let Ok(anchor) = AnchoredDirectory::open(parent) else {
            return Vec::new();
        };
        let Ok(entries) = anchor.entries() else {
            return Vec::new();
        };
        entries
            .into_iter()
            .filter_map(|name| {
                let text = name.to_str()?;
                let id = text.strip_prefix('.')?.strip_suffix(".delete.soulsnip")?;
                if id.is_empty() || !id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
                    return None;
                }
                let value = Self {
                    ticket: anchor.path.join(&name),
                    id: id.into(),
                    last_error: "Folder cleanup pending. Retry when files are unlocked.".into(),
                };
                value.verify().ok()?;
                Some(value)
            })
            .collect()
    }

    fn verify(&self) -> Result<(), SmartPngError> {
        let anchor = AnchoredDirectory::open(&self.ticket).map_err(io)?;
        self.verify_anchor(&anchor)
    }

    fn verify_anchor(&self, anchor: &AnchoredDirectory) -> Result<(), SmartPngError> {
        let mut marker = String::new();
        match anchor.file(OsStr::new("workspace.id"), false) {
            Ok(file) => {
                file.take(128).read_to_string(&mut marker).map_err(io)?;
            }
            // A prior cleanup can have removed only the marker before failing on the empty ticket.
            Err(err)
                if err.kind() == std::io::ErrorKind::NotFound
                    && anchor.entries().map_err(io)?.is_empty() =>
            {
                return Ok(());
            }
            Err(err) => return Err(io(err)),
        }
        if marker != self.id {
            return Err(error("Deletion ticket ownership mismatch"));
        }
        Ok(())
    }

    pub fn retry(&self) -> Result<(), SmartPngError> {
        let parent = AnchoredDirectory::open(
            self.ticket.parent().ok_or_else(|| error("Invalid deletion ticket"))?,
        )
        .map_err(io)?;
        let ticket = parent.child(self.ticket.file_name().unwrap()).map_err(io)?;
        self.cleanup(&parent, ticket, None)
    }

    fn cleanup(
        &self,
        parent: &AnchoredDirectory,
        ticket: AnchoredDirectory,
        source: Option<AnchoredDirectory>,
    ) -> Result<(), SmartPngError> {
        self.verify_anchor(&ticket)?;
        #[cfg(test)]
        if TEST_CLEANUP_FAILURE.with(|flag| flag.replace(false)) {
            return Err(error("Injected cleanup failure after the deletion transition"));
        }
        let source =
            source.map(Ok).unwrap_or_else(|| ticket.child(OsStr::new("contents.soulsnip")));
        match source {
            Ok(source) => {
                let expected =
                    ticket.read_bytes(OsStr::new("contents.identity")).map_err(io)?.ok_or_else(
                        || error("Missing deletion source identity; no files were removed"),
                    )?;
                if source.identity().map_err(io)?.as_bytes() != expected.as_slice() {
                    return Err(error("Deletion source identity changed; no files were removed"));
                }
                for entry in source.entries().map_err(io)? {
                    source.remove_tree(&entry).map_err(io)?;
                }
                drop(source);
                // After releasing the pin, only an empty-directory removal is permitted.
                ticket.remove_empty_dir(OsStr::new("contents.soulsnip")).map_err(io)?;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(io(err)),
        }
        for name in ["contents.identity", "workspace.id"] {
            match ticket.remove_file(OsStr::new(name)) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(io(err)),
            }
        }
        drop(ticket);
        #[cfg(test)]
        TEST_BEFORE_EMPTY_REMOVE.with(|hook| {
            if let Some(hook) = hook.borrow_mut().take() {
                hook(&self.ticket);
            }
        });
        parent.remove_empty_dir(self.ticket.file_name().unwrap()).map_err(io)
    }
}

/// Windows pins every ancestor against rename/replacement. Unix resolves every component
/// with openat(O_NOFOLLOW); descendants are always removed relative to these descriptors.
struct AnchoredDirectory {
    path: PathBuf,
    #[cfg(windows)]
    _pins: Vec<File>,
    #[cfg(unix)]
    handle: File,
}

impl AnchoredDirectory {
    fn identity(&self) -> std::io::Result<String> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let metadata = self.handle.metadata()?;
            Ok(format!("{}:{}", metadata.dev(), metadata.ino()))
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::{
                Foundation::HANDLE,
                Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
            };
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            // SAFETY: the pinned File owns this handle; the output struct is correctly sized.
            unsafe {
                GetFileInformationByHandle(
                    HANDLE(self._pins.last().unwrap().as_raw_handle()),
                    &mut info,
                )
            }
            .map_err(std::io::Error::other)?;
            Ok(format!(
                "{}:{}:{}",
                info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
            ))
        }
    }

    fn detachable_child(&self, name: &OsStr) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            self.child(name)
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
            let file = OpenOptions::new()
                .access_mode(0x10000 | 0x80)
                .share_mode(3)
                .custom_flags(0x02000000 | 0x00200000)
                .open(self.path.join(name))?;
            let metadata = file.metadata()?;
            if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0 {
                return Err(std::io::Error::other("Redirected deletion source"));
            }
            Ok(Self { path: self.path.join(name), _pins: vec![file] })
        }
    }

    fn detach(
        &mut self,
        parent: &Self,
        name: &OsStr,
        target: &Self,
        new_name: &OsStr,
    ) -> std::io::Result<()> {
        #[cfg(windows)]
        {
            use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
            use windows::Win32::{
                Foundation::HANDLE,
                Storage::FileSystem::{
                    FILE_RENAME_INFO, FileRenameInfo, SetFileInformationByHandle,
                },
            };
            let _ = (parent, name);
            let wide: Vec<u16> = target.path.join(new_name).as_os_str().encode_wide().collect();
            let bytes = std::mem::size_of::<FILE_RENAME_INFO>() + wide.len() * 2;
            let mut buffer = vec![0u64; bytes.div_ceil(8)];
            let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
            // SAFETY: aligned zeroed allocation includes the flexible UTF-16 tail. Source and
            // destination ancestors stay pinned; the rename acts on the verified source handle.
            unsafe {
                (*info).FileNameLength = (wide.len() * 2) as u32;
                std::ptr::copy_nonoverlapping(
                    wide.as_ptr(),
                    (*info).FileName.as_mut_ptr(),
                    wide.len(),
                );
                SetFileInformationByHandle(
                    HANDLE(self._pins.last().unwrap().as_raw_handle()),
                    FileRenameInfo,
                    info.cast(),
                    bytes as u32,
                )
                .map_err(std::io::Error::other)?;
            }
        }
        #[cfg(unix)]
        {
            // Unix cannot rename by descriptor. Compare both sides of renameat while retaining
            // the verified inode; any substituted object is preserved and never traversed.
            let identity = self.identity()?;
            if parent.child(name)?.identity()? != identity {
                return Err(std::io::Error::other("Workspace root was replaced before detachment"));
            }
            parent.rename(name, target, new_name)?;
            if target.child(new_name)?.identity()? != identity {
                return Err(std::io::Error::other(
                    "Workspace root was replaced during detachment; staged files were preserved",
                ));
            }
        }
        self.path = target.path.join(new_name);
        Ok(())
    }

    fn read_bytes(&self, name: &OsStr) -> std::io::Result<Option<Vec<u8>>> {
        match self.file(name, false) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take((MAX_CATALOG_BYTES + 1) as u64).read_to_end(&mut bytes)?;
                Ok(Some(bytes))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        }
    }

    fn remove_file(&self, name: &OsStr) -> std::io::Result<()> {
        #[cfg(windows)]
        {
            fs::remove_file(self.path.join(name))
        }
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let name = c_name(name)?;
            // SAFETY: `self.handle` is a live directory fd and `name` is a NUL-terminated CString.
            syscall(unsafe { libc::unlinkat(self.handle.as_raw_fd(), name.as_ptr(), 0) })
        }
    }

    fn remove_empty_dir(&self, name: &OsStr) -> std::io::Result<()> {
        #[cfg(windows)]
        {
            fs::remove_dir(self.path.join(name))
        }
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let name = c_name(name)?;
            // SAFETY: `self.handle` is a live directory fd and `name` is a NUL-terminated CString.
            syscall(unsafe {
                libc::unlinkat(self.handle.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR)
            })
        }
    }

    fn open(path: &Path) -> std::io::Result<Self> {
        let absolute = std::path::absolute(path)?;
        let path = absolute.as_path();
        #[cfg(windows)]
        {
            use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
            let mut pins = Vec::new();
            let mut ancestors: Vec<_> = path.ancestors().collect();
            ancestors.reverse();
            for ancestor in ancestors {
                let file = OpenOptions::new()
                    .access_mode(0x80)
                    .share_mode(3)
                    .custom_flags(0x02000000 | 0x00200000)
                    .open(ancestor)?;
                let metadata = file.metadata()?;
                if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0 {
                    return Err(std::io::Error::other("Redirected deletion ancestor"));
                }
                pins.push(file);
            }
            Ok(Self { path: path.to_path_buf(), _pins: pins })
        }
        #[cfg(unix)]
        {
            if !path.is_absolute() {
                return Err(std::io::Error::other("Deletion paths must be absolute"));
            }
            let mut anchor = Self { path: PathBuf::from("/"), handle: File::open("/")? };
            for component in path.components() {
                match component {
                    std::path::Component::RootDir => {}
                    std::path::Component::Normal(name) => anchor = anchor.child(name)?,
                    _ => return Err(std::io::Error::other("Invalid deletion ancestor")),
                }
            }
            Ok(anchor)
        }
    }

    fn child(&self, name: &OsStr) -> std::io::Result<Self> {
        #[cfg(windows)]
        {
            Self::open(&self.path.join(name))
        }
        #[cfg(unix)]
        {
            use std::os::fd::{AsRawFd, FromRawFd};
            let name_c = c_name(name)?;
            // SAFETY: valid C string and live parent descriptor; successful fd transfers to File.
            let fd = unsafe {
                libc::openat(
                    self.handle.as_raw_fd(),
                    name_c.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: `fd` is a newly opened descriptor returned by `openat` above and uniquely owned here.
            Ok(Self { path: self.path.join(name), handle: unsafe { File::from_raw_fd(fd) } })
        }
    }

    fn file(&self, name: &OsStr, create: bool) -> std::io::Result<File> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
            let file = OpenOptions::new()
                .read(true)
                .write(create)
                .create_new(create)
                .custom_flags(0x00200000)
                .open(self.path.join(name))?;
            if file.metadata()?.file_attributes() & 0x400 != 0 {
                return Err(std::io::Error::other("Redirected deletion marker"));
            }
            Ok(file)
        }
        #[cfg(unix)]
        {
            use std::os::fd::{AsRawFd, FromRawFd};
            let name = c_name(name)?;
            let flags =
                if create { libc::O_RDWR | libc::O_CREAT | libc::O_EXCL } else { libc::O_RDONLY };
            // SAFETY: the parent descriptor and C string remain live for this call.
            let fd = unsafe {
                libc::openat(
                    self.handle.as_raw_fd(),
                    name.as_ptr(),
                    flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    0o600,
                )
            };
            if fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: `fd` is a newly opened descriptor returned by `openat` above and uniquely owned here.
            Ok(unsafe { File::from_raw_fd(fd) })
        }
    }

    fn mkdir(&self, name: &OsStr) -> std::io::Result<()> {
        #[cfg(windows)]
        {
            fs::create_dir(self.path.join(name))
        }
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let name = c_name(name)?;
            // SAFETY: `self.handle` is a live directory fd and `name` is a NUL-terminated CString.
            syscall(unsafe { libc::mkdirat(self.handle.as_raw_fd(), name.as_ptr(), 0o700) })
        }
    }

    #[cfg(unix)]
    fn rename(&self, name: &OsStr, target: &Self, new_name: &OsStr) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let name = c_name(name)?;
            let new_name = c_name(new_name)?;
            // SAFETY: Both directory fds are live and both CStrings are NUL-terminated.
            syscall(unsafe {
                libc::renameat(
                    self.handle.as_raw_fd(),
                    name.as_ptr(),
                    target.handle.as_raw_fd(),
                    new_name.as_ptr(),
                )
            })
        }
    }

    fn entries(&self) -> std::io::Result<Vec<OsString>> {
        #[cfg(windows)]
        {
            fs::read_dir(&self.path)?.map(|entry| entry.map(|e| e.file_name())).collect()
        }
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            use std::os::unix::ffi::OsStrExt;
            // SAFETY: duplicate fd is owned by the directory stream and closed exactly once.
            let fd = unsafe {
                libc::openat(
                    self.handle.as_raw_fd(),
                    c".".as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: `fd` is a valid newly opened directory descriptor; `fdopendir` takes ownership on success.
            let stream = unsafe { libc::fdopendir(fd) };
            if stream.is_null() {
                // SAFETY: `fdopendir` failed, so we still own `fd` and must close it.
                unsafe {
                    libc::close(fd);
                }
                return Err(std::io::Error::last_os_error());
            }
            let mut names = Vec::new();
            loop {
                // SAFETY: `stream` is a live `DIR*` exclusively accessed by this loop.
                let entry = unsafe { libc::readdir(stream) };
                if entry.is_null() {
                    break;
                }
                // SAFETY: `entry` is non-null and `d_name` is NUL-terminated until the next `readdir`/`closedir`.
                let bytes =
                    unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
                if bytes != b"." && bytes != b".." {
                    names.push(OsStr::from_bytes(bytes).to_os_string());
                }
            }
            // SAFETY: `stream` is non-null and closed exactly once here.
            unsafe {
                libc::closedir(stream);
            }
            Ok(names)
        }
    }

    fn remove_tree(&self, name: &OsStr) -> std::io::Result<()> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            let path = self.path.join(name);
            if fs::symlink_metadata(&path)?.file_attributes() & 0x10 != 0 {
                fs::remove_dir_all(path)
            } else {
                fs::remove_file(path)
            }
        }
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let name_c = c_name(name)?;
            match self.child(name) {
                Ok(child) => {
                    for entry in child.entries()? {
                        child.remove_tree(&entry)?;
                    }
                    // SAFETY: `self.handle` is a live directory fd and `name_c` is a NUL-terminated CString.
                    syscall(unsafe {
                        libc::unlinkat(self.handle.as_raw_fd(), name_c.as_ptr(), libc::AT_REMOVEDIR)
                    })
                }
                Err(err) if matches!(err.raw_os_error(), Some(libc::ENOTDIR | libc::ELOOP)) => {
                    // SAFETY: `self.handle` is a live directory fd and `name_c` is a NUL-terminated CString.
                    syscall(unsafe { libc::unlinkat(self.handle.as_raw_fd(), name_c.as_ptr(), 0) })
                }
                Err(err) => Err(err),
            }
        }
    }
}

#[cfg(unix)]
fn c_name(name: &OsStr) -> std::io::Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    if Path::new(name).components().count() != 1 || name == "." || name == ".." {
        return Err(std::io::Error::other("Invalid deletion child name"));
    }
    std::ffi::CString::new(name.as_bytes()).map_err(std::io::Error::other)
}
#[cfg(unix)]
fn syscall(result: libc::c_int) -> std::io::Result<()> {
    if result == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ux030_delete_excludes_concurrent_commit_until_detachment() {
        let (mut canvas, mut margin, config, mut clipboard, root) = super::super::tests::fixture();
        super::super::copy_document(&mut canvas, &mut margin, &config, &mut clipboard).unwrap();
        let workspace = canvas.review_workspace.as_ref().unwrap();
        let mut concurrent = workspace.clone();
        let folder = workspace.directory().unwrap().to_path_buf();
        TEST_BEFORE_DETACH.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move |checked| {
                let before = fs::read(checked.join(CATALOG)).unwrap();
                // Separate execution context, through the production writer and shared lock.
                std::thread::spawn(move || {
                    let error = concurrent.rename("Concurrent update").unwrap_err();
                    assert!(error.to_string().contains("busy"));
                })
                .join()
                .unwrap();
                assert_eq!(fs::read(checked.join(CATALOG)).unwrap(), before);
            }));
        });
        assert!(workspace.delete_directory().unwrap().is_none());
        assert!(!folder.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ux030_root_replacement_before_detach_cannot_delete_replacement() {
        let (mut canvas, mut margin, config, mut clipboard, root) = super::super::tests::fixture();
        super::super::copy_document(&mut canvas, &mut margin, &config, &mut clipboard).unwrap();
        let workspace = canvas.review_workspace.as_ref().unwrap();
        let folder = workspace.directory().unwrap().to_path_buf();
        let moved = root.join("moved-original.soulsnip");
        let target = moved.clone();
        TEST_BEFORE_DETACH.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move |checked| {
                #[cfg(windows)]
                assert!(
                    fs::rename(checked, &target).is_err(),
                    "Verified source must stay pinned through rename"
                );
                #[cfg(unix)]
                {
                    fs::rename(checked, &target).unwrap();
                    fs::create_dir(checked).unwrap();
                    fs::write(checked.join("replacement.txt"), b"keep").unwrap();
                }
            }))
        });
        #[cfg(windows)]
        {
            assert!(workspace.delete_directory().unwrap().is_none());
            assert!(!folder.exists());
        }
        #[cfg(unix)]
        {
            assert!(workspace.delete_directory().is_err());
            assert_eq!(fs::read(folder.join("replacement.txt")).unwrap(), b"keep");
            assert!(moved.join(CATALOG).is_file());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ux030_final_ticket_replacement_is_never_recursively_deleted() {
        let (mut canvas, mut margin, config, mut clipboard, root) = super::super::tests::fixture();
        super::super::copy_document(&mut canvas, &mut margin, &config, &mut clipboard).unwrap();
        let workspace = canvas.review_workspace.as_ref().unwrap();
        TEST_BEFORE_EMPTY_REMOVE.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(|checked| {
                assert!(fs::read_dir(checked).unwrap().next().is_none());
                fs::rename(checked, checked.with_extension("moved")).unwrap();
                fs::create_dir(checked).unwrap();
                fs::write(checked.join("replacement.txt"), b"keep").unwrap();
            }))
        });
        let pending = workspace
            .delete_directory()
            .unwrap()
            .expect("Nonempty replacement must remain pending");
        assert_eq!(fs::read(pending.ticket.join("replacement.txt")).unwrap(), b"keep");
        assert!(pending.retry().is_err());
        assert_eq!(fs::read(pending.ticket.join("replacement.txt")).unwrap(), b"keep");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ux030_redirect_swap_after_validation_cannot_delete_outside_files() {
        let (mut canvas, mut margin, config, mut clipboard, root) = super::super::tests::fixture();
        super::super::copy_document(&mut canvas, &mut margin, &config, &mut clipboard).unwrap();
        let workspace = canvas.review_workspace.as_ref().unwrap();
        let folder = workspace.directory().unwrap().to_path_buf();
        fs::create_dir(folder.join("context")).unwrap();
        fs::write(folder.join("context/inside.txt"), b"inside").unwrap();
        let outside = root.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep.txt"), b"keep").unwrap();
        let target = outside.clone();
        TEST_AFTER_VALIDATE.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move |checked| {
                fs::rename(checked.join("context"), checked.join("old-context")).unwrap();
                let redirect = checked.join("context");
                #[cfg(unix)]
                std::os::unix::fs::symlink(&target, &redirect).unwrap();
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    assert!(
                        std::process::Command::new("cmd")
                            .args(["/C", "mklink", "/J"])
                            .arg(&redirect)
                            .arg(&target)
                            .creation_flags(0x08000000)
                            .output()
                            .unwrap()
                            .status
                            .success()
                    );
                }
            }))
        });
        assert!(workspace.delete_directory().unwrap().is_none());
        assert!(!folder.exists());
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"keep");
        fs::remove_dir_all(root).unwrap();
    }
}

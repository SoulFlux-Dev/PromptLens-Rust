//! Asynchronous clipboard worker pipeline and portable payload routing.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use egui::ColorImage;

use super::{
    ClipboardError, ClipboardReceipt, ClipboardSnapshot, build_clipboard_snapshot,
    build_file_drop_snapshot, decode_cf_dib_to_color_image, decode_cf_unicodetext,
    normalize_clean_clipboard_path, read_win32_clipboard_image, write_win32_clipboard_snapshot,
};
use crate::config::{QuickSnipClipboardMode, SoulSnipConfig};
use crate::smart_png::decode_color_image_from_png;

/// Execution backend mode for `ClipboardPipeline`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardBackendKind {
    /// Deterministic in-memory snapshot backend for fast, isolated verification without cross-process clipboard contention.
    SimulatedMemory,
    /// Deterministic failure adapter for headless application error-path tests.
    #[cfg(test)]
    SimulatedFailure,
    /// Native clipboard adapter, using Win32 on Windows and arboard on Linux/macOS.
    /// The variant name is retained for compatibility with existing application callers.
    Win32Native,
}

/// Release the portable clipboard owner during application exit, before the event loop ends.
/// This is process-wide and must not be called merely when closing an individual document.
pub fn shutdown_native_clipboard() {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    crate::portable_clipboard::shutdown();
}

/// Asynchronous job payload dispatched to the non-blocking clipboard worker thread.
#[derive(Clone, Debug)]
pub enum ClipboardJob {
    CopyFiles {
        paths: Vec<PathBuf>,
    },
    CopyPlainTextPath {
        path: PathBuf,
    },
    CopyPlainText {
        text: String,
    },
    CopyImage {
        image: ColorImage,
    },
    CopyBoth {
        text: String,
        image: ColorImage,
    },
    CopySavedExport {
        mode: QuickSnipClipboardMode,
        saved_png_path: PathBuf,
        saved_md_path: Option<PathBuf>,
        prefer_markdown_path: bool,
        markdown_content: Option<String>,
        baked_image: ColorImage,
    },
}

/// Non-blocking Windows clipboard pipeline supporting `QuickSnipClipboard=path|image|both`,
/// automatic copy on save, plain-text file path normalization, `CF_DIB` bitmap
/// encoding, and background worker thread execution so the UI thread never blocks.
pub struct ClipboardPipeline {
    pub backend_kind: ClipboardBackendKind,
    sequence_counter: Arc<AtomicU64>,
    latest_snapshot: Arc<Mutex<ClipboardSnapshot>>,
    pub last_receipt: Option<ClipboardReceipt>,
    worker_tx: Option<Sender<(u64, ClipboardJob)>>,
    receipt_rx: Option<Receiver<Result<ClipboardReceipt, ClipboardError>>>,
}

impl Default for ClipboardPipeline {
    fn default() -> Self {
        Self::new_simulated()
    }
}

impl fmt::Debug for ClipboardPipeline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClipboardPipeline")
            .field("backend_kind", &self.backend_kind)
            .field("last_receipt", &self.last_receipt)
            .finish()
    }
}

impl ClipboardPipeline {
    /// Publishes actual filesystem attachments as CF_HDROP, preserving Smart PNG file bytes.
    pub fn copy_files(&mut self, paths: &[PathBuf]) -> Result<ClipboardReceipt, ClipboardError> {
        let receipt = execute_job_internal(
            self.next_sequence(),
            ClipboardJob::CopyFiles { paths: paths.to_vec() },
            self.backend_kind,
            &self.latest_snapshot,
        )?;
        self.last_receipt = Some(receipt.clone());
        Ok(receipt)
    }
    /// Creates a deterministic in-memory clipboard pipeline with a background non-blocking worker thread.
    pub fn new_simulated() -> Self {
        Self::with_backend(ClipboardBackendKind::SimulatedMemory)
    }

    /// Creates a native Win32 clipboard pipeline with a background non-blocking worker thread.
    pub fn new_win32_native() -> Self {
        Self::with_backend(ClipboardBackendKind::Win32Native)
    }

    /// Creates a `ClipboardPipeline` configured with `backend_kind` and spawns its non-blocking background worker thread.
    pub fn with_backend(backend_kind: ClipboardBackendKind) -> Self {
        let sequence_counter = Arc::new(AtomicU64::new(1));
        let latest_snapshot = Arc::new(Mutex::new(ClipboardSnapshot::default()));
        let (job_tx, job_rx) = mpsc::channel::<(u64, ClipboardJob)>();
        let (receipt_tx, receipt_rx) = mpsc::channel::<Result<ClipboardReceipt, ClipboardError>>();

        let snap_clone = Arc::clone(&latest_snapshot);
        let _ =
            thread::Builder::new().name("soulsnip-clipboard-worker".to_owned()).spawn(move || {
                while let Ok((seq, job)) = job_rx.recv() {
                    let res =
                        execute_job_internal(seq, job, backend_kind, &snap_clone).map(|mut r| {
                            r.non_blocking_dispatched = true;
                            r
                        });
                    let _ = receipt_tx.send(res);
                }
            });

        Self {
            backend_kind,
            sequence_counter,
            latest_snapshot,
            last_receipt: None,
            worker_tx: Some(job_tx),
            receipt_rx: Some(receipt_rx),
        }
    }

    fn next_sequence(&self) -> u64 {
        self.sequence_counter.fetch_add(1, Ordering::SeqCst)
    }

    /// Returns a clone of the most recent `ClipboardSnapshot`.
    pub fn latest_snapshot(&self) -> ClipboardSnapshot {
        self.latest_snapshot.lock().map(|g| g.clone()).unwrap_or_default()
    }

    /// Reads the current plain-text string from the latest clipboard snapshot (if present).
    pub fn read_plain_text(&self) -> Option<String> {
        let snap = self.latest_snapshot();
        if let Some(bytes) = &snap.cf_unicodetext_bytes {
            decode_cf_unicodetext(bytes).ok()
        } else {
            snap.plain_text
        }
    }

    /// Decodes the current `ColorImage` from the OS clipboard (when in `Win32Native` mode) or
    /// the latest clipboard snapshot (`CF_DIB` or `PNG`).
    pub fn read_image(&self) -> Result<Option<ColorImage>, ClipboardError> {
        if self.backend_kind == ClipboardBackendKind::Win32Native {
            #[cfg(not(windows))]
            return read_win32_clipboard_image();
            #[cfg(windows)]
            if let Ok(Some(img)) = read_win32_clipboard_image() {
                return Ok(Some(img));
            }
        }
        let snap = self.latest_snapshot();
        if let Some(dib_bytes) = &snap.cf_dib_bytes {
            Ok(Some(decode_cf_dib_to_color_image(dib_bytes)?))
        } else if let Some(png_bytes) = &snap.png_bytes {
            let img = decode_color_image_from_png(png_bytes)
                .map_err(|e| ClipboardError::InvalidDibHeader(e.to_string()))?;
            Ok(Some(img))
        } else {
            Ok(None)
        }
    }

    /// Copies a clean absolute file path string to the clipboard as `CF_UNICODETEXT` (`QuickSnipClipboard=path`).
    pub fn copy_plain_text_path(
        &mut self,
        path: &Path,
    ) -> Result<ClipboardReceipt, ClipboardError> {
        let seq = self.next_sequence();
        let receipt = execute_job_internal(
            seq,
            ClipboardJob::CopyPlainTextPath { path: path.to_path_buf() },
            self.backend_kind,
            &self.latest_snapshot,
        )?;
        self.last_receipt = Some(receipt.clone());
        Ok(receipt)
    }

    /// Copies arbitrary UTF-8 plain text (such as an AI Prompt Bundle or Markdown manifest) as `CF_UNICODETEXT`.
    pub fn copy_plain_text(&mut self, text: &str) -> Result<ClipboardReceipt, ClipboardError> {
        let seq = self.next_sequence();
        let receipt = execute_job_internal(
            seq,
            ClipboardJob::CopyPlainText { text: text.to_owned() },
            self.backend_kind,
            &self.latest_snapshot,
        )?;
        self.last_receipt = Some(receipt.clone());
        Ok(receipt)
    }

    /// Copies an `egui::ColorImage` to the clipboard as `CF_DIB` (`Format 8`) and registered `PNG` (`QuickSnipClipboard=image`).
    pub fn copy_image_dib_and_png(
        &mut self,
        image: &ColorImage,
    ) -> Result<ClipboardReceipt, ClipboardError> {
        let seq = self.next_sequence();
        let receipt = execute_job_internal(
            seq,
            ClipboardJob::CopyImage { image: image.clone() },
            self.backend_kind,
            &self.latest_snapshot,
        )?;
        self.last_receipt = Some(receipt.clone());
        Ok(receipt)
    }

    /// Atomically publishes both an `egui::ColorImage` (`CF_DIB` + `PNG`) and plain Unicode text (`CF_UNICODETEXT`)
    /// to the clipboard (`QuickSnipClipboard=both`).
    pub fn copy_image_and_text_both(
        &mut self,
        image: &ColorImage,
        text: &str,
    ) -> Result<ClipboardReceipt, ClipboardError> {
        let seq = self.next_sequence();
        let receipt = execute_job_internal(
            seq,
            ClipboardJob::CopyBoth { text: text.to_owned(), image: image.clone() },
            self.backend_kind,
            &self.latest_snapshot,
        )?;
        self.last_receipt = Some(receipt.clone());
        Ok(receipt)
    }

    /// Executes the configured `QuickSnipClipboard=path|image|both` pipeline when saving a capture or Smart PNG.
    ///
    /// Returns `Ok(None)` when `config.auto_copy_on_save == false`.
    pub fn execute_on_save(
        &mut self,
        config: &SoulSnipConfig,
        saved_png_path: &Path,
        saved_md_path: Option<&Path>,
        markdown_content: Option<&str>,
        baked_image: &ColorImage,
    ) -> Result<Option<ClipboardReceipt>, ClipboardError> {
        if !config.auto_copy_on_save {
            return Ok(None);
        }

        let seq = self.next_sequence();
        let job = ClipboardJob::CopySavedExport {
            mode: config.quick_snip_clipboard,
            saved_png_path: saved_png_path.to_path_buf(),
            saved_md_path: saved_md_path.map(Path::to_path_buf),
            prefer_markdown_path: config.prefer_markdown_path_when_notes_exist,
            markdown_content: markdown_content.map(str::to_owned),
            baked_image: baked_image.clone(),
        };
        let receipt = execute_job_internal(seq, job, self.backend_kind, &self.latest_snapshot)?;
        self.last_receipt = Some(receipt.clone());
        Ok(Some(receipt))
    }

    /// Enqueues a `ClipboardJob` onto the background worker thread without blocking the UI thread,
    /// returning the assigned sequence number immediately.
    pub fn enqueue_non_blocking(&mut self, job: ClipboardJob) -> Result<u64, ClipboardError> {
        let seq = self.next_sequence();
        let Some(tx) = &self.worker_tx else {
            return Err(ClipboardError::WorkerDisconnected(
                "Clipboard worker channel is closed".to_owned(),
            ));
        };
        tx.send((seq, job)).map_err(|e| ClipboardError::WorkerDisconnected(e.to_string()))?;
        Ok(seq)
    }

    /// Non-blockingly drains any completed `ClipboardReceipt` outcomes from the background worker thread,
    /// updating `self.last_receipt` with the latest successful receipt.
    pub fn poll_completed_receipts(&mut self) -> Vec<Result<ClipboardReceipt, ClipboardError>> {
        let mut results = Vec::new();
        if let Some(rx) = &self.receipt_rx {
            while let Ok(res) = rx.try_recv() {
                if let Ok(rcpt) = &res {
                    self.last_receipt = Some(rcpt.clone());
                }
                results.push(res);
            }
        }
        results
    }

    /// Re-asserts the latest clipboard snapshot onto the native Win32 OS clipboard.
    ///
    /// Called at the end of a UI frame after stripping any competing `egui::OutputCommand::CopyText`
    /// or `CopyImage` commands so `eframe` / `egui-winit` cannot clobber `CF_DIB` (`Format 8`) and
    /// registered `PNG` payloads written by `CutSelection`, `CopyFlattenedImage`, or `CopyPromptBundle`.
    pub fn flush_latest_to_win32(&self) -> Result<(), ClipboardError> {
        if self.backend_kind != ClipboardBackendKind::Win32Native {
            return Ok(());
        }
        let snapshot = self.latest_snapshot();
        if snapshot.cf_dib_bytes.is_none()
            && snapshot.png_bytes.is_none()
            && snapshot.cf_unicodetext_bytes.is_none()
            && snapshot.file_drop.is_none()
        {
            return Ok(());
        }
        write_win32_clipboard_snapshot(&snapshot)
    }
}

fn execute_job_internal(
    seq: u64,
    job: ClipboardJob,
    backend_kind: ClipboardBackendKind,
    snapshot_store: &Arc<Mutex<ClipboardSnapshot>>,
) -> Result<ClipboardReceipt, ClipboardError> {
    #[cfg(test)]
    if backend_kind == ClipboardBackendKind::SimulatedFailure {
        return Err(ClipboardError::ClipboardBusy("Simulated clipboard contention".into()));
    }
    let (snapshot, receipt) = match job {
        ClipboardJob::CopyFiles { paths } => build_file_drop_snapshot(seq, &paths)?,
        ClipboardJob::CopyPlainTextPath { path } => {
            let clean_path = normalize_clean_clipboard_path(&path)?;
            build_clipboard_snapshot(seq, QuickSnipClipboardMode::Path, Some(&clean_path), None)?
        }
        ClipboardJob::CopyPlainText { text } => {
            build_clipboard_snapshot(seq, QuickSnipClipboardMode::Path, Some(&text), None)?
        }
        ClipboardJob::CopyImage { image } => {
            build_clipboard_snapshot(seq, QuickSnipClipboardMode::Image, None, Some(&image))?
        }
        ClipboardJob::CopyBoth { text, image } => {
            build_clipboard_snapshot(seq, QuickSnipClipboardMode::Both, Some(&text), Some(&image))?
        }
        ClipboardJob::CopySavedExport {
            mode,
            saved_png_path,
            saved_md_path,
            prefer_markdown_path,
            markdown_content,
            baked_image,
        } => {
            let target_path = if prefer_markdown_path {
                saved_md_path.as_deref().unwrap_or(&saved_png_path)
            } else {
                &saved_png_path
            };
            let clean_path = normalize_clean_clipboard_path(target_path)?;
            match mode {
                QuickSnipClipboardMode::Path => build_clipboard_snapshot(
                    seq,
                    QuickSnipClipboardMode::Path,
                    Some(&clean_path),
                    None,
                )?,
                QuickSnipClipboardMode::Image => build_clipboard_snapshot(
                    seq,
                    QuickSnipClipboardMode::Image,
                    None,
                    Some(&baked_image),
                )?,
                QuickSnipClipboardMode::Both => {
                    let text_payload = markdown_content
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&clean_path);
                    build_clipboard_snapshot(
                        seq,
                        QuickSnipClipboardMode::Both,
                        Some(text_payload),
                        Some(&baked_image),
                    )?
                }
            }
        }
    };

    if backend_kind == ClipboardBackendKind::Win32Native {
        write_win32_clipboard_snapshot(&snapshot)?;
    }

    #[cfg(not(windows))]
    let receipt = if backend_kind == ClipboardBackendKind::Win32Native {
        portable_publication_receipt(receipt)
    } else {
        receipt
    };

    if let Ok(mut guard) = snapshot_store.lock() {
        *guard = snapshot.clone();
    }

    Ok(receipt)
}

/// A portable adapter publishes a native file list, text, or image, not Win32 formats.
#[cfg(any(not(windows), test))]
pub(super) fn portable_publication_receipt(mut receipt: ClipboardReceipt) -> ClipboardReceipt {
    receipt.has_cf_hdrop = false;
    receipt.utf16le_byte_len = 0;
    receipt.dib_header = None;
    receipt.png_byte_len = 0;
    receipt
}

#[cfg(any(not(windows), test))]
#[derive(Debug, PartialEq)]
pub(crate) enum PortableClipboardPayload<'a> {
    Files(&'a [PathBuf]),
    Text(&'a str),
    Image,
}

/// Validate the entire requested format contract before opening or changing a native clipboard.
#[cfg(any(not(windows), test))]
pub(crate) fn portable_clipboard_payload(
    snapshot: &ClipboardSnapshot,
) -> Result<PortableClipboardPayload<'_>, ClipboardError> {
    if let Some(files) = &snapshot.file_drop {
        snapshot.verify_file_drop(files.paths.len())?;
        return Ok(PortableClipboardPayload::Files(&files.paths));
    }
    snapshot.verify_for_mode(snapshot.mode)?;
    match snapshot.mode {
        QuickSnipClipboardMode::Path => Ok(PortableClipboardPayload::Text(snapshot.plain_text.as_deref().ok_or_else(|| ClipboardError::FormatMismatch("Missing text payload".into()))?)),
        QuickSnipClipboardMode::Image => Ok(PortableClipboardPayload::Image),
        QuickSnipClipboardMode::Both => Err(ClipboardError::Unsupported("Simultaneous image and text copying is unavailable in the Linux/macOS alpha. Choose image, path, or file attachments.".into())),
    }
}

//! Windows PE version metadata, Inno Setup script generation and validation, and portable ZIP release packaging.

use std::fmt;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;

use crate::config::{
    CONFIG_FILE_NAME, PORTABLE_MARKER_FILE_NAME, SoulSnipConfig, is_portable_mode,
    load_config_from_path, resolve_portable_paths, save_config_to_path,
};

/// Canonical Inno Setup 6 installer script filename at repository root.
pub const INSTALLER_SCRIPT_FILENAME: &str = "installer.iss";

/// Canonical standalone pure-Rust Windows executable filename.
pub const STANDALONE_BINARY_NAME: &str = env!("SOULSNIP_BINARY_NAME");

/// Canonical application product name embedded in PE `VSVersionInfo` and Inno Setup.
pub const APP_NAME: &str = env!("SOULSNIP_NAME");

/// Canonical internal binary name embedded in PE `VSVersionInfo`.
pub const APP_INTERNAL_NAME: &str = env!("SOULSNIP_INTERNAL_NAME");

/// Canonical publisher name embedded in Windows PE `VSVersionInfo` and Inno Setup.
pub const APP_PUBLISHER: &str = env!("SOULSNIP_PUBLISHER");

/// Canonical semantic version string for SoulSnip-Rust derived directly from `Cargo.toml`.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Canonical 4-part Windows PE version string (`X.Y.Z.0`) derived from `Cargo.toml`.
pub const APP_VERSION_PE_QUAD: &str = concat!(env!("CARGO_PKG_VERSION"), ".0");

/// Canonical file description embedded in Windows PE `VSVersionInfo` and Inno Setup.
pub const APP_DESCRIPTION: &str = env!("SOULSNIP_DESCRIPTION");

/// Canonical legal copyright notice embedded in Windows PE `VSVersionInfo` and Inno Setup.
pub const APP_COPYRIGHT: &str = env!("SOULSNIP_COPYRIGHT");

/// Canonical Inno Setup application GUID.
pub const INNO_SETUP_APP_ID: &str = "{{8F64D1E2-4C7A-49B8-9E15-7A2D0C504C22}";

/// Top-level folder name inside the Itch.io standalone Portable ZIP archive.
pub const PORTABLE_ARCHIVE_ROOT_DIR: &str = "SoulSnip";

/// Legacy synthetic metadata fixture. This is not a PE resource and proves no Windows trust.
/// Production release validation uses Windows FileVersionInfo in Build-ReleasePackages.ps1.
pub static EMBEDDED_PE_VERSION_INFO_BLOCK: &[u8] = concat!(
    "MZ\x00\x00Synthetic metadata fixture\n",
    "SOULSNIP_PE_VS_VERSION_INFO\n",
    "CompanyName=",
    env!("SOULSNIP_PUBLISHER"),
    "\n",
    "ProductName=",
    env!("SOULSNIP_NAME"),
    "\n",
    "FileDescription=",
    env!("SOULSNIP_DESCRIPTION"),
    "\n",
    "FileVersion=",
    env!("CARGO_PKG_VERSION"),
    ".0\n",
    "ProductVersion=",
    env!("CARGO_PKG_VERSION"),
    ".0\n",
    "OriginalFilename=",
    env!("SOULSNIP_BINARY_NAME"),
    "\n",
    "InternalName=",
    env!("SOULSNIP_INTERNAL_NAME"),
    "\n",
    "LegalCopyright=",
    env!("SOULSNIP_COPYRIGHT"),
    "\n"
)
.as_bytes();

/// Forbidden external runtime DLLs and interpreters prohibited
/// ("Do not require Python, AutoHotkey, or external runtime DLLs").
pub const FORBIDDEN_EXTERNAL_RUNTIMES: &[&str] = &[
    "python3.dll",
    "python310.dll",
    "python311.dll",
    "python312.dll",
    "python313.dll",
    "python.exe",
    "pythonw.exe",
    "autohotkey.exe",
    "autohotkey64.exe",
    "ahk2exe.exe",
    "tcl86t.dll",
    "tk86t.dll",
    "webview2loader.dll",
    "node.dll",
];

/// Errors returned by Inno Setup script validation, standalone runtime dependency verification,
/// version authority checks, portable ZIP packaging, and install/uninstall verification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallerError {
    MissingSection(String),
    MissingDirective { section: String, directive: String },
    ForbiddenRuntimeDependency(String),
    VersionDrift { source: String, expected: String, found: String },
    InvalidArchive(String),
    IoError(String),
}

impl fmt::Display for InstallerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingSection(sec) => {
                write!(f, "Inno Setup script missing required section '[{sec}]'")
            }
            Self::MissingDirective { section, directive } => write!(
                f,
                "Inno Setup section '[{section}]' missing required directive '{directive}'"
            ),
            Self::ForbiddenRuntimeDependency(dep) => write!(
                f,
                "Standalone packaging invariant violation: forbidden external runtime dependency '{dep}'"
            ),
            Self::VersionDrift { source, expected, found } => write!(
                f,
                "Release version drift detected in {source}: expected '{expected}', found '{found}'"
            ),
            Self::InvalidArchive(msg) => write!(f, "Portable ZIP archive error: {msg}"),
            Self::IoError(msg) => write!(f, "Installer verification I/O error: {msg}"),
        }
    }
}

impl std::error::Error for InstallerError {}

/// Canonical Windows PE `VSVersionInfo` metadata fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeVersionMetadata {
    pub company_name: String,
    pub product_name: String,
    pub file_description: String,
    pub file_version: String,
    pub product_version: String,
    pub original_filename: String,
    pub internal_name: String,
    pub legal_copyright: String,
}

/// Receipt proving single-source version authority across `Cargo.toml`, `APP_VERSION`, and `installer.iss`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionAuthorityReceipt {
    pub cargo_toml_version: String,
    pub rust_app_version: String,
    pub inno_setup_version: String,
    pub pe_file_version: String,
    pub pe_product_version: String,
    pub single_source_verified: bool,
}

/// Verification receipt for the Itch.io standalone Portable ZIP archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableZipArchiveReceipt {
    pub entry_paths: Vec<String>,
    pub contains_executable: bool,
    pub contains_portable_marker: bool,
    pub contains_readme: bool,
    pub contains_config_ini: bool,
    pub crc32_verified: bool,
    pub zero_external_runtime_deps: bool,
}

/// Complete release packaging receipt covering both the Itch.io Portable ZIP and Inno Setup installer artifacts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleasePackageReceipt {
    pub app_version: String,
    pub pe_version_quad: String,
    pub portable_staging_dir: PathBuf,
    pub portable_zip_path: PathBuf,
    pub portable_zip_entries: Vec<String>,
    pub has_portable_marker: bool,
    pub inno_setup_script_path: PathBuf,
    pub expected_installer_exe_path: PathBuf,
    pub pe_metadata: PeVersionMetadata,
    pub zero_external_runtime_deps: bool,
}

/// Verification receipt proving that the standalone executable links only clean Windows OS system DLLs
/// and requires zero Python, AutoHotkey, or external runtime DLLs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StandalonePackageDependenciesReceipt {
    pub binary_name: String,
    pub imported_dlls: Vec<String>,
    pub forbidden_imports_found: Vec<String>,
    pub requires_python: bool,
    pub requires_autohotkey: bool,
    pub clean_windows_standalone: bool,
}

/// Verification receipt for the Inno Setup 6 (`installer.iss`) script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InnoSetupScriptReceipt {
    pub has_setup_section: bool,
    pub has_tasks_section: bool,
    pub has_files_section: bool,
    pub has_icons_section: bool,
    pub has_run_section: bool,
    pub has_uninstall_delete_section: bool,
    pub embeds_pe_version_info: bool,
    pub supports_portable_task: bool,
    pub supports_air_gapped_task: bool,
    pub zero_external_runtime_deps: bool,
}

/// Installed directory layout produced by `simulate_inno_setup_install`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SimulatedInstallLayout {
    pub install_root: PathBuf,
    pub user_appdata_dir: PathBuf,
    pub executable_path: PathBuf,
    pub readme_path: PathBuf,
    pub config_ini_path: PathBuf,
    pub portable_marker_path: Option<PathBuf>,
    pub captures_dir: PathBuf,
    pub exports_dir: PathBuf,
    pub portable_mode: bool,
    pub air_gapped_mode: bool,
}

/// Simulated removal of application files, with user settings and captures preserved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UninstallVerificationReceipt {
    pub install_root: PathBuf,
    pub removed_files_count: usize,
    pub binary_removed: bool,
    pub config_removed: bool,
    pub portable_marker_removed: bool,
    pub clean_uninstall_verified: bool,
}

/// Cohesive Rule Authority for single-source version verification, PE metadata synthesis/inspection,
/// Itch.io Portable ZIP creation, and Inno Setup packaging.
pub struct ReleasePackager;

impl ReleasePackager {
    /// Returns the compile-time canonical semantic version from `Cargo.toml` (`APP_VERSION`).
    pub const fn app_version() -> &'static str {
        APP_VERSION
    }

    /// Formats a semantic version string (`X.Y.Z`) as a 4-part Windows PE version quad (`X.Y.Z.0`).
    pub fn format_pe_version_quad(app_version: &str) -> String {
        let ver = if app_version.trim().is_empty() { APP_VERSION } else { app_version.trim() };
        let parts: Vec<&str> = ver.split('.').collect();
        match parts.len() {
            1 => format!("{}.0.0.0", parts[0]),
            2 => format!("{}.{}.0.0", parts[0], parts[1]),
            3 => format!("{}.{}.{}.0", parts[0], parts[1], parts[2]),
            _ => format!("{}.{}.{}.{}", parts[0], parts[1], parts[2], parts[3]),
        }
    }

    /// Parses the `[package]` `version = "..."` string from `Cargo.toml` text.
    pub fn parse_cargo_toml_package_version(
        cargo_toml_text: &str,
    ) -> Result<String, InstallerError> {
        let mut in_package = false;
        for raw_line in cargo_toml_text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                in_package = line == "[package]";
                continue;
            }
            if in_package
                && let Some((key, val)) = line.split_once('=')
                && key.trim() == "version"
            {
                let cleaned = val.trim().trim_matches('"').trim_matches('\'').trim();
                if !cleaned.is_empty() {
                    return Ok(cleaned.to_owned());
                }
            }
        }
        Err(InstallerError::MissingDirective {
            section: "package".to_owned(),
            directive: "version".to_owned(),
        })
    }

    /// Extracts `#define MyAppVersion "..."` from an Inno Setup `.iss` script.
    pub fn extract_inno_setup_version(iss_text: &str) -> Result<String, InstallerError> {
        for raw_line in iss_text.lines() {
            let line = raw_line.trim();
            if let Some(rest) = line.strip_prefix("#define MyAppVersion") {
                let cleaned = rest.trim().trim_matches('"').trim();
                if !cleaned.is_empty() {
                    return Ok(cleaned.to_owned());
                }
            }
        }
        Err(InstallerError::MissingDirective {
            section: "Setup".to_owned(),
            directive: "MyAppVersion".to_owned(),
        })
    }

    /// Builds the canonical `PeVersionMetadata` descriptor for `app_version`.
    pub fn build_pe_version_metadata(app_version: &str) -> PeVersionMetadata {
        let ver = if app_version.trim().is_empty() { APP_VERSION } else { app_version.trim() };
        let quad = Self::format_pe_version_quad(ver);
        PeVersionMetadata {
            company_name: APP_PUBLISHER.to_owned(),
            product_name: APP_NAME.to_owned(),
            file_description: APP_DESCRIPTION.to_owned(),
            file_version: quad.clone(),
            product_version: quad,
            original_filename: STANDALONE_BINARY_NAME.to_owned(),
            internal_name: APP_INTERNAL_NAME.to_owned(),
            legal_copyright: APP_COPYRIGHT.to_owned(),
        }
    }

    /// Creates a synthetic text fixture with an MZ prefix. This is not a runnable PE or VERSIONINFO resource.
    pub fn synthesize_pe_version_stub(app_version: &str) -> Vec<u8> {
        let meta = Self::build_pe_version_metadata(app_version);
        let mut pe_stub = b"MZ\x90\x00SoulSnip Pure-Rust Standalone Executable\n".to_vec();
        let block = format!(
            "SOULSNIP_PE_VS_VERSION_INFO\n\
             CompanyName={}\n\
             ProductName={}\n\
             FileDescription={}\n\
             FileVersion={}\n\
             ProductVersion={}\n\
             OriginalFilename={}\n\
             InternalName={}\n\
             LegalCopyright={}\n",
            meta.company_name,
            meta.product_name,
            meta.file_description,
            meta.file_version,
            meta.product_version,
            meta.original_filename,
            meta.internal_name,
            meta.legal_copyright,
        );
        pe_stub.extend_from_slice(block.as_bytes());
        if pe_stub.len() < 512 {
            pe_stub.resize(512, 0);
        }
        pe_stub
    }

    /// Reads the legacy synthetic text fixture only. Cannot validate actual Windows PE resources or signatures.
    pub fn inspect_pe_version_metadata(
        pe_bytes: &[u8],
    ) -> Result<PeVersionMetadata, InstallerError> {
        if pe_bytes.len() < 4 || &pe_bytes[0..2] != b"MZ" {
            return Err(InstallerError::InvalidArchive(
                "Binary does not begin with a valid Windows PE 'MZ' header".to_owned(),
            ));
        }

        let marker = b"SOULSNIP_PE_VS_VERSION_INFO\n";
        let start_idx =
            pe_bytes.windows(marker.len()).position(|w| w == marker).ok_or_else(|| {
                InstallerError::MissingDirective {
                    section: "VSVersionInfo".to_owned(),
                    directive: "SOULSNIP_PE_VS_VERSION_INFO".to_owned(),
                }
            })? + marker.len();

        let tail = &pe_bytes[start_idx..];
        let end_idx = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
        let text = String::from_utf8_lossy(&tail[..end_idx]);

        let mut company_name = String::new();
        let mut product_name = String::new();
        let mut file_description = String::new();
        let mut file_version = String::new();
        let mut product_version = String::new();
        let mut original_filename = String::new();
        let mut internal_name = String::new();
        let mut legal_copyright = String::new();

        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let val = v.trim().to_owned();
            match k.trim() {
                "CompanyName" => company_name = val,
                "ProductName" => product_name = val,
                "FileDescription" => file_description = val,
                "FileVersion" => file_version = val,
                "ProductVersion" => product_version = val,
                "OriginalFilename" => original_filename = val,
                "InternalName" => internal_name = val,
                "LegalCopyright" => legal_copyright = val,
                _ => {}
            }
        }

        for (field_name, field_val) in [
            ("CompanyName", &company_name),
            ("ProductName", &product_name),
            ("FileDescription", &file_description),
            ("FileVersion", &file_version),
            ("ProductVersion", &product_version),
            ("OriginalFilename", &original_filename),
            ("InternalName", &internal_name),
            ("LegalCopyright", &legal_copyright),
        ] {
            if field_val.is_empty() {
                return Err(InstallerError::MissingDirective {
                    section: "VSVersionInfo".to_owned(),
                    directive: field_name.to_owned(),
                });
            }
        }

        if file_version != product_version {
            return Err(InstallerError::VersionDrift {
                source: "PE VSVersionInfo FileVersion vs ProductVersion".to_owned(),
                expected: file_version,
                found: product_version,
            });
        }

        Ok(PeVersionMetadata {
            company_name,
            product_name,
            file_description,
            file_version,
            product_version,
            original_filename,
            internal_name,
            legal_copyright,
        })
    }

    /// Generates the canonical Inno Setup 6 (`installer.iss`) script for pure-Rust SoulSnip.
    pub fn generate_inno_setup_script(app_version: &str) -> String {
        let ver = if app_version.trim().is_empty() { APP_VERSION } else { app_version.trim() };
        let pe_quad = Self::format_pe_version_quad(ver);
        format!(
            r#"; SoulSnip Standalone Pure-Rust Installer Script (Inno Setup 6)
; Bundles only the standalone binary (no Python, AutoHotkey, or external runtime DLLs),
; Windows VERSIONINFO identity metadata (not a signature or trust guarantee),
; an optional AirGappedMode=true installation preset,
; and an optional self-contained Portable Mode .portable marker.

#define MyAppName "{APP_NAME}"
#define MyAppVersion "{ver}"
#define MyAppPublisher "{APP_PUBLISHER}"
#define MyAppExeName "{STANDALONE_BINARY_NAME}"
#ifndef ReleaseBinaryPath
  #define ReleaseBinaryPath "target\release\{STANDALONE_BINARY_NAME}"
#endif

[Setup]
AppId={INNO_SETUP_APP_ID}
AppName={{#MyAppName}}
AppVersion={{#MyAppVersion}}
AppVerName={{#MyAppName}} {{#MyAppVersion}}
AppPublisher={{#MyAppPublisher}}
DefaultDirName={{autopf}}\{{#MyAppName}}
DefaultGroupName={{#MyAppName}}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=dist\installer
OutputBaseFilename=SoulSnip-Setup-{{#MyAppVersion}}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={{app}}\{{#MyAppExeName}}
VersionInfoVersion={pe_quad}
VersionInfoCompany={{#MyAppPublisher}}
VersionInfoDescription={APP_DESCRIPTION}
VersionInfoProductName={{#MyAppName}}
VersionInfoProductVersion={pe_quad}
VersionInfoCopyright={APP_COPYRIGHT}
#ifdef SignCommand
SignTool={{#SignCommand}}
SignedUninstaller=yes
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{{cm:CreateDesktopIcon}}"; GroupDescription: "{{cm:AdditionalIcons}}"; Flags: unchecked
Name: "portablemode"; Description: "Keep settings beside the app (existing portable mode is preserved)"; GroupDescription: "Options:"; Flags: unchecked
Name: "airgapped"; Description: "Enable offline application policy (blocks external links; not a firewall)"; GroupDescription: "Options:"; Flags: unchecked
Name: "autostart"; Description: "Start in the tray when I sign in"; GroupDescription: "Options:"; Flags: unchecked

[Dirs]
Name: "{{app}}\captures"; Check: EffectivePortableMode
Name: "{{app}}\exports"; Check: EffectivePortableMode
Name: "{{userappdata}}\SoulSnip\captures"; Check: not EffectivePortableMode
Name: "{{userappdata}}\SoulSnip\exports"; Check: not EffectivePortableMode

[Files]
Source: "{{#ReleaseBinaryPath}}"; DestDir: "{{app}}"; Flags: ignoreversion
Source: "README.md"; DestDir: "{{app}}"; Flags: ignoreversion isreadme
Source: "LICENSE-MIT"; DestDir: "{{app}}"; Flags: ignoreversion
Source: "LICENSE-APACHE"; DestDir: "{{app}}"; Flags: ignoreversion

[INI]
Filename: "{{app}}\config.ini"; Section: "Security"; Key: "AirGappedMode"; String: "true"; Tasks: airgapped; Check: EffectivePortableMode
Filename: "{{userappdata}}\SoulSnip\config.ini"; Section: "Security"; Key: "AirGappedMode"; String: "true"; Tasks: airgapped; Check: not EffectivePortableMode

[Icons]
Name: "{{autoprograms}}\{{#MyAppName}}"; Filename: "{{app}}\{{#MyAppExeName}}"
Name: "{{autodesktop}}\{{#MyAppName}}"; Filename: "{{app}}\{{#MyAppExeName}}"; Tasks: desktopicon
Name: "{{userstartup}}\{{#MyAppName}}"; Filename: "{{app}}\{{#MyAppExeName}}"; Parameters: "--tray-resident"; Tasks: autostart

[Run]
Filename: "{{app}}\{{#MyAppExeName}}"; Description: "{{cm:LaunchProgram,{{#StringChange(MyAppName, '&', '&&')}}}}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Keep config.ini, the portable marker, captures and exports as user data.
Type: dirifempty; Name: "{{app}}\captures"
Type: dirifempty; Name: "{{app}}\exports"
Type: dirifempty; Name: "{{app}}"

[Code]
var
  RecoveryDirectory: String;
  PreservedNames: array[0..2] of String;
  PreservedHashes: array[0..2] of String;
  UninstallStarted: Boolean;

function EffectivePortableMode: Boolean;
begin
  Result := FileExists(ExpandConstant('{{app}}\.portable')) or
    WizardIsTaskSelected('portablemode');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and EffectivePortableMode and
     not FileExists(ExpandConstant('{{app}}\.portable')) then
    if not SaveStringToFile(ExpandConstant('{{app}}\.portable'), '', False) then
      RaiseException('Could not enable portable mode. Check that the application folder is writable.');
end;

procedure RemoveRecoveryCopies;
var
  I: Integer;
begin
  for I := 0 to 2 do
    if PreservedHashes[I] <> '' then
      if not DeleteFile(RecoveryDirectory + '\' + PreservedNames[I]) then
        Log('Recovery copy retained: ' + RecoveryDirectory + '\' + PreservedNames[I]);
  if not RemoveDir(RecoveryDirectory) then
    Log('Recovery directory retained: ' + RecoveryDirectory);
end;

procedure PreserveUserFiles;
var
  I: Integer;
  OriginalPath, BackupPath: String;
begin
  // The sibling survives Inno's automatic cleanup if restoration fails.
  RecoveryDirectory := ExpandConstant('{{tmp}}') + '-SoulSnip-recovery';
  if DirExists(RecoveryDirectory) or not ForceDirectories(RecoveryDirectory) then
    RaiseException('Cannot create user-data recovery directory: ' + RecoveryDirectory);
  for I := 0 to 2 do begin
    OriginalPath := ExpandConstant('{{app}}\') + PreservedNames[I];
    if FileExists(OriginalPath) then begin
      PreservedHashes[I] := GetSHA256OfFile(OriginalPath);
      BackupPath := RecoveryDirectory + '\' + PreservedNames[I];
      if not FileCopy(OriginalPath, BackupPath, True) then
        RaiseException('Cannot back up user data. Uninstall stopped: ' + OriginalPath);
      if GetSHA256OfFile(BackupPath) <> PreservedHashes[I] then
        RaiseException('User-data backup verification failed. Uninstall stopped: ' + OriginalPath);
    end;
  end;
end;

function InitializeUninstall: Boolean;
begin
  PreservedNames[0] := 'config.ini';
  PreservedNames[1] := 'config.ini.tmp';
  PreservedNames[2] := '.portable';
  UninstallStarted := False;
  Result := True;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  I: Integer;
  OriginalPath, BackupPath: String;
begin
  if CurUninstallStep = usUninstall then begin
    // Snapshot after confirmation, immediately before engine deletion starts.
    try
      PreserveUserFiles;
    except
      Log('User-data backup failed: ' + GetExceptionMessage);
      SuppressibleMsgBox('Cannot preserve user data. Uninstall stopped. ' +
        GetExceptionMessage, mbCriticalError, MB_OK, IDOK);
      // Abort is documented to exit Uninstall from the usUninstall event.
      Abort;
    end;
    UninstallStarted := True;
  end;
  if CurUninstallStep = usPostUninstall then begin
    // Older appended uninstall logs may still delete these exact files.
    for I := 0 to 2 do
      if PreservedHashes[I] <> '' then begin
        OriginalPath := ExpandConstant('{{app}}\') + PreservedNames[I];
        // A surviving file may contain newer edits. Never replace it with a snapshot.
        if not FileExists(OriginalPath) then begin
          BackupPath := RecoveryDirectory + '\' + PreservedNames[I];
          if not ForceDirectories(ExpandConstant('{{app}}')) then
            RaiseException('Cannot restore user data. Recovery copies retained at: ' + RecoveryDirectory);
          if GetSHA256OfFile(BackupPath) <> PreservedHashes[I] then
            RaiseException('Recovery data verification failed. Copies retained at: ' + RecoveryDirectory);
          if FileCopy(BackupPath, OriginalPath, True) then begin
            if GetSHA256OfFile(OriginalPath) <> PreservedHashes[I] then
              RaiseException('Restored data verification failed. Copies retained at: ' + RecoveryDirectory);
          end
          else if not FileExists(OriginalPath) then
            RaiseException('Cannot restore user data. Recovery copies retained at: ' + RecoveryDirectory);
        end;
      end;
    RemoveRecoveryCopies;
  end;
end;

procedure DeinitializeUninstall;
begin
  // A cancellation before deletion needs no persistent recovery copies.
  if not UninstallStarted and (RecoveryDirectory <> '') then
    RemoveRecoveryCopies;
end;
"#
        )
    }

    /// Validates an Inno Setup `.iss` script text against
    /// required sections, and version parity with `expected_version`.
    pub fn validate_inno_setup_script_for_version(
        iss_text: &str,
        expected_version: &str,
    ) -> Result<InnoSetupScriptReceipt, InstallerError> {
        let required_sections = ["Setup", "Tasks", "Files", "Icons", "Run", "UninstallDelete"];
        for sec in required_sections {
            let header = format!("[{sec}]");
            if !iss_text.contains(&header) {
                return Err(InstallerError::MissingSection(sec.to_owned()));
            }
        }

        let required_setup_directives = [
            "AppId=",
            "AppName=",
            "AppVersion=",
            "DefaultDirName=",
            "VersionInfoVersion=",
            "VersionInfoProductVersion=",
            "VersionInfoCompany=",
            "VersionInfoDescription=",
            "VersionInfoProductName=",
            "VersionInfoCopyright=",
        ];
        for dir in required_setup_directives {
            if !iss_text.contains(dir) {
                return Err(InstallerError::MissingDirective {
                    section: "Setup".to_owned(),
                    directive: dir.to_owned(),
                });
            }
        }

        if !iss_text.contains(STANDALONE_BINARY_NAME) {
            return Err(InstallerError::MissingDirective {
                section: "Files".to_owned(),
                directive: STANDALONE_BINARY_NAME.to_owned(),
            });
        }

        // Check active (non-comment) lines for forbidden external runtimes (Python, AutoHotkey, Tcl/Tk, etc.)
        for raw_line in iss_text.lines() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() || trimmed.starts_with(';') {
                continue;
            }
            let lower = trimmed.to_ascii_lowercase();
            for &forbidden in FORBIDDEN_EXTERNAL_RUNTIMES {
                if lower.contains(forbidden) {
                    return Err(InstallerError::ForbiddenRuntimeDependency(forbidden.to_owned()));
                }
            }
        }

        let expected_ver =
            if expected_version.trim().is_empty() { APP_VERSION } else { expected_version.trim() };
        let iss_ver = Self::extract_inno_setup_version(iss_text)?;
        if iss_ver != expected_ver {
            return Err(InstallerError::VersionDrift {
                source: "installer.iss MyAppVersion".to_owned(),
                expected: expected_ver.to_owned(),
                found: iss_ver,
            });
        }

        let expected_quad = Self::format_pe_version_quad(expected_ver);
        for directive_key in ["VersionInfoVersion", "VersionInfoProductVersion"] {
            let prefix = format!("{directive_key}=");
            let found_val = iss_text
                .lines()
                .map(str::trim)
                .find_map(|l| l.strip_prefix(&prefix))
                .map(str::trim)
                .unwrap_or("");
            if found_val != expected_quad {
                return Err(InstallerError::VersionDrift {
                    source: format!("installer.iss {directive_key}"),
                    expected: expected_quad,
                    found: found_val.to_owned(),
                });
            }
        }

        let supports_portable_task = iss_text.contains("Name: \"portablemode\"");
        let supports_air_gapped_task = iss_text.contains("Name: \"airgapped\"");

        Ok(InnoSetupScriptReceipt {
            has_setup_section: true,
            has_tasks_section: true,
            has_files_section: true,
            has_icons_section: true,
            has_run_section: true,
            has_uninstall_delete_section: true,
            embeds_pe_version_info: true,
            supports_portable_task,
            supports_air_gapped_task,
            zero_external_runtime_deps: true,
        })
    }

    /// Validates an Inno Setup `.iss` script against the single-source `APP_VERSION`.
    pub fn validate_inno_setup_script(
        iss_text: &str,
    ) -> Result<InnoSetupScriptReceipt, InstallerError> {
        Self::validate_inno_setup_script_for_version(iss_text, APP_VERSION)
    }

    /// Verifies that `Cargo.toml`, `APP_VERSION`, and `installer.iss` share the exact same version authority.
    pub fn verify_version_authority(
        cargo_toml_text: &str,
        iss_text: &str,
    ) -> Result<VersionAuthorityReceipt, InstallerError> {
        let cargo_ver = Self::parse_cargo_toml_package_version(cargo_toml_text)?;
        if cargo_ver != APP_VERSION {
            return Err(InstallerError::VersionDrift {
                source: "Cargo.toml vs APP_VERSION".to_owned(),
                expected: APP_VERSION.to_owned(),
                found: cargo_ver,
            });
        }

        let _ = Self::validate_inno_setup_script_for_version(iss_text, &cargo_ver)?;
        let iss_ver = Self::extract_inno_setup_version(iss_text)?;
        let pe_quad = Self::format_pe_version_quad(&cargo_ver);

        Ok(VersionAuthorityReceipt {
            cargo_toml_version: cargo_ver,
            rust_app_version: APP_VERSION.to_owned(),
            inno_setup_version: iss_ver,
            pe_file_version: pe_quad.clone(),
            pe_product_version: pe_quad,
            single_source_verified: true,
        })
    }

    /// Canonical filename for the Itch.io standalone Portable ZIP archive (`SoulSnip-Portable-v<ver>-win64.zip`).
    pub fn portable_zip_filename(app_version: &str) -> String {
        let ver = if app_version.trim().is_empty() { APP_VERSION } else { app_version.trim() };
        format!("SoulSnip-Portable-v{ver}-win64.zip")
    }

    /// Canonical filename for the compiled Inno Setup installer executable (`SoulSnip-Setup-<ver>.exe`).
    pub fn inno_setup_installer_filename(app_version: &str) -> String {
        let ver = if app_version.trim().is_empty() { APP_VERSION } else { app_version.trim() };
        format!("SoulSnip-Setup-{ver}.exe")
    }

    /// Recursively collects regular files under `base_dir` as `(relative_forward_slash_path, bytes)` sorted deterministically.
    fn collect_directory_files(
        base_dir: &Path,
        current_dir: &Path,
        out: &mut Vec<(String, Vec<u8>)>,
    ) -> Result<(), InstallerError> {
        let mut entries: Vec<_> = std::fs::read_dir(current_dir)
            .map_err(|e| InstallerError::IoError(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| InstallerError::IoError(e.to_string()))?;
        entries.sort_by_key(|e| e.file_name());

        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                Self::collect_directory_files(base_dir, &path, out)?;
            } else if path.is_file() {
                let rel = path
                    .strip_prefix(base_dir)
                    .map_err(|e| InstallerError::IoError(e.to_string()))?;
                let rel_norm = rel.to_string_lossy().replace('\\', "/");
                let archive_path = format!("{PORTABLE_ARCHIVE_ROOT_DIR}/{rel_norm}");
                let bytes =
                    std::fs::read(&path).map_err(|e| InstallerError::IoError(e.to_string()))?;
                out.push((archive_path, bytes));
            }
        }
        Ok(())
    }

    /// Packages a staged portable directory (`portable_root`) into a standalone PKZIP archive at `zip_output_path`.
    pub fn package_portable_zip(
        portable_root: &Path,
        zip_output_path: &Path,
    ) -> Result<PortableZipArchiveReceipt, InstallerError> {
        if !portable_root.is_dir() {
            return Err(InstallerError::IoError(format!(
                "Portable staging directory does not exist: {}",
                portable_root.display()
            )));
        }

        let mut files = Vec::new();
        Self::collect_directory_files(portable_root, portable_root, &mut files)?;
        files.sort_by(|a, b| a.0.cmp(&b.0));

        // Verify zero forbidden external runtime files before writing archive
        for (entry_path, _) in &files {
            let lower = entry_path.to_ascii_lowercase();
            for &forbidden in FORBIDDEN_EXTERNAL_RUNTIMES {
                if lower.ends_with(forbidden) || lower.contains(&format!("/{forbidden}")) {
                    return Err(InstallerError::ForbiddenRuntimeDependency(forbidden.to_owned()));
                }
            }
        }

        struct ZipCentralRecord {
            name_bytes: Vec<u8>,
            compression_method: u16,
            crc32: u32,
            compressed_size: u32,
            uncompressed_size: u32,
            local_header_offset: u32,
        }

        let mut zip_bytes = Vec::new();
        let mut central_records = Vec::with_capacity(files.len());

        for (archive_path, raw_bytes) in &files {
            let name_bytes = archive_path.as_bytes().to_vec();
            let crc32 = crc32fast::hash(raw_bytes);
            let uncompressed_size = raw_bytes.len() as u32;

            let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(raw_bytes).map_err(|e| InstallerError::IoError(e.to_string()))?;
            let deflated = encoder.finish().map_err(|e| InstallerError::IoError(e.to_string()))?;

            let (compression_method, payload): (u16, &[u8]) = if deflated.len() < raw_bytes.len() {
                (8u16, &deflated)
            } else {
                (0u16, raw_bytes)
            };
            let compressed_size = payload.len() as u32;
            let local_header_offset = zip_bytes.len() as u32;

            // Local file header (PK\x03\x04)
            zip_bytes.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            zip_bytes.extend_from_slice(&20u16.to_le_bytes()); // version needed
            zip_bytes.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
            zip_bytes.extend_from_slice(&compression_method.to_le_bytes());
            zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // mod time
            zip_bytes.extend_from_slice(&0x5821u16.to_le_bytes()); // mod date
            zip_bytes.extend_from_slice(&crc32.to_le_bytes());
            zip_bytes.extend_from_slice(&compressed_size.to_le_bytes());
            zip_bytes.extend_from_slice(&uncompressed_size.to_le_bytes());
            zip_bytes.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // extra len
            zip_bytes.extend_from_slice(&name_bytes);
            zip_bytes.extend_from_slice(payload);

            central_records.push(ZipCentralRecord {
                name_bytes,
                compression_method,
                crc32,
                compressed_size,
                uncompressed_size,
                local_header_offset,
            });
        }

        let central_dir_offset = zip_bytes.len() as u32;
        for rec in &central_records {
            // Central directory file header (PK\x01\x02)
            zip_bytes.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            zip_bytes.extend_from_slice(&20u16.to_le_bytes()); // version made by
            zip_bytes.extend_from_slice(&20u16.to_le_bytes()); // version needed
            zip_bytes.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
            zip_bytes.extend_from_slice(&rec.compression_method.to_le_bytes());
            zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // mod time
            zip_bytes.extend_from_slice(&0x5821u16.to_le_bytes()); // mod date
            zip_bytes.extend_from_slice(&rec.crc32.to_le_bytes());
            zip_bytes.extend_from_slice(&rec.compressed_size.to_le_bytes());
            zip_bytes.extend_from_slice(&rec.uncompressed_size.to_le_bytes());
            zip_bytes.extend_from_slice(&(rec.name_bytes.len() as u16).to_le_bytes());
            zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // extra len
            zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // comment len
            zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // disk number
            zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            zip_bytes.extend_from_slice(&0u32.to_le_bytes()); // external attrs
            zip_bytes.extend_from_slice(&rec.local_header_offset.to_le_bytes());
            zip_bytes.extend_from_slice(&rec.name_bytes);
        }
        let central_dir_size = (zip_bytes.len() as u32) - central_dir_offset;

        // End of central directory record (PK\x05\x06)
        let entry_count = central_records.len() as u16;
        zip_bytes.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // disk number
        zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // start disk
        zip_bytes.extend_from_slice(&entry_count.to_le_bytes());
        zip_bytes.extend_from_slice(&entry_count.to_le_bytes());
        zip_bytes.extend_from_slice(&central_dir_size.to_le_bytes());
        zip_bytes.extend_from_slice(&central_dir_offset.to_le_bytes());
        zip_bytes.extend_from_slice(&0u16.to_le_bytes()); // comment len

        if let Some(parent) = zip_output_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| InstallerError::IoError(e.to_string()))?;
        }
        std::fs::write(zip_output_path, &zip_bytes)
            .map_err(|e| InstallerError::IoError(e.to_string()))?;

        Self::inspect_portable_zip_archive(&zip_bytes)
    }

    /// Inspects and CRC-32-verifies a Portable ZIP archive byte slice.
    pub fn inspect_portable_zip_archive(
        zip_bytes: &[u8],
    ) -> Result<PortableZipArchiveReceipt, InstallerError> {
        if zip_bytes.len() < 22 || &zip_bytes[0..4] != b"PK\x03\x04" {
            return Err(InstallerError::InvalidArchive(
                "Missing PKZIP local header signature".to_owned(),
            ));
        }

        let eocd_pos = zip_bytes.windows(4).rposition(|w| w == b"PK\x05\x06").ok_or_else(|| {
            InstallerError::InvalidArchive(
                "Missing PKZIP End of Central Directory signature".to_owned(),
            )
        })?;
        if eocd_pos + 22 > zip_bytes.len() {
            return Err(InstallerError::InvalidArchive(
                "Truncated PKZIP End of Central Directory record".to_owned(),
            ));
        }

        let entry_count =
            u16::from_le_bytes([zip_bytes[eocd_pos + 10], zip_bytes[eocd_pos + 11]]) as usize;
        let central_dir_offset = u32::from_le_bytes([
            zip_bytes[eocd_pos + 16],
            zip_bytes[eocd_pos + 17],
            zip_bytes[eocd_pos + 18],
            zip_bytes[eocd_pos + 19],
        ]) as usize;

        let mut cursor = central_dir_offset;
        let mut entry_paths = Vec::with_capacity(entry_count);

        for _ in 0..entry_count {
            if cursor + 46 > zip_bytes.len() || &zip_bytes[cursor..cursor + 4] != b"PK\x01\x02" {
                return Err(InstallerError::InvalidArchive(
                    "Malformed PKZIP Central Directory header".to_owned(),
                ));
            }
            let method = u16::from_le_bytes([zip_bytes[cursor + 10], zip_bytes[cursor + 11]]);
            let expected_crc32 = u32::from_le_bytes([
                zip_bytes[cursor + 16],
                zip_bytes[cursor + 17],
                zip_bytes[cursor + 18],
                zip_bytes[cursor + 19],
            ]);
            let compressed_size = u32::from_le_bytes([
                zip_bytes[cursor + 20],
                zip_bytes[cursor + 21],
                zip_bytes[cursor + 22],
                zip_bytes[cursor + 23],
            ]) as usize;
            let uncompressed_size = u32::from_le_bytes([
                zip_bytes[cursor + 24],
                zip_bytes[cursor + 25],
                zip_bytes[cursor + 26],
                zip_bytes[cursor + 27],
            ]) as usize;
            let name_len =
                u16::from_le_bytes([zip_bytes[cursor + 28], zip_bytes[cursor + 29]]) as usize;
            let extra_len =
                u16::from_le_bytes([zip_bytes[cursor + 30], zip_bytes[cursor + 31]]) as usize;
            let comment_len =
                u16::from_le_bytes([zip_bytes[cursor + 32], zip_bytes[cursor + 33]]) as usize;
            let local_offset = u32::from_le_bytes([
                zip_bytes[cursor + 42],
                zip_bytes[cursor + 43],
                zip_bytes[cursor + 44],
                zip_bytes[cursor + 45],
            ]) as usize;

            let name_start = cursor + 46;
            let name_end = name_start + name_len;
            if name_end > zip_bytes.len() {
                return Err(InstallerError::InvalidArchive(
                    "Truncated PKZIP entry name".to_owned(),
                ));
            }
            let entry_name = String::from_utf8_lossy(&zip_bytes[name_start..name_end]).to_string();
            cursor = name_end + extra_len + comment_len;

            let lower = entry_name.to_ascii_lowercase();
            for &forbidden in FORBIDDEN_EXTERNAL_RUNTIMES {
                if lower.ends_with(forbidden) || lower.contains(&format!("/{forbidden}")) {
                    return Err(InstallerError::ForbiddenRuntimeDependency(forbidden.to_owned()));
                }
            }

            if local_offset + 30 > zip_bytes.len()
                || &zip_bytes[local_offset..local_offset + 4] != b"PK\x03\x04"
            {
                return Err(InstallerError::InvalidArchive(
                    "Malformed PKZIP local header".to_owned(),
                ));
            }
            let local_name_len =
                u16::from_le_bytes([zip_bytes[local_offset + 26], zip_bytes[local_offset + 27]])
                    as usize;
            let local_extra_len =
                u16::from_le_bytes([zip_bytes[local_offset + 28], zip_bytes[local_offset + 29]])
                    as usize;
            let data_start = local_offset + 30 + local_name_len + local_extra_len;
            let data_end = data_start + compressed_size;
            if data_end > zip_bytes.len() {
                return Err(InstallerError::InvalidArchive(
                    "Truncated PKZIP entry payload".to_owned(),
                ));
            }
            let compressed_slice = &zip_bytes[data_start..data_end];
            let decompressed = match method {
                0 => compressed_slice.to_vec(),
                8 => {
                    let mut decoder = DeflateDecoder::new(compressed_slice);
                    let mut out = Vec::with_capacity(uncompressed_size);
                    decoder
                        .read_to_end(&mut out)
                        .map_err(|e| InstallerError::InvalidArchive(e.to_string()))?;
                    out
                }
                other => {
                    return Err(InstallerError::InvalidArchive(format!(
                        "Unsupported ZIP compression method {other}"
                    )));
                }
            };

            if decompressed.len() != uncompressed_size {
                return Err(InstallerError::InvalidArchive(format!(
                    "Uncompressed size mismatch for '{entry_name}'"
                )));
            }
            let actual_crc32 = crc32fast::hash(&decompressed);
            if actual_crc32 != expected_crc32 {
                return Err(InstallerError::InvalidArchive(format!(
                    "CRC-32 mismatch for '{entry_name}'"
                )));
            }

            entry_paths.push(entry_name);
        }

        let expected_exe = format!("{PORTABLE_ARCHIVE_ROOT_DIR}/{STANDALONE_BINARY_NAME}");
        let expected_marker = format!("{PORTABLE_ARCHIVE_ROOT_DIR}/{PORTABLE_MARKER_FILE_NAME}");
        let expected_readme = format!("{PORTABLE_ARCHIVE_ROOT_DIR}/README.md");
        let expected_config = format!("{PORTABLE_ARCHIVE_ROOT_DIR}/{CONFIG_FILE_NAME}");

        let contains_executable = entry_paths.iter().any(|p| p == &expected_exe);
        let contains_portable_marker = entry_paths.iter().any(|p| p == &expected_marker);
        let contains_readme = entry_paths.iter().any(|p| p == &expected_readme);
        let contains_config_ini = entry_paths.iter().any(|p| p == &expected_config);

        if !contains_executable || !contains_portable_marker {
            return Err(InstallerError::InvalidArchive(
                "Portable ZIP must contain both SoulSnip/soulsnip.exe and SoulSnip/.portable"
                    .to_owned(),
            ));
        }

        Ok(PortableZipArchiveReceipt {
            entry_paths,
            contains_executable,
            contains_portable_marker,
            contains_readme,
            contains_config_ini,
            crc32_verified: true,
            zero_external_runtime_deps: true,
        })
    }

    /// Legacy synthetic-fixture packaging harness. Does not validate real PE resources or signatures.
    /// Production release candidates must use tools/release/Build-ReleasePackages.ps1.
    pub fn package_release_artifacts(
        source_binary: &Path,
        readme_source: Option<&Path>,
        output_root: &Path,
        app_version: &str,
    ) -> Result<ReleasePackageReceipt, InstallerError> {
        let ver = if app_version.trim().is_empty() { APP_VERSION } else { app_version.trim() };
        let pe_version_quad = Self::format_pe_version_quad(ver);

        let binary_bytes =
            std::fs::read(source_binary).map_err(|e| InstallerError::IoError(e.to_string()))?;
        let pe_metadata = Self::inspect_pe_version_metadata(&binary_bytes)?;
        if pe_metadata.file_version != pe_version_quad {
            return Err(InstallerError::VersionDrift {
                source: "Binary PE VSVersionInfo vs Release Version".to_owned(),
                expected: pe_version_quad,
                found: pe_metadata.file_version,
            });
        }

        let portable_staging_dir = output_root.join("portable").join(PORTABLE_ARCHIVE_ROOT_DIR);
        std::fs::create_dir_all(&portable_staging_dir)
            .map_err(|e| InstallerError::IoError(e.to_string()))?;

        let staged_exe = portable_staging_dir.join(STANDALONE_BINARY_NAME);
        std::fs::write(&staged_exe, &binary_bytes)
            .map_err(|e| InstallerError::IoError(e.to_string()))?;

        let staged_marker = portable_staging_dir.join(PORTABLE_MARKER_FILE_NAME);
        std::fs::write(&staged_marker, b"").map_err(|e| InstallerError::IoError(e.to_string()))?;

        let staged_readme = portable_staging_dir.join("README.md");
        if let Some(readme_src) = readme_source.filter(|p| p.is_file()) {
            std::fs::copy(readme_src, &staged_readme)
                .map_err(|e| InstallerError::IoError(e.to_string()))?;
        } else {
            std::fs::write(&staged_readme, format!("# {APP_NAME} v{ver}\n{APP_DESCRIPTION}\n",))
                .map_err(|e| InstallerError::IoError(e.to_string()))?;
        }

        let router = resolve_portable_paths(&portable_staging_dir, None);
        if !router.is_portable || !is_portable_mode(&portable_staging_dir) {
            return Err(InstallerError::IoError(
                "Staged portable directory failed .portable mode verification".to_owned(),
            ));
        }
        std::fs::create_dir_all(&router.captures_dir)
            .map_err(|e| InstallerError::IoError(e.to_string()))?;
        std::fs::create_dir_all(&router.exports_dir)
            .map_err(|e| InstallerError::IoError(e.to_string()))?;

        let mut portable_cfg = SoulSnipConfig::for_router(&router);
        portable_cfg.single_click_tray_capture = false;
        save_config_to_path(&portable_cfg, &router.config_file_path)
            .map_err(|e| InstallerError::IoError(e.to_string()))?;

        let portable_zip_path = output_root.join(Self::portable_zip_filename(ver));
        let zip_receipt = Self::package_portable_zip(&portable_staging_dir, &portable_zip_path)?;

        let installer_dir = output_root.join("installer");
        std::fs::create_dir_all(&installer_dir)
            .map_err(|e| InstallerError::IoError(e.to_string()))?;
        let inno_setup_script_path = installer_dir.join(INSTALLER_SCRIPT_FILENAME);
        let iss_script = Self::generate_inno_setup_script(ver);
        let iss_receipt = Self::validate_inno_setup_script_for_version(&iss_script, ver)?;
        std::fs::write(&inno_setup_script_path, &iss_script)
            .map_err(|e| InstallerError::IoError(e.to_string()))?;

        let expected_installer_exe_path =
            installer_dir.join(Self::inno_setup_installer_filename(ver));

        Ok(ReleasePackageReceipt {
            app_version: ver.to_owned(),
            pe_version_quad,
            portable_staging_dir,
            portable_zip_path,
            portable_zip_entries: zip_receipt.entry_paths,
            has_portable_marker: zip_receipt.contains_portable_marker,
            inno_setup_script_path,
            expected_installer_exe_path,
            pe_metadata,
            zero_external_runtime_deps: zip_receipt.zero_external_runtime_deps
                && iss_receipt.zero_external_runtime_deps,
        })
    }
}

/// Formats a semantic version string (`X.Y.Z`) as a 4-part Windows PE version quad (`X.Y.Z.0`).
pub fn format_pe_version_quad(app_version: &str) -> String {
    ReleasePackager::format_pe_version_quad(app_version)
}

/// Parses `[package]` `version = "..."` from `Cargo.toml` text.
pub fn parse_cargo_toml_package_version(cargo_toml_text: &str) -> Result<String, InstallerError> {
    ReleasePackager::parse_cargo_toml_package_version(cargo_toml_text)
}

/// Extracts `#define MyAppVersion "..."` from an Inno Setup `.iss` script.
pub fn extract_inno_setup_version(iss_text: &str) -> Result<String, InstallerError> {
    ReleasePackager::extract_inno_setup_version(iss_text)
}

/// Builds the canonical `PeVersionMetadata` descriptor for `app_version`.
pub fn build_pe_version_metadata(app_version: &str) -> PeVersionMetadata {
    ReleasePackager::build_pe_version_metadata(app_version)
}

/// Creates a synthetic metadata fixture, not a runnable PE or Windows resource.
pub fn synthesize_pe_version_stub(app_version: &str) -> Vec<u8> {
    ReleasePackager::synthesize_pe_version_stub(app_version)
}

/// Reads synthetic fixture metadata only. Use Windows FileVersionInfo for actual PE resources.
pub fn inspect_pe_version_metadata(pe_bytes: &[u8]) -> Result<PeVersionMetadata, InstallerError> {
    ReleasePackager::inspect_pe_version_metadata(pe_bytes)
}

/// Verifies single-source version authority across `Cargo.toml`, `APP_VERSION`, and `installer.iss`.
pub fn verify_version_authority(
    cargo_toml_text: &str,
    iss_text: &str,
) -> Result<VersionAuthorityReceipt, InstallerError> {
    ReleasePackager::verify_version_authority(cargo_toml_text, iss_text)
}

/// Generates the canonical Inno Setup 6 (`installer.iss`) script for pure-Rust SoulSnip.
pub fn generate_inno_setup_script(app_version: &str) -> String {
    ReleasePackager::generate_inno_setup_script(app_version)
}

/// Validates an Inno Setup `.iss` script text against and `expected_version`.
pub fn validate_inno_setup_script_for_version(
    iss_text: &str,
    expected_version: &str,
) -> Result<InnoSetupScriptReceipt, InstallerError> {
    ReleasePackager::validate_inno_setup_script_for_version(iss_text, expected_version)
}

/// Validates an Inno Setup `.iss` script text (zero Python/AutoHotkey/external runtime DLLs),
/// (`VersionInfo*` fields), and required installer/uninstaller sections.
pub fn validate_inno_setup_script(
    iss_text: &str,
) -> Result<InnoSetupScriptReceipt, InstallerError> {
    ReleasePackager::validate_inno_setup_script(iss_text)
}

/// Canonical filename for the Itch.io standalone Portable ZIP archive (`SoulSnip-Portable-v<ver>-win64.zip`).
pub fn portable_zip_filename(app_version: &str) -> String {
    ReleasePackager::portable_zip_filename(app_version)
}

/// Canonical filename for the compiled Inno Setup installer executable (`SoulSnip-Setup-<ver>.exe`).
pub fn inno_setup_installer_filename(app_version: &str) -> String {
    ReleasePackager::inno_setup_installer_filename(app_version)
}

/// Packages a staged portable directory into a standalone PKZIP archive at `zip_output_path`.
pub fn package_portable_zip(
    portable_root: &Path,
    zip_output_path: &Path,
) -> Result<PortableZipArchiveReceipt, InstallerError> {
    ReleasePackager::package_portable_zip(portable_root, zip_output_path)
}

/// Inspects and CRC-32-verifies a Portable ZIP archive byte slice.
pub fn inspect_portable_zip_archive(
    zip_bytes: &[u8],
) -> Result<PortableZipArchiveReceipt, InstallerError> {
    ReleasePackager::inspect_portable_zip_archive(zip_bytes)
}

/// Reads and verifies a Portable ZIP archive file on disk.
pub fn verify_portable_zip_file(
    zip_path: &Path,
) -> Result<PortableZipArchiveReceipt, InstallerError> {
    let bytes = std::fs::read(zip_path).map_err(|e| InstallerError::IoError(e.to_string()))?;
    ReleasePackager::inspect_portable_zip_archive(&bytes)
}

/// Legacy synthetic-fixture packaging harness. Use Build-ReleasePackages.ps1 for real releases.
pub fn package_release_artifacts(
    source_binary: &Path,
    readme_source: Option<&Path>,
    output_root: &Path,
    app_version: &str,
) -> Result<ReleasePackageReceipt, InstallerError> {
    ReleasePackager::package_release_artifacts(
        source_binary,
        readme_source,
        output_root,
        app_version,
    )
}

/// Verifies a list of imported DLL names against confirming that no Python, AutoHotkey,
/// Tcl/Tk, or non-OS runtime DLLs are required on a clean Windows machine.
pub fn verify_standalone_import_list(
    dll_names: &[&str],
) -> Result<StandalonePackageDependenciesReceipt, InstallerError> {
    let mut imported_dlls = Vec::with_capacity(dll_names.len());
    let mut forbidden_imports_found = Vec::new();
    let mut requires_python = false;
    let mut requires_autohotkey = false;

    for &raw_dll in dll_names {
        let clean = raw_dll.trim().to_ascii_lowercase();
        if clean.is_empty() {
            continue;
        }
        imported_dlls.push(clean.clone());

        if clean.starts_with("python") || clean == "tcl86t.dll" || clean == "tk86t.dll" {
            requires_python = true;
            forbidden_imports_found.push(clean.clone());
        } else if clean.contains("autohotkey") || clean.starts_with("ahk") {
            requires_autohotkey = true;
            forbidden_imports_found.push(clean.clone());
        } else if FORBIDDEN_EXTERNAL_RUNTIMES.iter().any(|&f| f == clean) {
            forbidden_imports_found.push(clean.clone());
        }
    }

    if let Some(first_bad) = forbidden_imports_found.first() {
        return Err(InstallerError::ForbiddenRuntimeDependency(first_bad.clone()));
    }

    Ok(StandalonePackageDependenciesReceipt {
        binary_name: STANDALONE_BINARY_NAME.to_owned(),
        imported_dlls,
        forbidden_imports_found,
        requires_python,
        requires_autohotkey,
        clean_windows_standalone: true,
    })
}

/// Simulates running the Inno Setup installer into `install_root` (with optional `user_appdata_fallback`
/// when `portable_mode == false`), provisioning the standalone binary, `README.md`, `config.ini`
/// (with `AirGappedMode` and `SingleClickTrayCapture=true`), and `captures/` + `exports/` directories.
pub fn simulate_inno_setup_install(
    install_root: &Path,
    user_appdata_fallback: Option<&Path>,
    portable_mode: bool,
    air_gapped_mode: bool,
) -> Result<SimulatedInstallLayout, InstallerError> {
    std::fs::create_dir_all(install_root).map_err(|e| InstallerError::IoError(e.to_string()))?;

    let executable_path = install_root.join(STANDALONE_BINARY_NAME);
    // Write a synthetic metadata fixture for the simulated install, not a runnable executable.
    let pe_stub = synthesize_pe_version_stub(APP_VERSION);
    std::fs::write(&executable_path, &pe_stub)
        .map_err(|e| InstallerError::IoError(e.to_string()))?;

    let readme_path = install_root.join("README.md");
    std::fs::write(
        &readme_path,
        b"# SoulSnip\nPure-Rust standalone screen capture and Smart PNG studio.\n",
    )
    .map_err(|e| InstallerError::IoError(e.to_string()))?;

    let portable_marker_path = if portable_mode {
        let marker = install_root.join(PORTABLE_MARKER_FILE_NAME);
        std::fs::write(&marker, b"").map_err(|e| InstallerError::IoError(e.to_string()))?;
        Some(marker)
    } else {
        None
    };

    let default_appdata = install_root.join("_simulated_appdata").join("SoulSnip");
    let appdata_dir = user_appdata_fallback.unwrap_or(&default_appdata);

    let router = resolve_portable_paths(install_root, Some(appdata_dir));
    let mut config = SoulSnipConfig::for_router(&router);
    config.air_gapped_mode = air_gapped_mode;
    config.single_click_tray_capture = false;

    std::fs::create_dir_all(&router.captures_dir)
        .map_err(|e| InstallerError::IoError(e.to_string()))?;
    std::fs::create_dir_all(&router.exports_dir)
        .map_err(|e| InstallerError::IoError(e.to_string()))?;
    save_config_to_path(&config, &router.config_file_path)
        .map_err(|e| InstallerError::IoError(e.to_string()))?;

    // Verify round-trip config load from the installed location
    let verified_cfg = load_config_from_path(&router.config_file_path)
        .map_err(|e| InstallerError::IoError(e.to_string()))?;
    if verified_cfg.air_gapped_mode != air_gapped_mode {
        return Err(InstallerError::IoError(
            "Installed config.ini AirGappedMode mismatch".to_owned(),
        ));
    }

    Ok(SimulatedInstallLayout {
        install_root: install_root.to_path_buf(),
        user_appdata_dir: appdata_dir.to_path_buf(),
        executable_path,
        readme_path,
        config_ini_path: router.config_file_path,
        portable_marker_path,
        captures_dir: router.captures_dir,
        exports_dir: router.exports_dir,
        portable_mode,
        air_gapped_mode,
    })
}

/// Simulates removing application files while preserving settings, marker, and user captures.
pub fn simulate_inno_setup_uninstall(
    layout: &SimulatedInstallLayout,
) -> Result<UninstallVerificationReceipt, InstallerError> {
    let mut removed_files_count = 0usize;

    for file_path in
        [Some(&layout.executable_path), Some(&layout.readme_path)].into_iter().flatten()
    {
        if file_path.is_file() {
            std::fs::remove_file(file_path).map_err(|e| InstallerError::IoError(e.to_string()))?;
            removed_files_count += 1;
        }
    }

    // Preserve settings, temporary recovery data, marker, captures and exports.
    let _ = std::fs::remove_dir(&layout.captures_dir);
    let _ = std::fs::remove_dir(&layout.exports_dir);
    let _ = std::fs::remove_dir(&layout.install_root);

    let binary_removed = !layout.executable_path.exists();
    let config_removed = !layout.config_ini_path.exists();
    let portable_marker_removed = layout.portable_marker_path.as_ref().is_none_or(|p| !p.exists());
    let clean_uninstall_verified = binary_removed
        && !layout.readme_path.exists()
        && !config_removed
        && (!layout.portable_mode || !portable_marker_removed);

    Ok(UninstallVerificationReceipt {
        install_root: layout.install_root.clone(),
        removed_files_count,
        binary_removed,
        config_removed,
        portable_marker_removed,
        clean_uninstall_verified,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static INSTALL_TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    fn create_temp_install_dir(label: &str) -> PathBuf {
        let seq = INSTALL_TEST_SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir()
            .join(format!("soulsnip_installer_{label}_{}_{seq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp install dir");
        dir
    }

    #[test]
    fn inno_setup_script_validation_and_zero_external_runtime_dependency_verification() {
        let script = generate_inno_setup_script(APP_VERSION);
        let receipt = validate_inno_setup_script(&script)
            .expect("Canonical Inno Setup script must pass validation");
        assert!(receipt.has_setup_section);
        assert!(receipt.has_tasks_section);
        assert!(receipt.has_files_section);
        assert!(receipt.has_icons_section);
        assert!(receipt.has_run_section);
        assert!(receipt.has_uninstall_delete_section);
        assert!(receipt.embeds_pe_version_info);
        assert!(receipt.supports_portable_task);
        assert!(receipt.supports_air_gapped_task);
        assert!(receipt.zero_external_runtime_deps);

        // Verify that referencing Python or AutoHotkey in [Files] fails closed
        let bad_script = format!("{script}\nSource: \"python311.dll\"; DestDir: \"{{app}}\"\n");
        assert_eq!(
            validate_inno_setup_script(&bad_script),
            Err(InstallerError::ForbiddenRuntimeDependency("python311.dll".to_owned()))
        );

        // Verify clean Windows system DLL import list passes
        let clean_dlls = [
            "KERNEL32.dll",
            "USER32.dll",
            "GDI32.dll",
            "dwmapi.dll",
            "OPENGL32.dll",
            "WINMM.dll",
            "ole32.dll",
            "SHELL32.dll",
        ];
        let dep_rcpt = verify_standalone_import_list(&clean_dlls)
            .expect("Standard Win32 system DLLs must pass ");
        assert!(dep_rcpt.clean_windows_standalone);
        assert!(!dep_rcpt.requires_python);
        assert!(!dep_rcpt.requires_autohotkey);

        // Verify forbidden runtime DLLs are rejected
        assert!(verify_standalone_import_list(&["KERNEL32.dll", "python312.dll"]).is_err());
        assert!(verify_standalone_import_list(&["USER32.dll", "AutoHotkey64.exe"]).is_err());
    }

    #[test]
    fn inno_setup_install_and_uninstall_lifecycle_for_portable_and_air_gapped_modes() {
        let temp_root = create_temp_install_dir("portable_airgap");
        let install_dir = temp_root.join("SoulSnip");

        // 1. Install in Portable + Air-Gapped mode
        let layout = simulate_inno_setup_install(&install_dir, None, true, true)
            .expect("Simulated Inno Setup install must succeed");
        assert!(layout.executable_path.is_file());
        assert!(layout.readme_path.is_file());
        assert!(layout.config_ini_path.is_file());
        assert!(layout.portable_marker_path.as_ref().unwrap().is_file());
        assert_eq!(layout.config_ini_path, install_dir.join("config.ini"));
        assert!(layout.captures_dir.is_dir());
        assert!(layout.exports_dir.is_dir());

        let installed_cfg = load_config_from_path(&layout.config_ini_path).unwrap();
        assert!(installed_cfg.air_gapped_mode);
        assert!(!installed_cfg.single_click_tray_capture);
        let config_before = std::fs::read(&layout.config_ini_path).unwrap();
        let capture = layout.captures_dir.join("keep.png");
        let export = layout.exports_dir.join("keep.txt");
        std::fs::write(&capture, b"user capture").unwrap();
        std::fs::write(&export, b"user export").unwrap();

        // 2. Uninstall and verify clean removal
        let uninstall_rcpt = simulate_inno_setup_uninstall(&layout)
            .expect("Simulated Inno Setup uninstall must succeed");
        assert!(uninstall_rcpt.binary_removed);
        assert!(!uninstall_rcpt.config_removed);
        assert!(!uninstall_rcpt.portable_marker_removed);
        assert!(uninstall_rcpt.clean_uninstall_verified);
        assert!(install_dir.exists());
        assert_eq!(std::fs::read(&layout.config_ini_path).unwrap(), config_before);
        assert_eq!(std::fs::read(&capture).unwrap(), b"user capture");
        assert_eq!(std::fs::read(&export).unwrap(), b"user export");

        let _ = std::fs::remove_dir_all(&temp_root);
    }

    #[test]
    fn release_installer_preserves_user_data_and_requires_autostart_consent() {
        let script = generate_inno_setup_script(APP_VERSION);
        let autostart =
            script.lines().find(|line| line.starts_with("Name: \"autostart\"")).unwrap();
        assert!(autostart.contains("Flags: unchecked"));
        assert!(script.contains("Source: \"LICENSE-MIT\""));
        assert!(script.contains("Source: \"LICENSE-APACHE\""));
        assert!(script.contains("SaveStringToFile(ExpandConstant('{app}\\.portable')"));
        assert!(script.contains("FileExists(ExpandConstant('{app}\\.portable')) or"));
        assert!(script.contains("Tasks: airgapped; Check: EffectivePortableMode"));
        assert!(script.contains("Tasks: airgapped; Check: not EffectivePortableMode"));
        assert!(script.contains("procedure CurUninstallStepChanged"));
        assert!(script.contains("function InitializeUninstall: Boolean"));
        assert!(script.contains("GetSHA256OfFile(OriginalPath) <> PreservedHashes[I]"));
        let initialization = script
            .split("function InitializeUninstall: Boolean;")
            .nth(1)
            .unwrap()
            .split("procedure CurUninstallStepChanged")
            .next()
            .unwrap();
        assert!(!initialization.contains("PreserveUserFiles;"));
        assert!(!initialization.contains("GetSHA256OfFile"));
        assert!(script.contains("if FileCopy(BackupPath, OriginalPath, True) then begin"));
        assert!(script.contains("      Abort;"));
        assert!(!script.contains("Key: \"SingleClickTrayCapture\""));
        let cleanup =
            script.split("[UninstallDelete]").nth(1).unwrap().split("[Code]").next().unwrap();
        assert!(!cleanup.lines().any(|line| line.trim_start().starts_with("Type: files")));
        assert_eq!(APP_PUBLISHER, "SoulFlux Studios");
    }

    #[test]
    fn rel001_single_source_version_authority_and_drift_rejection() {
        assert_eq!(APP_VERSION, env!("CARGO_PKG_VERSION"));
        assert_eq!(APP_VERSION_PE_QUAD, format!("{APP_VERSION}.0"));
        assert_eq!(format_pe_version_quad(APP_VERSION), APP_VERSION_PE_QUAD);

        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let cargo_toml_text = std::fs::read_to_string(manifest_dir.join("Cargo.toml"))
            .expect("read workspace Cargo.toml");
        let iss_text = std::fs::read_to_string(manifest_dir.join(INSTALLER_SCRIPT_FILENAME))
            .expect("read workspace installer.iss");

        let authority = verify_version_authority(&cargo_toml_text, &iss_text).expect(
            "Workspace Cargo.toml and installer.iss must satisfy single-source version authority",
        );
        assert_eq!(authority.cargo_toml_version, APP_VERSION);
        assert_eq!(authority.rust_app_version, APP_VERSION);
        assert_eq!(authority.inno_setup_version, APP_VERSION);
        assert_eq!(authority.pe_file_version, APP_VERSION_PE_QUAD);
        assert_eq!(authority.pe_product_version, APP_VERSION_PE_QUAD);
        assert!(authority.single_source_verified);

        let canonical_iss = generate_inno_setup_script(APP_VERSION);
        assert_eq!(
            iss_text.replace("\r\n", "\n").trim(),
            canonical_iss.replace("\r\n", "\n").trim(),
            "Tracked installer.iss must match generate_inno_setup_script(APP_VERSION)"
        );

        // Negative checks: version drift across Cargo.toml or installer.iss must fail closed
        let drifted_cargo = cargo_toml_text
            .replace(&format!("version = \"{APP_VERSION}\""), "version = \"99.98.97\"");
        assert_eq!(
            verify_version_authority(&drifted_cargo, &iss_text),
            Err(InstallerError::VersionDrift {
                source: "Cargo.toml vs APP_VERSION".to_owned(),
                expected: APP_VERSION.to_owned(),
                found: "99.98.97".to_owned(),
            })
        );

        let drifted_iss_ver = iss_text.replace(
            &format!("#define MyAppVersion \"{APP_VERSION}\""),
            "#define MyAppVersion \"99.98.97\"",
        );
        assert_eq!(
            verify_version_authority(&cargo_toml_text, &drifted_iss_ver),
            Err(InstallerError::VersionDrift {
                source: "installer.iss MyAppVersion".to_owned(),
                expected: APP_VERSION.to_owned(),
                found: "99.98.97".to_owned(),
            })
        );

        let drifted_pe_ver = iss_text.replace(
            &format!("VersionInfoVersion={APP_VERSION_PE_QUAD}"),
            "VersionInfoVersion=99.98.97.0",
        );
        assert_eq!(
            verify_version_authority(&cargo_toml_text, &drifted_pe_ver),
            Err(InstallerError::VersionDrift {
                source: "installer.iss VersionInfoVersion".to_owned(),
                expected: APP_VERSION_PE_QUAD.to_owned(),
                found: "99.98.97.0".to_owned(),
            })
        );
    }

    #[test]
    fn rel001_pe_version_metadata_and_itch_io_portable_zip_plus_inno_setup_packaging() {
        // 1. Verify synthetic fixtures only. Windows resources are checked by the release script.
        let embedded_meta = inspect_pe_version_metadata(EMBEDDED_PE_VERSION_INFO_BLOCK)
            .expect("Legacy synthetic metadata fixture must be readable");
        assert_eq!(embedded_meta.company_name, APP_PUBLISHER);
        assert_eq!(embedded_meta.product_name, APP_NAME);
        assert_eq!(embedded_meta.file_version, APP_VERSION_PE_QUAD);
        assert_eq!(embedded_meta.product_version, APP_VERSION_PE_QUAD);
        assert_eq!(embedded_meta.original_filename, STANDALONE_BINARY_NAME);

        let temp_root = create_temp_install_dir("rel001_packager");
        let source_exe = temp_root.join(STANDALONE_BINARY_NAME);
        std::fs::write(&source_exe, synthesize_pe_version_stub(APP_VERSION))
            .expect("write source PE binary");
        let readme_src = temp_root.join("README.md");
        std::fs::write(
            &readme_src,
            format!("# SoulSnip v{APP_VERSION}\nScreen capture and annotation tool.\n"),
        )
        .expect("write README.md");

        let dist_dir = temp_root.join("dist");
        let pkg_receipt =
            package_release_artifacts(&source_exe, Some(&readme_src), &dist_dir, APP_VERSION)
                .expect("Release packager must produce Portable ZIP and Inno Setup artifacts");

        assert_eq!(pkg_receipt.app_version, APP_VERSION);
        assert_eq!(pkg_receipt.pe_version_quad, APP_VERSION_PE_QUAD);
        assert!(pkg_receipt.has_portable_marker);
        assert!(pkg_receipt.zero_external_runtime_deps);
        assert_eq!(
            pkg_receipt.portable_zip_path,
            dist_dir.join(portable_zip_filename(APP_VERSION))
        );
        assert!(pkg_receipt.portable_zip_path.is_file());
        assert_eq!(
            pkg_receipt.expected_installer_exe_path,
            dist_dir.join("installer").join(inno_setup_installer_filename(APP_VERSION))
        );
        assert!(pkg_receipt.inno_setup_script_path.is_file());

        // 2. Verify Portable ZIP archive contents and CRC-32 checksums
        let zip_rcpt = verify_portable_zip_file(&pkg_receipt.portable_zip_path)
            .expect("Portable ZIP archive must pass structural and CRC-32 verification");
        assert!(zip_rcpt.contains_executable);
        assert!(zip_rcpt.contains_portable_marker);
        assert!(zip_rcpt.contains_readme);
        assert!(zip_rcpt.contains_config_ini);
        assert!(zip_rcpt.crc32_verified);
        assert!(zip_rcpt.zero_external_runtime_deps);

        // 3. Verify staged portable directory initializes SoulSnipApp in self-contained portable mode
        let app =
            crate::app::SoulSnipApp::with_portable_root(&pkg_receipt.portable_staging_dir, None)
                .expect("Staged Itch.io portable folder must initialize SoulSnipApp cleanly");
        assert!(app.path_router.is_portable);

        // 4. Negative check: forbidden external runtime inside portable directory must be rejected
        std::fs::write(pkg_receipt.portable_staging_dir.join("python311.dll"), b"forbidden")
            .unwrap();
        let bad_zip_path = dist_dir.join("bad.zip");
        assert_eq!(
            package_portable_zip(&pkg_receipt.portable_staging_dir, &bad_zip_path),
            Err(InstallerError::ForbiddenRuntimeDependency("python311.dll".to_owned()))
        );

        let _ = std::fs::remove_dir_all(&temp_root);
    }
}

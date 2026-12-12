; SoulSnip Standalone Pure-Rust Installer Script (Inno Setup 6)
; Bundles only the standalone binary (no Python, AutoHotkey, or external runtime DLLs),
; Windows VERSIONINFO identity metadata (not a signature or trust guarantee),
; an optional AirGappedMode=true installation preset,
; and an optional self-contained Portable Mode .portable marker.

#define MyAppName "Soul Snip"
#define MyAppVersion "0.2.4"
#define MyAppPublisher "SoulFlux Studios"
#define MyAppExeName "soulsnip.exe"
#ifndef ReleaseBinaryPath
  #define ReleaseBinaryPath "target\release\soulsnip.exe"
#endif

[Setup]
AppId={{8F64D1E2-4C7A-49B8-9E15-7A2D0C504C22}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=dist\installer
OutputBaseFilename=SoulSnip-Setup-{#MyAppVersion}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\{#MyAppExeName}
VersionInfoVersion=0.2.4.0
VersionInfoCompany={#MyAppPublisher}
VersionInfoDescription=Soul Snip screen capture and annotation tool
VersionInfoProductName={#MyAppName}
VersionInfoProductVersion=0.2.4.0
VersionInfoCopyright=Copyright (c) 2026 SoulFlux Studios. MIT OR Apache-2.0 License.
#ifdef SignCommand
SignTool={#SignCommand}
SignedUninstaller=yes
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "portablemode"; Description: "Keep settings beside the app (existing portable mode is preserved)"; GroupDescription: "Options:"; Flags: unchecked
Name: "airgapped"; Description: "Enable offline application policy (blocks external links; not a firewall)"; GroupDescription: "Options:"; Flags: unchecked
Name: "autostart"; Description: "Start in the tray when I sign in"; GroupDescription: "Options:"; Flags: unchecked

[Dirs]
Name: "{app}\captures"; Check: EffectivePortableMode
Name: "{app}\exports"; Check: EffectivePortableMode
Name: "{userappdata}\SoulSnip\captures"; Check: not EffectivePortableMode
Name: "{userappdata}\SoulSnip\exports"; Check: not EffectivePortableMode

[Files]
Source: "{#ReleaseBinaryPath}"; DestDir: "{app}"; Flags: ignoreversion
Source: "README.md"; DestDir: "{app}"; Flags: ignoreversion isreadme
Source: "LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion

[INI]
Filename: "{app}\config.ini"; Section: "Security"; Key: "AirGappedMode"; String: "true"; Tasks: airgapped; Check: EffectivePortableMode
Filename: "{userappdata}\SoulSnip\config.ini"; Section: "Security"; Key: "AirGappedMode"; String: "true"; Tasks: airgapped; Check: not EffectivePortableMode

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon
Name: "{userstartup}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Parameters: "--tray-resident"; Tasks: autostart

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Keep config.ini, the portable marker, captures and exports as user data.
Type: dirifempty; Name: "{app}\captures"
Type: dirifempty; Name: "{app}\exports"
Type: dirifempty; Name: "{app}"

[Code]
var
  RecoveryDirectory: String;
  PreservedNames: array[0..2] of String;
  PreservedHashes: array[0..2] of String;
  UninstallStarted: Boolean;

function EffectivePortableMode: Boolean;
begin
  Result := FileExists(ExpandConstant('{app}\.portable')) or
    WizardIsTaskSelected('portablemode');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and EffectivePortableMode and
     not FileExists(ExpandConstant('{app}\.portable')) then
    if not SaveStringToFile(ExpandConstant('{app}\.portable'), '', False) then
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
  RecoveryDirectory := ExpandConstant('{tmp}') + '-SoulSnip-recovery';
  if DirExists(RecoveryDirectory) or not ForceDirectories(RecoveryDirectory) then
    RaiseException('Cannot create user-data recovery directory: ' + RecoveryDirectory);
  for I := 0 to 2 do begin
    OriginalPath := ExpandConstant('{app}\') + PreservedNames[I];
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
        OriginalPath := ExpandConstant('{app}\') + PreservedNames[I];
        // A surviving file may contain newer edits. Never replace it with a snapshot.
        if not FileExists(OriginalPath) then begin
          BackupPath := RecoveryDirectory + '\' + PreservedNames[I];
          if not ForceDirectories(ExpandConstant('{app}')) then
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

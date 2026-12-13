; Omni Agent — Windows Standard Setup Installer (Inno Setup 6)
; Produces OmniAgent-Setup-1.0.0.exe with Start Menu, Desktop, Uninstaller,
; optional Always Run as Administrator, 1-click Admin shortcut, and Autostart.

#define MyAppName "Omni Agent"
#define MyAppVersion "2.1.0"
#define MyAppPublisher "NourAnisa"
#define MyAppURL "https://github.com/NourAnisa/omni-agent"
#define MyAppExeName "OmniAgent.exe"

[Setup]
AppId={{8F4C7B2A-9D1E-4A3C-B5E2-71F9A0C4D8E1}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}/issues
AppUpdatesURL={#MyAppURL}/releases
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
AllowNoIcons=yes
LicenseFile=..\..\LICENSE
OutputDir=..\..\dist
OutputBaseFilename=OmniAgent-Setup-{#MyAppVersion}
SetupIconFile=..\..\assets\logo.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName}
Compression=zip/6
SolidCompression=no
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
CloseApplications=force
CloseApplicationsFilter=*.exe,*.dll
RestartApplications=no
ChangesEnvironment=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Buat shortcut di Desktop (Create a desktop shortcut)"; GroupDescription: "Shortcut & Akses Cepat:"
Name: "adminicon"; Description: "Buat shortcut 'Omni Agent (Run as Administrator)' di Start Menu"; GroupDescription: "Shortcut & Akses Cepat:"
Name: "runasadmin"; Description: "Selalu jalankan Omni Agent sebagai Administrator (Always Run as Administrator)"; GroupDescription: "Hak Akses & Startup:"; Flags: unchecked
Name: "autostart"; Description: "Jalankan otomatis saat Windows menyala (Start with Windows)"; GroupDescription: "Hak Akses & Startup:"; Flags: unchecked
Name: "addtopath"; Description: "Tambahkan CLI 'omni' ke PATH (untuk terminal/CMD)"; GroupDescription: "Pengembang (Opsional):"

[Files]
Source: "..\..\bin\omni-desktop.exe"; DestDir: "{app}"; DestName: "{#MyAppExeName}"; Flags: ignoreversion
Source: "..\..\bin\WebView2Loader.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\bin\omni.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\assets\logo.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\browser-extension\*"; DestDir: "{app}\browser-extension"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{userdocs}"; IconFilename: "{app}\logo.ico"; Comment: "Omni Agent — Unified Rust Autonomous AI Agent"
Name: "{group}\{#MyAppName} (Run as Administrator)"; Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{userdocs}"; IconFilename: "{app}\logo.ico"; Comment: "Run Omni Agent with Administrator privileges"; Tasks: adminicon
Name: "{group}\Uninstall {#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{userdocs}"; IconFilename: "{app}\logo.ico"; Comment: "Omni Agent — Unified Rust Autonomous AI Agent"; Tasks: desktopicon

[Registry]
; Optional: Always run OmniAgent.exe as Administrator via official Windows AppCompatFlags
Root: HKCU; Subkey: "Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Layers"; ValueType: string; ValueName: "{app}\{#MyAppExeName}"; ValueData: "~ RUNASADMIN"; Tasks: runasadmin; Flags: uninsdeletevalue
; Optional: Autostart with Windows
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "OmniAgent"; ValueData: """{app}\{#MyAppExeName}"""; Tasks: autostart; Flags: uninsdeletevalue

[Run]
Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{userdocs}"; Description: "Jalankan {#MyAppName} sekarang (Launch {#MyAppName})"; Flags: nowait postinstall skipifsilent shellexec

[Code]
{ Set the Windows Shell Link SLDF_RUNAS_USER flag (bit 0x20 at offset 0x15) on a .lnk file }
procedure EnableShortcutRunAsAdmin(const LnkPath: string);
var
  Stream: TFileStream;
  Buf: AnsiString;
begin
  if not FileExists(LnkPath) then Exit;
  try
    Stream := TFileStream.Create(LnkPath, fmOpenReadWrite);
    try
      if Stream.Size > $15 then
      begin
        SetLength(Buf, 1);
        Stream.Seek($15, soFromBeginning);
        Stream.ReadBuffer(Buf, 1);
        Buf[1] := Chr(Ord(Buf[1]) or $20);
        Stream.Seek($15, soFromBeginning);
        Stream.WriteBuffer(Buf, 1);
      end;
    finally
      Stream.Free;
    end;
  except
    { Ignore if shortcut could not be patched }
  end;
end;

procedure AddDirToUserPath(const DirPath: string);
var
  CurrentPath: string;
begin
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', CurrentPath) then
    CurrentPath := '';
  if Pos(LowerCase(DirPath), LowerCase(CurrentPath)) = 0 then
  begin
    if (CurrentPath <> '') and (CurrentPath[Length(CurrentPath)] <> ';') then
      CurrentPath := CurrentPath + ';';
    CurrentPath := CurrentPath + DirPath;
    RegWriteExpandStringValue(HKCU, 'Environment', 'Path', CurrentPath);
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
begin
  { Ensure Minimize-to-Tray instances exit cleanly before replacing binaries }
  Exec('taskkill.exe', '/F /IM OmniAgent.exe /T', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Exec('taskkill.exe', '/F /IM omni-desktop.exe /T', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  AdminLnk: string;
begin
  if CurStep = ssPostInstall then
  begin
    if WizardIsTaskSelected('adminicon') then
    begin
      AdminLnk := ExpandConstant('{group}\{#MyAppName} (Run as Administrator).lnk');
      EnableShortcutRunAsAdmin(AdminLnk);
    end;
    if WizardIsTaskSelected('addtopath') then
    begin
      AddDirToUserPath(ExpandConstant('{app}'));
    end;
  end;
end;

; Kumo, the native Kumospace client. Needs Inno Setup 6.5+ (Ukrainian.isl).

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef BinDir
  #define BinDir "..\..\core\target\release"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif

#define AppGuid "3446D638-2343-4C17-8ABB-113759ADCC3B"
#define AppName "Better Kumo Desktop"
#define AppExe "Kumo.exe"

[Setup]
AppId={{{#AppGuid}}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=Igor Kravtsov
AppPublisherURL=https://github.com/IgorKravtsov/better-kumo-app
AppSupportURL=https://github.com/IgorKravtsov/better-kumo-app/blob/main/docs/install.md
AppUpdatesURL=https://github.com/IgorKravtsov/better-kumo-app/releases/latest
DefaultDirName={autopf}\Kumo
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
WizardStyle=modern
SetupIconFile=..\kumo\kumo.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
OutputDir={#OutputDir}
OutputBaseFilename=Better-Kumo-Desktop-Windows-x64-{#AppVersion}-Setup
Compression=lzma2/max
SolidCompression=yes
; Kumo has a window, so Restart Manager can close it for an update.
CloseApplications=force

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "ukrainian"; MessagesFile: "compiler:Languages\Ukrainian.isl"
; Not bundled with Inno Setup: the unofficial translation, updated for 6.5.
Name: "romanian"; MessagesFile: "Languages\Romanian.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#BinDir}\kumo.exe"; DestDir: "{app}"; DestName: "{#AppExe}"; Flags: ignoreversion
; The built-in Relay sets AI agents up with the kumo-mcp next to Kumo. One an agent holds is closed by
; Restart Manager (CloseApplications=force), which, unlike taskkill /IM, leaves Better Kumo's alone.
Source: "{#BinDir}\kumo-mcp.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Registry]
; kumospace:// links (the browser sign-in hand-off) start "Kumo.exe <link>", which hands the link to
; the running Kumo (core/crates/kumo-app/src/desktop.rs). This takes the scheme over from the
; Kumospace app for this user; uninstalling Kumo removes it.
Root: HKA; Subkey: "Software\Classes\kumospace"; ValueType: string; ValueName: ""; ValueData: "URL:Kumospace"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\kumospace"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\kumospace\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\{#AppExe},0"
Root: HKA; Subkey: "Software\Classes\kumospace\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExe}"" ""%1"""

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent
; Kumo's own updater runs Setup with /SILENT /relaunch=1 after quitting: start the new Kumo.
Filename: "{app}\{#AppExe}"; Flags: nowait runasoriginaluser; Check: RelaunchAfterUpdate

[Code]
function RelaunchAfterUpdate: Boolean;
begin
  Result := ExpandConstant('{param:relaunch|0}') = '1';
end;

// The uninstaller doesn't use Restart Manager.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Code: Integer;
begin
  if CurUninstallStep = usUninstall then
    if Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM "{#AppExe}"', '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0) then
      Sleep(1000);
end;

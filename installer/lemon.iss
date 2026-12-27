; Lemon installer (Inno Setup 6). Per-user install, no admin rights needed.
; Built by .github/workflows/build.yml:  ISCC /DAppVer=0.4.0 installer\lemon.iss
#ifndef AppVer
  #define AppVer "0.0.0"
#endif

[Setup]
AppId={{13E4E74E-583D-416B-B7FE-67502108D467}
AppName=Lemon
AppVersion={#AppVer}
AppVerName=Lemon {#AppVer}
AppPublisher=MoHasan7
AppPublisherURL=https://github.com/MoHasan7/lemon
AppSupportURL=https://github.com/MoHasan7/lemon/issues
AppUpdatesURL=https://github.com/MoHasan7/lemon/releases
VersionInfoVersion={#AppVer}
DefaultDirName={localappdata}\Programs\Lemon
DefaultGroupName=Lemon
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
OutputDir=..\dist
OutputBaseFilename=Lemon-{#AppVer}-setup-x64
SetupIconFile=..\assets\lemon.ico
UninstallDisplayIcon={app}\lemon.exe
UninstallDisplayName=Lemon
Compression=lzma2/max
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
WizardStyle=modern
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\lemon.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Lemon"; Filename: "{app}\lemon.exe"
Name: "{autodesktop}\Lemon"; Filename: "{app}\lemon.exe"; Tasks: desktopicon

[Run]
; interactive installs offer to open Lemon; silent updates are restarted by Lemon itself
Filename: "{app}\lemon.exe"; Description: "{cm:LaunchProgram,Lemon}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: files; Name: "{app}\lemon.old.exe"
; settings, tabs and bookmarks stay in %LOCALAPPDATA%\Lemon

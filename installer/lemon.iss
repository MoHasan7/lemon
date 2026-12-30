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

[Registry]
; 0.4.3: Lemon as a browser for this user (Settings > Default apps lists it;
; Windows lets only the user pick the default). Removed on uninstall.
Root: HKCU; Subkey: "Software\Classes\LemonHTML"; ValueType: string; ValueName: ""; ValueData: "Lemon HTML Document"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\LemonHTML\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\lemon.exe,0"
Root: HKCU; Subkey: "Software\Classes\LemonHTML\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\lemon.exe"" ""%1"""
; 0.4.12: lemon:// (SimpMusic's "Sign in with Lemon" finds lemon.exe here; only lemon://simpmusic-signin is acted on)
Root: HKCU; Subkey: "Software\Classes\lemon"; ValueType: string; ValueName: ""; ValueData: "URL:Lemon"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\lemon"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\lemon\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\lemon.exe"" ""%1"""
Root: HKCU; Subkey: "Software\Classes\LemonURL"; ValueType: string; ValueName: ""; ValueData: "Lemon URL"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\LemonURL"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\LemonURL\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\lemon.exe,0"
Root: HKCU; Subkey: "Software\Classes\LemonURL\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\lemon.exe"" ""%1"""
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\Lemon"; ValueType: string; ValueName: ""; ValueData: "Lemon"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\Lemon\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\lemon.exe,0"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\Lemon\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\lemon.exe"""
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\Lemon\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "Lemon"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\Lemon\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "Lemon, a light browser"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\Lemon\Capabilities"; ValueType: string; ValueName: "ApplicationIcon"; ValueData: "{app}\lemon.exe,0"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\Lemon\Capabilities\URLAssociations"; ValueType: string; ValueName: "http"; ValueData: "LemonURL"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\Lemon\Capabilities\URLAssociations"; ValueType: string; ValueName: "https"; ValueData: "LemonURL"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\Lemon\Capabilities\FileAssociations"; ValueType: string; ValueName: ".htm"; ValueData: "LemonHTML"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\Lemon\Capabilities\FileAssociations"; ValueType: string; ValueName: ".html"; ValueData: "LemonHTML"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\Lemon\Capabilities\FileAssociations"; ValueType: string; ValueName: ".pdf"; ValueData: "LemonHTML"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\Lemon\Capabilities\FileAssociations"; ValueType: string; ValueName: ".svg"; ValueData: "LemonHTML"
Root: HKCU; Subkey: "Software\Clients\StartMenuInternet\Lemon\Capabilities\FileAssociations"; ValueType: string; ValueName: ".webp"; ValueData: "LemonHTML"
Root: HKCU; Subkey: "Software\Classes\.htm\OpenWithProgids"; ValueType: string; ValueName: "LemonHTML"; ValueData: ""; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Classes\.html\OpenWithProgids"; ValueType: string; ValueName: "LemonHTML"; ValueData: ""; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Classes\.pdf\OpenWithProgids"; ValueType: string; ValueName: "LemonHTML"; ValueData: ""; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "Lemon"; ValueData: "Software\Clients\StartMenuInternet\Lemon\Capabilities"; Flags: uninsdeletevalue

[Icons]
Name: "{autoprograms}\Lemon"; Filename: "{app}\lemon.exe"
Name: "{autodesktop}\Lemon"; Filename: "{app}\lemon.exe"; Tasks: desktopicon

[Run]
; interactive installs offer to open Lemon; silent updates are restarted by Lemon itself
Filename: "{app}\lemon.exe"; Description: "{cm:LaunchProgram,Lemon}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: files; Name: "{app}\lemon.old.exe"
; settings, tabs and bookmarks stay in %LOCALAPPDATA%\Lemon (or the folder in its data-location.txt)

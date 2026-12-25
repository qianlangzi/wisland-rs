; Wisland Windows 11 Dynamic Island Installer (Inno Setup 6)
; Build via: packaging\build-release.ps1

#define MyAppName "Wisland"
#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif
#define MyAppPublisher "Wisland"
#define MyAppExeName "wisland-app.exe"

[Setup]
AppId={{8E9D5C4B-2F1A-4D7E-9B61-7C3F5A2E1D90}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={localappdata}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir=..\dist
OutputBaseFilename=Wisland-Setup-{#MyAppVersion}-x64
SetupIconFile=..\assets\wisland.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=yes

[Languages]
Name: "chinesesimp"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; GroupDescription: "附加选项:"
Name: "autostart"; Description: "开机自动启动 Wisland"; GroupDescription: "附加选项:"; Flags: checkedonce

[Files]
Source: "..\target\release\wisland-app.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\config.example.json"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\wisland.ico"; DestDir: "{app}\assets"; Flags: ignoreversion
Source: "..\docs\PLUGIN_DEV.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\examples\plugin-counter\manifest.json"; DestDir: "{app}\examples\plugin-counter"; Flags: ignoreversion
Source: "..\examples\plugin-counter\main.rhai"; DestDir: "{app}\examples\plugin-counter"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Wisland"; ValueData: """{app}\{#MyAppExeName}"""; Tasks: autostart; Flags: uninsdeletevalue

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "立即启动 {#MyAppName}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: filesandordirs; Name: "{app}\logs"

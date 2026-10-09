; Inno Setup 6.3+ script for the RustPy Windows installer (https://jrsoftware.org/isinfo.php).
;
; Build it with packaging\windows\build.ps1 (which builds the release binary first), or run
;   ISCC.exe /DMyAppVersion=0.1.0 packaging\windows\rustpy.iss
;
; Optional preprocessor defines (ISCC /DName=Value):
;   MyAppVersion  version shown by the installer (default 0.1.0; build.ps1 passes Cargo.toml's)
;   BinDir        directory containing rustpy.exe (default ..\..\target\release)
;   OutDir        directory for the setup .exe (default ..\..\target\windows)
;   Arch          x86_64 (default) or arm64: allowed architectures and the file name
;   IconFile      .ico for the installer, the shortcuts and the .py file type (default:
;                 rustpy.ico next to this script if present; build.ps1 renders one from
;                 packaging\linux\rustpy.svg when ImageMagick is installed)
; Relative paths are resolved against the directory of this script.
;
; Installs rustpy.exe and a Start Menu shortcut, per user by default (no administrator rights;
; an administrator can choose "all users"). Optional tasks, all unchecked by default: a desktop
; shortcut, a .py file association and an Explorer "Open Folder as RustPy Project" context
; menu. The uninstaller removes everything it registered; settings in %APPDATA%\rustpy stay.

#define MyAppName "RustPy"
#ifndef MyAppVersion
#define MyAppVersion "0.1.0"
#endif
#define MyAppPublisher "RustPy contributors"
#define MyAppURL "https://github.com/rustpy/rustpy"
#define MyAppExeName "rustpy.exe"
#ifndef BinDir
#define BinDir "..\..\target\release"
#endif
#ifndef OutDir
#define OutDir "..\..\target\windows"
#endif
#ifndef Arch
#define Arch "x86_64"
#endif
#ifndef IconFile
#if FileExists(AddBackslash(SourcePath) + "rustpy.ico")
#define IconFile AddBackslash(SourcePath) + "rustpy.ico"
#endif
#endif
#ifdef IconFile
#define AppIconPath "{app}\rustpy.ico"
#else
#define AppIconPath "{app}\rustpy.exe"
#endif

[Setup]
; The AppId identifies the installation for upgrades and uninstall: never change it.
AppId={{8C1B9B9E-4B4E-4F7C-9D53-2A2B5E3C7F10}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
AppUpdatesURL={#MyAppURL}
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
OutputDir={#OutDir}
OutputBaseFilename=rustpy-{#MyAppVersion}-windows-{#Arch}-setup
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#elif Arch == "x86_64"
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#else
#error Arch must be x86_64 or arm64
#endif
MinVersion=10.0
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ChangesAssociations=yes
; Per-user install by default; the dialog lets an administrator install for all users
; (HKA then means HKLM instead of HKCU, {autopf} Program Files instead of %LOCALAPPDATA%\Programs).
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
UninstallDisplayName={#MyAppName}
UninstallDisplayIcon={#AppIconPath}
#ifdef IconFile
SetupIconFile={#IconFile}
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "associatepy"; Description: "Associate .py files with {#MyAppName} (adds it to ""Open with"" and the default-app choices)"; GroupDescription: "Integration:"; Flags: unchecked
Name: "contextmenu"; Description: "Add ""Open Folder as {#MyAppName} Project"" to the Explorer context menu"; GroupDescription: "Integration:"; Flags: unchecked

[Files]
Source: "{#BinDir}\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
#ifdef IconFile
Source: "{#IconFile}"; DestDir: "{app}"; DestName: "rustpy.ico"; Flags: ignoreversion
#endif

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{#AppIconPath}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{#AppIconPath}"; Tasks: desktopicon

[Registry]
; "rustpy" in the Run dialog (Win+R) and in `start rustpy`.
Root: HKA; Subkey: "Software\Microsoft\Windows\CurrentVersion\App Paths\{#MyAppExeName}"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName}"; Flags: uninsdeletekey
; .py association (task "associatepy"): a RustPy.py ProgID listed under OpenWithProgids.
; The current default handler (e.g. the Python launcher) stays the default; RustPy is offered
; in "Open with" and in Settings > Apps > Default apps.
Root: HKA; Subkey: "Software\Classes\.py\OpenWithProgids"; ValueType: string; ValueName: "RustPy.py"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatepy
Root: HKA; Subkey: "Software\Classes\RustPy.py"; ValueType: string; ValueName: ""; ValueData: "Python Source File"; Flags: uninsdeletekey; Tasks: associatepy
Root: HKA; Subkey: "Software\Classes\RustPy.py\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{#AppIconPath},0"; Tasks: associatepy
Root: HKA; Subkey: "Software\Classes\RustPy.py\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associatepy
Root: HKA; Subkey: "Software\Classes\Applications\{#MyAppExeName}"; ValueType: none; Flags: uninsdeletekey; Tasks: associatepy
Root: HKA; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".py"; ValueData: ""; Tasks: associatepy
Root: HKA; Subkey: "Software\Classes\Applications\{#MyAppExeName}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associatepy
; Explorer context menu on folders and on the background of an open folder (task "contextmenu").
Root: HKA; Subkey: "Software\Classes\Directory\shell\RustPy"; ValueType: string; ValueName: ""; ValueData: "Open Folder as {#MyAppName} Project"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\shell\RustPy"; ValueType: string; ValueName: "Icon"; ValueData: "{#AppIconPath}"; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\shell\RustPy\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\RustPy"; ValueType: string; ValueName: ""; ValueData: "Open Folder as {#MyAppName} Project"; Flags: uninsdeletekey; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\RustPy"; ValueType: string; ValueName: "Icon"; ValueData: "{#AppIconPath}"; Tasks: contextmenu
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\RustPy\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%V"""; Tasks: contextmenu

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

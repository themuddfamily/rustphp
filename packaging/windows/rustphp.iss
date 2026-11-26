; Inno Setup 6.3+ script for the RustPHP Windows installer (https://jrsoftware.org/isinfo.php).
;
; Build it with packaging\windows\build.ps1 (which builds the release binary first), or run
;   ISCC.exe /DMyAppVersion=0.1.0 packaging\windows\rustphp.iss
;
; Optional preprocessor defines (ISCC /DName=Value):
;   MyAppVersion  version shown by the installer (default 0.1.0; build.ps1 passes Cargo.toml's)
;   BinDir        directory containing rustphp.exe (default ..\..\target\release)
;   OutDir        directory for the setup .exe (default ..\..\target\windows)
;   Arch          x86_64 (default) or arm64: allowed architectures and the file name
;   IconFile      .ico for the installer, the shortcuts and the file types (default:
;                 rustphp.ico next to this script if present; build.ps1 renders one from
;                 packaging\linux\rustphp.svg when ImageMagick is installed)
; Relative paths are resolved against the directory of this script.
;
; Installs rustphp.exe and a Start Menu shortcut, per user by default (no administrator rights;
; an administrator can choose "all users"). Optional tasks, all unchecked by default, as in
; the reference-ide installer: a desktop shortcut; adding the installation folder to PATH (with
; rustphp.exe and the pstorm.cmd shim, reference-ide's launcher name); .php, .phtml and .twig file
; associations (.blade.php files are .php files) and an "Open with" entry for .json
; (composer.json); the Explorer context menu entries "Open Folder as RustPHP Project"
; (folders) and "Edit with RustPHP" (files). The uninstaller removes every
; registry entry and the PATH entry it added; settings in %APPDATA%\rustphp stay.

#define MyAppName "RustPHP"
#ifndef MyAppVersion
#define MyAppVersion "0.1.0"
#endif
#define MyAppPublisher "RustPHP contributors"
#define MyAppURL "https://github.com/themuddfamily/rustphp"
#define MyAppExeName "rustphp.exe"
; Packaged notices (tracked notices + the PHP stubs archive's licence files), written by
; packaging\update-notices.py --packaged; build.ps1 passes its path.
#ifndef NoticesFile
#define NoticesFile "..\generated\THIRD-PARTY-NOTICES.txt"
#endif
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
#if FileExists(AddBackslash(SourcePath) + "rustphp.ico")
#define IconFile AddBackslash(SourcePath) + "rustphp.ico"
#endif
#endif
#ifdef IconFile
#define AppIconPath "{app}\rustphp.ico"
#else
#define AppIconPath "{app}\rustphp.exe"
#endif

[Setup]
; The AppId identifies the installation for upgrades and uninstall: never change it.
AppId={{51BF4178-916E-4112-97A6-4F82CB481F92}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
AppUpdatesURL={#MyAppURL}/releases
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
OutputDir={#OutDir}
OutputBaseFilename=rustphp-{#MyAppVersion}-windows-{#Arch}-setup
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
; Tells Explorer and new terminals about a changed PATH (task "addtopath").
ChangesEnvironment=yes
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
Name: "addtopath"; Description: "Add the {#MyAppName} folder to the PATH (run ""rustphp"" in new terminals)"; GroupDescription: "Update PATH variable:"; Flags: unchecked
Name: "associate"; Description: "Open these file types with {#MyAppName} (adds it to ""Open with"" and the default-app choices):"; GroupDescription: "Create associations:"; Flags: unchecked
Name: "associate\php"; Description: ".php (PHP source, also .blade.php)"; Flags: unchecked
Name: "associate\phtml"; Description: ".phtml (PHP template)"; Flags: unchecked
Name: "associate\twig"; Description: ".twig (Twig template)"; Flags: unchecked
Name: "associate\json"; Description: ".json (composer.json; ""Open with"" only)"; Flags: unchecked
Name: "contextmenu"; Description: "Add to the Explorer context menu:"; GroupDescription: "Update context menu:"; Flags: unchecked
Name: "contextmenu\folder"; Description: """Open Folder as {#MyAppName} Project"" on folders"; Flags: unchecked
Name: "contextmenu\file"; Description: """Edit with {#MyAppName}"" on files"; Flags: unchecked

[Files]
Source: "{#BinDir}\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "pstorm.cmd"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#NoticesFile}"; DestDir: "{app}"; DestName: "THIRD-PARTY-NOTICES.txt"; Flags: ignoreversion
#ifdef IconFile
Source: "{#IconFile}"; DestDir: "{app}"; DestName: "rustphp.ico"; Flags: ignoreversion
#endif

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{#AppIconPath}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{#AppIconPath}"; Tasks: desktopicon

[Registry]
; Every key and value below is removed on uninstall: keys RustPHP owns with uninsdeletekey,
; values in shared keys with uninsdeletevalue, and shared keys the installer may have created
; (.phtml, .twig, OpenWithProgids, RegisteredApplications) with uninsdeletekeyifempty. Keys
; marked ifempty come before their subkeys, as the uninstaller works bottom-up.
;
; "rustphp" in the Run dialog (Win+R) and in `start rustphp`.
Root: HKA; Subkey: "Software\Microsoft\Windows\CurrentVersion\App Paths\{#MyAppExeName}"; ValueType: string; ValueName: ""; ValueData: "{app}\{#MyAppExeName}"; Flags: uninsdeletekey

; File associations (tasks "associate\..."): a RustPHP.<ext> ProgID listed under
; OpenWithProgids. The current default handler (e.g. another editor) stays the default;
; RustPHP is offered in "Open with" and in Settings > Apps > Default apps.
Root: HKA; Subkey: "Software\Classes\.php"; Flags: uninsdeletekeyifempty; Tasks: associate\php
Root: HKA; Subkey: "Software\Classes\.php\OpenWithProgids"; Flags: uninsdeletekeyifempty; Tasks: associate\php
Root: HKA; Subkey: "Software\Classes\.php\OpenWithProgids"; ValueType: string; ValueName: "RustPHP.php"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associate\php
Root: HKA; Subkey: "Software\Classes\RustPHP.php"; ValueType: string; ValueName: ""; ValueData: "PHP Source File"; Flags: uninsdeletekey; Tasks: associate\php
Root: HKA; Subkey: "Software\Classes\RustPHP.php\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{#AppIconPath},0"; Tasks: associate\php
Root: HKA; Subkey: "Software\Classes\RustPHP.php\shell\open"; ValueType: string; ValueName: ""; ValueData: "Open with {#MyAppName}"; Tasks: associate\php
Root: HKA; Subkey: "Software\Classes\RustPHP.php\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associate\php

Root: HKA; Subkey: "Software\Classes\.phtml"; Flags: uninsdeletekeyifempty; Tasks: associate\phtml
Root: HKA; Subkey: "Software\Classes\.phtml\OpenWithProgids"; Flags: uninsdeletekeyifempty; Tasks: associate\phtml
Root: HKA; Subkey: "Software\Classes\.phtml\OpenWithProgids"; ValueType: string; ValueName: "RustPHP.phtml"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associate\phtml
Root: HKA; Subkey: "Software\Classes\RustPHP.phtml"; ValueType: string; ValueName: ""; ValueData: "PHP Template"; Flags: uninsdeletekey; Tasks: associate\phtml
Root: HKA; Subkey: "Software\Classes\RustPHP.phtml\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{#AppIconPath},0"; Tasks: associate\phtml
Root: HKA; Subkey: "Software\Classes\RustPHP.phtml\shell\open"; ValueType: string; ValueName: ""; ValueData: "Open with {#MyAppName}"; Tasks: associate\phtml
Root: HKA; Subkey: "Software\Classes\RustPHP.phtml\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associate\phtml

Root: HKA; Subkey: "Software\Classes\.twig"; Flags: uninsdeletekeyifempty; Tasks: associate\twig
Root: HKA; Subkey: "Software\Classes\.twig\OpenWithProgids"; Flags: uninsdeletekeyifempty; Tasks: associate\twig
Root: HKA; Subkey: "Software\Classes\.twig\OpenWithProgids"; ValueType: string; ValueName: "RustPHP.twig"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associate\twig
Root: HKA; Subkey: "Software\Classes\RustPHP.twig"; ValueType: string; ValueName: ""; ValueData: "Twig Template"; Flags: uninsdeletekey; Tasks: associate\twig
Root: HKA; Subkey: "Software\Classes\RustPHP.twig\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{#AppIconPath},0"; Tasks: associate\twig
Root: HKA; Subkey: "Software\Classes\RustPHP.twig\shell\open"; ValueType: string; ValueName: ""; ValueData: "Open with {#MyAppName}"; Tasks: associate\twig
Root: HKA; Subkey: "Software\Classes\RustPHP.twig\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associate\twig

Root: HKA; Subkey: "Software\Classes\.json"; Flags: uninsdeletekeyifempty; Tasks: associate\json
Root: HKA; Subkey: "Software\Classes\.json\OpenWithProgids"; Flags: uninsdeletekeyifempty; Tasks: associate\json
Root: HKA; Subkey: "Software\Classes\.json\OpenWithProgids"; ValueType: string; ValueName: "RustPHP.json"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associate\json
Root: HKA; Subkey: "Software\Classes\RustPHP.json"; ValueType: string; ValueName: ""; ValueData: "JSON File (composer.json)"; Flags: uninsdeletekey; Tasks: associate\json
Root: HKA; Subkey: "Software\Classes\RustPHP.json\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{#AppIconPath},0"; Tasks: associate\json
Root: HKA; Subkey: "Software\Classes\RustPHP.json\shell\open"; ValueType: string; ValueName: ""; ValueData: "Open with {#MyAppName}"; Tasks: associate\json
Root: HKA; Subkey: "Software\Classes\RustPHP.json\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associate\json

; rustphp.exe as an application for "Open with" (shown as "RustPHP") with its file types.
Root: HKA; Subkey: "Software\Classes\Applications\{#MyAppExeName}"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "{#MyAppName}"; Flags: uninsdeletekey; Tasks: associate\php or associate\phtml or associate\twig or associate\json
Root: HKA; Subkey: "Software\Classes\Applications\{#MyAppExeName}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: associate\php or associate\phtml or associate\twig or associate\json
Root: HKA; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".php"; ValueData: ""; Tasks: associate\php
Root: HKA; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".phtml"; ValueData: ""; Tasks: associate\phtml
Root: HKA; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".twig"; ValueData: ""; Tasks: associate\twig
Root: HKA; Subkey: "Software\Classes\Applications\{#MyAppExeName}\SupportedTypes"; ValueType: string; ValueName: ".json"; ValueData: ""; Tasks: associate\json

; Default Programs registration (Settings > Apps > Default apps > RustPHP).
Root: HKA; Subkey: "Software\RegisteredApplications"; Flags: uninsdeletekeyifempty; Tasks: associate\php or associate\phtml or associate\twig or associate\json
Root: HKA; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "{#MyAppName}"; ValueData: "Software\{#MyAppName}\Capabilities"; Flags: uninsdeletevalue; Tasks: associate\php or associate\phtml or associate\twig or associate\json
Root: HKA; Subkey: "Software\{#MyAppName}"; Flags: uninsdeletekeyifempty; Tasks: associate\php or associate\phtml or associate\twig or associate\json
Root: HKA; Subkey: "Software\{#MyAppName}\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "{#MyAppName}"; Flags: uninsdeletekey; Tasks: associate\php or associate\phtml or associate\twig or associate\json
Root: HKA; Subkey: "Software\{#MyAppName}\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "rustphp-like PHP IDE written in Rust"; Tasks: associate\php or associate\phtml or associate\twig or associate\json
Root: HKA; Subkey: "Software\{#MyAppName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".php"; ValueData: "RustPHP.php"; Tasks: associate\php
Root: HKA; Subkey: "Software\{#MyAppName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".phtml"; ValueData: "RustPHP.phtml"; Tasks: associate\phtml
Root: HKA; Subkey: "Software\{#MyAppName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".twig"; ValueData: "RustPHP.twig"; Tasks: associate\twig
Root: HKA; Subkey: "Software\{#MyAppName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".json"; ValueData: "RustPHP.json"; Tasks: associate\json

; Explorer context menu on folders and on the background of an open folder
; (task "contextmenu\folder").
Root: HKA; Subkey: "Software\Classes\Directory\shell\RustPHP"; ValueType: string; ValueName: ""; ValueData: "Open Folder as {#MyAppName} Project"; Flags: uninsdeletekey; Tasks: contextmenu\folder
Root: HKA; Subkey: "Software\Classes\Directory\shell\RustPHP"; ValueType: string; ValueName: "Icon"; ValueData: "{#AppIconPath}"; Tasks: contextmenu\folder
Root: HKA; Subkey: "Software\Classes\Directory\shell\RustPHP\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: contextmenu\folder
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\RustPHP"; ValueType: string; ValueName: ""; ValueData: "Open Folder as {#MyAppName} Project"; Flags: uninsdeletekey; Tasks: contextmenu\folder
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\RustPHP"; ValueType: string; ValueName: "Icon"; ValueData: "{#AppIconPath}"; Tasks: contextmenu\folder
Root: HKA; Subkey: "Software\Classes\Directory\Background\shell\RustPHP\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%V"""; Tasks: contextmenu\folder
; "Edit with RustPHP" on every file (task "contextmenu\file").
Root: HKA; Subkey: "Software\Classes\*\shell\RustPHP.Edit"; ValueType: string; ValueName: ""; ValueData: "Edit with {#MyAppName}"; Flags: uninsdeletekey; Tasks: contextmenu\file
Root: HKA; Subkey: "Software\Classes\*\shell\RustPHP.Edit"; ValueType: string; ValueName: "Icon"; ValueData: "{#AppIconPath}"; Tasks: contextmenu\file
Root: HKA; Subkey: "Software\Classes\*\shell\RustPHP.Edit\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#MyAppExeName}"" ""%1"""; Tasks: contextmenu\file

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

[Code]
// Task "addtopath": {app} is appended to the user's PATH (HKCU\Environment) or, for an
// all-users installation, to the system PATH, and removed again on uninstall (or when an
// upgrade runs with the task unchecked). ChangesEnvironment=yes broadcasts the change.

function EnvRootKey: Integer;
begin
  if IsAdminInstallMode then
    Result := HKEY_LOCAL_MACHINE
  else
    Result := HKEY_CURRENT_USER;
end;

function EnvSubkey: String;
begin
  if IsAdminInstallMode then
    Result := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
  else
    Result := 'Environment';
end;

// Removes every entry equal to Dir (ignoring case and a trailing backslash) from the
// semicolon-separated list Paths. Returns True when there was one.
function RemovePathEntry(var Paths: String; Dir: String): Boolean;
var
  Rest, Entry, Kept: String;
  P: Integer;
begin
  Result := False;
  Kept := '';
  Rest := Paths;
  while Rest <> '' do
  begin
    P := Pos(';', Rest);
    if P = 0 then
    begin
      Entry := Rest;
      Rest := '';
    end
    else
    begin
      Entry := Copy(Rest, 1, P - 1);
      Delete(Rest, 1, P);
    end;
    if CompareText(RemoveBackslashUnlessRoot(Trim(Entry)), RemoveBackslashUnlessRoot(Dir)) = 0 then
      Result := True
    else if Entry <> '' then
    begin
      if Kept <> '' then
        Kept := Kept + ';';
      Kept := Kept + Entry;
    end;
  end;
  if Result then
    Paths := Kept;
end;

procedure AddToPath(Dir: String);
var
  Paths, Probe: String;
begin
  if not RegQueryStringValue(EnvRootKey, EnvSubkey, 'Path', Paths) then
    Paths := '';
  Probe := Paths;
  if RemovePathEntry(Probe, Dir) then
    exit;
  if (Paths <> '') and (Copy(Paths, Length(Paths), 1) <> ';') then
    Paths := Paths + ';';
  Paths := Paths + Dir;
  if not RegWriteExpandStringValue(EnvRootKey, EnvSubkey, 'Path', Paths) then
    Log('Could not add ' + Dir + ' to the PATH');
end;

procedure RemoveFromPath(Dir: String);
var
  Paths: String;
begin
  if RegQueryStringValue(EnvRootKey, EnvSubkey, 'Path', Paths) then
    if RemovePathEntry(Paths, Dir) then
      if not RegWriteExpandStringValue(EnvRootKey, EnvSubkey, 'Path', Paths) then
        Log('Could not remove ' + Dir + ' from the PATH');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    if WizardIsTaskSelected('addtopath') then
      AddToPath(ExpandConstant('{app}'))
    else
      RemoveFromPath(ExpandConstant('{app}'));
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    RemoveFromPath(ExpandConstant('{app}'));
end;

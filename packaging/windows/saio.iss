; Inno Setup 6 installer for SAIO (Windows x64)
; Supports both per-user (no UAC) and global/all-users (UAC) installation via dialog.

#ifndef AppVersion
  #error AppVersion must be passed (/DAppVersion=...) from Cargo.toml by scripts/package-windows.ps1
#endif

#ifndef BinaryPath
  #define BinaryPath "..\..\target\release\saio.exe"
#endif

#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif

[Setup]
AppId={{8D6D8C8F-5E9A-4A5E-9A7D-2E8C7A52B110}
AppName=SAIO
AppVersion={#AppVersion}
AppVerName=SAIO {#AppVersion}
AppPublisher=SAIO Contributors
AppPublisherURL=https://github.com/Swellshinider/SAIO
AppSupportURL=https://github.com/Swellshinider/SAIO/issues
AppUpdatesURL=https://github.com/Swellshinider/SAIO/releases
DefaultDirName={autopf}\SAIO
DefaultGroupName=SAIO
DisableProgramGroupPage=yes
LicenseFile=..\..\LICENSE
SetupIconFile=..\..\assets\icons\saio.ico
UninstallDisplayIcon={app}\saio.exe
UninstallDisplayName=SAIO (Super AI Orchestrator)
OutputDir={#OutputDir}
OutputBaseFilename=saio-{#AppVersion}-x86_64-setup
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Let the user choose between "Install for me only" (per-user, no UAC)
; and "Install for all users" (global, UAC), preserving previous choice on upgrades.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
UsePreviousPrivileges=yes
UsePreviousAppDir=yes
ChangesEnvironment=yes
CloseApplications=yes
RestartApplications=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "brazilianportuguese"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"

[Tasks]
Name: "addtopath"; Description: "Add SAIO to PATH (enables 'saio <folder>' in terminals)"; GroupDescription: "Additional options:"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#BinaryPath}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\SAIO"; Filename: "{app}\saio.exe"
Name: "{autodesktop}\SAIO"; Filename: "{app}\saio.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\saio.exe"; Description: "{cm:LaunchProgram,SAIO}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\saio.exe"; Flags: nowait skipifnotsilent; Check: ShouldRelaunchAfterSilentUpdate

[Code]
const
  EnvKeyUser = 'Environment';
  EnvKeyMachine = 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';

function EnvRootKey: Integer;
begin
  if IsAdminInstallMode then
    Result := HKEY_LOCAL_MACHINE
  else
    Result := HKEY_CURRENT_USER;
end;

function EnvSubKey: String;
begin
  if IsAdminInstallMode then
    Result := EnvKeyMachine
  else
    Result := EnvKeyUser;
end;

procedure AddDirToPath(DirPath: String);
var
  Paths: String;
begin
  if not RegQueryStringValue(EnvRootKey, EnvSubKey, 'Path', Paths) then
    Paths := '';
  if Pos(';' + UpperCase(DirPath) + ';', ';' + UpperCase(Paths) + ';') > 0 then
    Exit;
  if (Paths <> '') and (Paths[Length(Paths)] <> ';') then
    Paths := Paths + ';';
  Paths := Paths + DirPath;
  RegWriteExpandStringValue(EnvRootKey, EnvSubKey, 'Path', Paths);
end;

procedure RemoveDirFromPath(DirPath: String);
var
  Paths, UpperPaths, Target: String;
  P: Integer;
begin
  if not RegQueryStringValue(EnvRootKey, EnvSubKey, 'Path', Paths) then
    Exit;
  UpperPaths := ';' + UpperCase(Paths) + ';';
  Target := ';' + UpperCase(DirPath) + ';';
  P := Pos(Target, UpperPaths);
  if P = 0 then
    Exit;
  // Remove the matched entry while keeping surrounding delimiters clean.
  Delete(Paths, P, Length(DirPath));
  if (P <= Length(Paths)) and (Paths[P] = ';') then
    Delete(Paths, P, 1)
  else if (P > 1) and (Paths[P - 1] = ';') then
    Delete(Paths, P - 1, 1);
  RegWriteExpandStringValue(EnvRootKey, EnvSubKey, 'Path', Paths);
end;

function ShouldRelaunchAfterSilentUpdate: Boolean;
begin
  Result := ExpandConstant('{param:RELAUNCHSAIO|0}') = '1';
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('addtopath') then
    AddDirToPath(ExpandConstant('{app}'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemoveDirFromPath(ExpandConstant('{app}'));
end;

; Orbit installer for Windows (Inno Setup 6.3 or newer).
;
;   ISCC.exe /DAppVersion=0.82.0 packaging\windows\orbit.iss
;
; Installs for the current user only, without asking for administrator rights, so that the
; app updater can run the new installer silently. See packaging/windows/README.md.

#ifndef AppVersion
  #error Provide the version: /DAppVersion=X.Y.Z
#endif
#ifndef AppExe
  #define AppExe "..\..\target\release\orbit.exe"
#endif
#ifndef OutputName
  #define OutputName "orbit-windows-x86_64-setup"
#endif
#ifndef Compress
  #define Compress "lzma2/max"
#endif
; The Windows version resource only accepts numbers: 1.0.0-rc.1 becomes 1.0.0.
#define Dash Pos("-", AppVersion)
#define NumericVersion Dash > 0 ? Copy(AppVersion, 1, Dash - 1) : AppVersion

[Setup]
; The AppId identifies Orbit across upgrades and in the updater (SETUP_UNINSTALL_KEY in
; apps/orbit/src/update_install.rs). Never change it.
AppId={{7AE72CA8-737A-49CC-AE82-2AC682799184}
AppName=Orbit
AppVersion={#AppVersion}
AppVerName=Orbit {#AppVersion}
AppPublisher=Caio Pracideli
AppPublisherURL=https://github.com/cpracideli/orbit
AppSupportURL=https://github.com/cpracideli/orbit/issues
AppUpdatesURL=https://github.com/cpracideli/orbit/releases
VersionInfoVersion={#NumericVersion}
; With "lowest", {autopf} is %LOCALAPPDATA%\Programs.
PrivilegesRequired=lowest
DefaultDirName={autopf}\Orbit
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; First Windows version with ConPTY, which the terminal uses.
MinVersion=10.0.17763
SetupIconFile=..\..\assets\icons\orbit.ico
UninstallDisplayName=Orbit
UninstallDisplayIcon={app}\orbit.exe
; With Orbit open, the installer asks to close it before replacing the executable.
CloseApplications=yes
RestartApplications=no
WizardStyle=modern
ShowLanguageDialog=no
Compression={#Compress}
SolidCompression=yes
OutputDir=..\..\target\installer
OutputBaseFilename={#OutputName}

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "ptbr"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"

[CustomMessages]
en.CloseToUninstall=Orbit is open. Close it and try again.
ptbr.CloseToUninstall=O Orbit está aberto. Feche-o e tente de novo.

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#AppExe}"; DestDir: "{app}"; DestName: "orbit.exe"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Orbit"; Filename: "{app}\orbit.exe"
; An update started by the app (/UPDATE=1) does not recreate a shortcut the user deleted.
Name: "{autodesktop}\Orbit"; Filename: "{app}\orbit.exe"; Tasks: desktopicon; Check: not IsAppUpdate

[Run]
Filename: "{app}\orbit.exe"; Description: "{cm:LaunchProgram,Orbit}"; Flags: nowait postinstall skipifsilent

[Code]
const
  UrlKey = 'Software\Classes\orbit';

function IsAppUpdate: Boolean;
begin
  Result := ExpandConstant('{param:UPDATE|0}') = '1';
end;

function UrlCommand: String;
begin
  Result := '"' + ExpandConstant('{app}\orbit.exe') + '" "%1"';
end;

{ orbit:// addresses only exist if the user turned the option on in the app. In that case they
  now open the installed copy instead of the previous portable executable. }
procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and RegKeyExists(HKCU, UrlKey + '\shell\open\command') then
  begin
    RegWriteStringValue(HKCU, UrlKey + '\shell\open\command', '', UrlCommand);
    RegWriteStringValue(HKCU, UrlKey + '\DefaultIcon', '',
      '"' + ExpandConstant('{app}\orbit.exe') + '",0');
  end;
end;

{ An executable in use cannot be opened for writing. }
function OrbitIsOpen: Boolean;
var
  Exe: String;
  Stream: TFileStream;
begin
  Result := False;
  Exe := ExpandConstant('{app}\orbit.exe');
  if not FileExists(Exe) then
    Exit;
  try
    Stream := TFileStream.Create(Exe, fmOpenReadWrite or fmShareDenyNone);
    Stream.Free;
  except
    Result := True;
  end;
end;

{ Without this, uninstalling with Orbit open would finish and leave orbit.exe behind. }
function InitializeUninstall: Boolean;
begin
  Result := True;
  while Result and OrbitIsOpen do
    Result := SuppressibleMsgBox(CustomMessage('CloseToUninstall'), mbError,
      MB_RETRYCANCEL, IDCANCEL) = IDRETRY;
end;

{ Removes the orbit:// registration only when it points to this copy. The settings in
  %APPDATA%\Orbit and the embedded browser data are kept. }
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Command: String;
begin
  if (CurUninstallStep = usUninstall)
    and RegQueryStringValue(HKCU, UrlKey + '\shell\open\command', '', Command)
    and (CompareText(Command, UrlCommand) = 0) then
    RegDeleteKeyIncludingSubkeys(HKCU, UrlKey);
end;

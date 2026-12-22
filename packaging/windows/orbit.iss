; Instalador do Orbit para Windows (Inno Setup 6.3 ou mais novo).
;
;   ISCC.exe /DAppVersion=0.82.0 packaging\windows\orbit.iss
;
; Instala so para o usuario atual, sem pedir administrador: assim o atualizador do app
; consegue rodar o instalador novo em silencio. Veja packaging/windows/README.md.

#ifndef AppVersion
  #error Informe a versao: /DAppVersion=X.Y.Z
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
; O recurso de versao do Windows so aceita numeros: 1.0.0-rc.1 vira 1.0.0.
#define Dash Pos("-", AppVersion)
#define NumericVersion Dash > 0 ? Copy(AppVersion, 1, Dash - 1) : AppVersion

[Setup]
; O AppId identifica o Orbit nas atualizacoes e no atualizador (SETUP_UNINSTALL_KEY em
; apps/orbit/src/update_install.rs). Nunca mude.
AppId={{7AE72CA8-737A-49CC-AE82-2AC682799184}
AppName=Orbit
AppVersion={#AppVersion}
AppVerName=Orbit {#AppVersion}
AppPublisher=Caio Pracideli
AppPublisherURL=https://github.com/cpracideli/orbit
AppSupportURL=https://github.com/cpracideli/orbit/issues
AppUpdatesURL=https://github.com/cpracideli/orbit/releases
VersionInfoVersion={#NumericVersion}
; Com "lowest", {autopf} e %LOCALAPPDATA%\Programs.
PrivilegesRequired=lowest
DefaultDirName={autopf}\Orbit
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Primeira versao do Windows com ConPTY, que o terminal usa.
MinVersion=10.0.17763
SetupIconFile=..\..\assets\icons\orbit.ico
UninstallDisplayName=Orbit
UninstallDisplayIcon={app}\orbit.exe
; Com o Orbit aberto, o instalador pede para fechar antes de trocar o executavel.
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
; A atualizacao pelo app (/UPDATE=1) nao recria um atalho que a pessoa apagou.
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

{ Os enderecos orbit:// so existem se a pessoa ligou a opcao no app. Nesse caso passam a
  abrir a copia instalada, em vez do executavel portatil de antes. }
procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and RegKeyExists(HKCU, UrlKey + '\shell\open\command') then
  begin
    RegWriteStringValue(HKCU, UrlKey + '\shell\open\command', '', UrlCommand);
    RegWriteStringValue(HKCU, UrlKey + '\DefaultIcon', '',
      '"' + ExpandConstant('{app}\orbit.exe') + '",0');
  end;
end;

{ Um executavel em uso nao abre para escrita. }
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

{ Sem isto a desinstalacao com o Orbit aberto terminaria deixando o orbit.exe para tras. }
function InitializeUninstall: Boolean;
begin
  Result := True;
  while Result and OrbitIsOpen do
    Result := SuppressibleMsgBox(CustomMessage('CloseToUninstall'), mbError,
      MB_RETRYCANCEL, IDCANCEL) = IDRETRY;
end;

{ Remove o registro orbit:// so quando ele aponta para esta copia. As configuracoes em
  %APPDATA%\Orbit e os dados do navegador integrado ficam. }
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Command: String;
begin
  if (CurUninstallStep = usUninstall)
    and RegQueryStringValue(HKCU, UrlKey + '\shell\open\command', '', Command)
    and (CompareText(Command, UrlCommand) = 0) then
    RegDeleteKeyIncludingSubkeys(HKCU, UrlKey);
end;

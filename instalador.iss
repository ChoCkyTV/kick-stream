; Gera o KickStream-Setup.exe a partir da pasta dist (Inno Setup 6).
; Uso: ISCC /DVersao=1.0.0 instalador.iss
#ifndef Versao
  #define Versao "0.0.0"
#endif

[Setup]
AppId={{6B0C5B62-0B7B-4B7E-9C0B-4F3C1A5D7E21}
AppName=Kick Stream
AppVersion={#Versao}
AppPublisher=Kick Stream
; Sem administrador: o app guarda o login e as configurações na própria pasta.
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\Kick Stream
DisableProgramGroupPage=yes
DisableDirPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
Compression=lzma2/max
SolidCompression=yes
SetupIconFile=icone.ico
UninstallDisplayIcon={app}\KickStream.exe
OutputDir=saida
OutputBaseFilename=KickStream-Setup
WizardStyle=modern
CloseApplications=yes

[Languages]
Name: "pt"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"

[Tasks]
Name: "atalho"; Description: "Criar um atalho na área de trabalho"

[Files]
Source: "dist\*"; DestDir: "{app}"; Excludes: "conta.bin,config.json,*.old,*.tmp"; Flags: recursesubdirs ignoreversion

[Icons]
Name: "{autoprograms}\Kick Stream"; Filename: "{app}\KickStream.exe"
Name: "{autodesktop}\Kick Stream"; Filename: "{app}\KickStream.exe"; Tasks: atalho

[Run]
Filename: "{app}\KickStream.exe"; Description: "Abrir o Kick Stream"; Flags: nowait postinstall skipifsilent
; Quando é o próprio programa que se atualiza, ele abre de novo sozinho.
Filename: "{app}\KickStream.exe"; Flags: nowait; Check: AbrirNoFim

[UninstallDelete]
Type: files; Name: "{app}\conta.bin"
Type: files; Name: "{app}\config.json"
Type: files; Name: "{app}\*.old"

[Code]
function AbrirNoFim: Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:ABRIR|0}') = '1');
end;

; Gera o KickStream-Setup.exe a partir da pasta dist (Inno Setup 6).
; Uso: ISCC /DVersao=1.0.0 instalador.iss
#ifndef Versao
  #define Versao "0.0.0"
#endif

; Onde o Windows guarda os atalhos que a pessoa fixou na barra de tarefas.
#define Fixados "{userappdata}\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"

[Setup]
AppId={{6B0C5B62-0B7B-4B7E-9C0B-4F3C1A5D7E21}
; O programa se chamava Kick Stream: AppId, pasta, KickStream.exe e o nome do
; instalador ficam como eram, para as versões antigas acharem a atualização e
; os logins continuarem.
AppName=Play Stream
AppVersion={#Versao}
AppPublisher=Play Stream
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
; Avisa o Windows para recarregar os ícones.
ChangesAssociations=yes

[Languages]
Name: "pt"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"

[Tasks]
Name: "atalho"; Description: "Criar um atalho na área de trabalho"

[Files]
Source: "dist\*"; DestDir: "{app}"; Excludes: "conta.bin,twitch.bin,twitch-player\*,config.json,*.old,*.tmp"; Flags: recursesubdirs ignoreversion
Source: "icone.ico"; DestDir: "{app}"; DestName: "play-verde.ico"; Flags: ignoreversion

[InstallDelete]
; Restos da Twitch, que só existiu na 1.3.0.
Type: files; Name: "{app}\twitch.bin"
Type: filesandordirs; Name: "{app}\twitch-player"
; Atalhos com o nome antigo.
Type: files; Name: "{autoprograms}\Kick Stream.lnk"
Type: files; Name: "{autodesktop}\Kick Stream.lnk"

[Icons]
; O Windows guarda o desenho pelo endereço do arquivo: tirando do próprio
; programa, a barra de tarefas continuaria mostrando o ícone antigo.
Name: "{autoprograms}\Play Stream"; Filename: "{app}\KickStream.exe"; IconFilename: "{app}\play-verde.ico"
Name: "{#Fixados}\Play Stream"; Filename: "{app}\KickStream.exe"; IconFilename: "{app}\play-verde.ico"; Check: Fixado('Play Stream')
Name: "{#Fixados}\Kick Stream"; Filename: "{app}\KickStream.exe"; IconFilename: "{app}\play-verde.ico"; Check: Fixado('Kick Stream')
Name: "{autodesktop}\Play Stream"; Filename: "{app}\KickStream.exe"; IconFilename: "{app}\play-verde.ico"; Tasks: atalho

[Run]
Filename: "{app}\KickStream.exe"; Description: "Abrir o Play Stream"; Flags: nowait postinstall skipifsilent
; Quando é o próprio programa que se atualiza, ele abre de novo sozinho.
Filename: "{app}\KickStream.exe"; Flags: nowait; Check: AbrirNoFim

[UninstallDelete]
Type: files; Name: "{app}\conta.bin"
Type: files; Name: "{app}\twitch.bin"
Type: filesandordirs; Name: "{app}\twitch-player"
Type: files; Name: "{app}\config.json"
Type: files; Name: "{app}\*.old"

[Code]
function Fixado(Nome: String): Boolean;
begin
  Result := FileExists(ExpandConstant('{#Fixados}\') + Nome + '.lnk');
end;

function AbrirNoFim: Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:ABRIR|0}') = '1');
end;

# .\build.ps1         compila e monta a pasta dist\ (mantém canais e login)
# .\build.ps1 -Test   roda os testes (em release: em debug o linker solta importações)
# .\build.ps1 -Pacote gera também o KickStream.zip para mandar a amigos
# Requer rustup (toolchain x86_64-pc-windows-gnu). Não precisa de Visual Studio:
# as.exe e dlltool.exe (GNU binutils, do w64devkit) ficam em tools\bin.
param([switch]$Test, [switch]$UiTest, [switch]$Pacote)
$ErrorActionPreference = 'Stop'
(Get-Process -Id $PID).PriorityClass = 'BelowNormal'
Set-Location $PSScriptRoot
$env:PATH = "$PSScriptRoot\tools\bin;$env:USERPROFILE\.cargo\bin;$env:PATH"

if ($Test) { & cargo test --release; exit $LASTEXITCODE }
if ($UiTest) {
    & cargo build --release --features ui-test
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    & .\set-icon.ps1 target\release\kick-stream.exe, target\release\kick-login.exe
    New-Item -ItemType Directory -Force target\ui-test | Out-Null
    Copy-Item target\release\kick-stream.exe target\ui-test\KickStream.exe -Force
    Copy-Item target\release\kick-login.exe target\ui-test\KickLogin.exe -Force
    exit 0
}
& cargo build --release
if ($LASTEXITCODE) { exit $LASTEXITCODE }
& .\set-icon.ps1 target\release\kick-stream.exe, target\release\kick-login.exe
& .\check-imports.ps1 target\release\kick-stream.exe, target\release\kick-login.exe
if ($LASTEXITCODE) { exit $LASTEXITCODE }
New-Item -ItemType Directory -Force dist | Out-Null
# Com o app aberto o Windows trava o .exe, mas deixa renomear: a janela em uso
# continua na versao antiga, e a proxima abertura ja pega a nova.
Remove-Item dist\*.old -Force -ErrorAction SilentlyContinue
foreach ($pair in @(@('kick-stream', 'KickStream'), @('kick-login', 'KickLogin'))) {
    $from, $to = "target\release\$($pair[0]).exe", "dist\$($pair[1]).exe"
    try { Copy-Item $from $to -Force }
    catch {
        Move-Item $to "$to.$PID.old" -Force
        Copy-Item $from $to
    }
}
$loader = Get-ChildItem target\release\build -Recurse -Filter WebView2Loader.dll |
    Where-Object { $_.Directory.Name -eq 'x64' } | Sort-Object LastWriteTime | Select-Object -Last 1
if (-not (Test-Path dist\WebView2Loader.dll)) { Copy-Item $loader.FullName dist\ }
Copy-Item LEIA-ME.txt dist\ -Force
Copy-Item fonts\OFL.txt dist\LICENCA-FONTE-INTER.txt -Force
if (-not (Test-Path dist\libmpv-2.dll)) { Copy-Item vendor\libmpv-2.dll dist\ }
if (-not (Test-Path dist\voz\modelo.bin)) { Copy-Item vendor\voz dist\ -Recurse -Force }
if ($Pacote) {
    # Lista fechada: a sessão (conta.bin) e a config de quem gera nunca entram.
    $files = 'KickStream.exe', 'KickLogin.exe', 'libmpv-2.dll', 'WebView2Loader.dll', 'LEIA-ME.txt',
        'LICENCA-FONTE-INTER.txt', 'voz'
    Compress-Archive -Path ($files | ForEach-Object { "dist\$_" }) -DestinationPath KickStream.zip -Force
}

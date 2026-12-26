# Baixa o que nao fica no repositorio (video, voz e ferramentas do linker) para
# vendor\ e tools\, conferindo cada arquivo. Precisa do 7-Zip.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Set-Location $PSScriptRoot
$zip7 = (Get-Command 7z -ErrorAction SilentlyContinue).Source
if (-not $zip7) { $zip7 = "$env:ProgramFiles\7-Zip\7z.exe" }
$tmp = Join-Path ([IO.Path]::GetTempPath()) "kick-stream-pecas"
New-Item -ItemType Directory -Force $tmp, vendor\voz, tools\bin | Out-Null

function Test-Hash($file, $hash) {
    (Test-Path $file) -and (Get-FileHash $file -Algorithm SHA256).Hash -eq $hash
}
function Get-File($name, $urls) {
    foreach ($url in $urls) {
        & curl.exe -sSfL --retry 3 -o "$tmp\$name" $url
        if ($LASTEXITCODE -eq 0) { return }
    }
    throw "Nao consegui baixar $name"
}
function Expand-Piece($name, $files) {
    & $zip7 e "$tmp\$name" "-o$tmp\$name-aberto" -y -r $files | Out-Null
    if ($LASTEXITCODE) { throw "Nao consegui abrir $name" }
    "$tmp\$name-aberto"
}
function Assert-Hash($file, $hash) {
    if (-not (Test-Hash $file $hash)) { throw "$file veio diferente do esperado" }
}

$mpv = '0cdea144d82472c0fa7b74e6184d30cbea123d2bcad9f4f8dec9bded4fccb62a'
if (-not (Test-Hash vendor\libmpv-2.dll $mpv)) {
    # Fica no repositorio porque a pagina de origem apaga as versoes antigas.
    & $zip7 x pecas\libmpv-2.7z -ovendor -y | Out-Null
    Assert-Hash vendor\libmpv-2.dll $mpv
}

$model = 'ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb'
if (-not (Test-Hash vendor\voz\modelo.bin $model)) {
    Get-File modelo.bin @('https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small-q5_1.bin')
    Assert-Hash "$tmp\modelo.bin" $model
    Move-Item "$tmp\modelo.bin" vendor\voz\ -Force
}

if (-not (Test-Path vendor\voz\whisper-cli.exe)) {
    $base = 'https://github.com/ggml-org/whisper.cpp'
    Get-File whisper.zip @("$base/releases/download/b5907/whisper-bin-x64.zip")
    Assert-Hash "$tmp\whisper.zip" 'ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b'
    $from = Expand-Piece whisper.zip @('whisper-cli.exe', 'whisper.dll', 'ggml*.dll')
    Copy-Item "$from\*" vendor\voz\
    Get-File LICENCA-WHISPER.txt @('https://raw.githubusercontent.com/ggml-org/whisper.cpp/b5907/LICENSE')
    Move-Item "$tmp\LICENCA-WHISPER.txt" vendor\voz\ -Force
}

$as = 'f378e705553ec63b594c0d3af43a906ab8a55fc9398bd474c2e8b3d7ce5d25a8'
$dlltool = '99642274d0a4d7db547bb2a7d938a0994b22176deb9a038e1419e6b3bd810da6'
if (-not ((Test-Hash tools\bin\as.exe $as) -and (Test-Hash tools\bin\dlltool.exe $dlltool))) {
    $f = 'w64devkit-x64-2.12.1.7z.exe'
    Get-File $f @("https://github.com/skeeto/w64devkit/releases/download/v2.12.1/$f")
    & $zip7 x "$tmp\$f" "-o$tmp\$f-aberto" -y w64devkit\bin\as.exe w64devkit\bin\dlltool.exe | Out-Null
    Copy-Item "$tmp\$f-aberto\w64devkit\bin\*.exe" tools\bin\
    Assert-Hash tools\bin\as.exe $as
    Assert-Hash tools\bin\dlltool.exe $dlltool
}
Remove-Item $tmp -Recurse -Force
'Pecas prontas.'

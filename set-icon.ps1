# Grava o icone.ico dentro do .exe: e dele que a barra de tarefas e o Explorador tiram o icone.
param([string[]]$Exe, [string]$Ico = "$PSScriptRoot\icone.ico")
$ErrorActionPreference = 'Stop'
Add-Type @"
using System; using System.Runtime.InteropServices;
public class Res {
  [DllImport("kernel32", SetLastError=true, CharSet=CharSet.Unicode)] public static extern IntPtr BeginUpdateResource(string f, bool del);
  [DllImport("kernel32", SetLastError=true)] public static extern bool UpdateResource(IntPtr h, IntPtr type, IntPtr name, ushort lang, byte[] data, int size);
  [DllImport("kernel32", SetLastError=true)] public static extern bool EndUpdateResource(IntPtr h, bool discard);
}
"@
$bytes = [IO.File]::ReadAllBytes($Ico)
$count = [BitConverter]::ToUInt16($bytes, 4)
foreach ($path in $Exe) {
    $full = (Resolve-Path $path).Path
    $done = $false
    # O antivirus pode segurar o arquivo recem-criado por um instante.
    for ($try = 0; $try -lt 10 -and -not $done; $try++) {
        if ($try) { Start-Sleep -Milliseconds 500 }
        $h = [Res]::BeginUpdateResource($full, $false)
        if ($h -eq [IntPtr]::Zero) { continue }
        $group = New-Object IO.MemoryStream
        $group.Write($bytes, 0, 6)
        $ok = $true
        for ($i = 0; $i -lt $count; $i++) {
            $e = 6 + 16 * $i
            $size = [BitConverter]::ToInt32($bytes, $e + 8)
            $data = New-Object byte[] $size
            [Array]::Copy($bytes, [BitConverter]::ToInt32($bytes, $e + 12), $data, 0, $size)
            $ok = $ok -and [Res]::UpdateResource($h, [IntPtr]3, [IntPtr]($i + 1), 0, $data, $size)
            $group.Write($bytes, $e, 12)
            $group.Write([BitConverter]::GetBytes([uint16]($i + 1)), 0, 2)
        }
        $g = $group.ToArray()
        $ok = $ok -and [Res]::UpdateResource($h, [IntPtr]14, [IntPtr]1, 0, $g, $g.Length)
        $done = [Res]::EndUpdateResource($h, -not $ok) -and $ok
    }
    if (-not $done) { Write-Error "Nao consegui gravar o icone em $path" }
    "$path com icone"
}

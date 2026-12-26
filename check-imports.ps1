# Falha se algum executável tiver função do Windows sem ligação. O linker GNU
# às vezes deixa importações fora das tabelas, e o programa só quebra ao usá-las.
param([Parameter(Mandatory)][string[]]$Files)
$ErrorActionPreference = 'Stop'
foreach ($f in $Files) {
    $d = [IO.File]::ReadAllBytes((Resolve-Path $f))
    $pe = [BitConverter]::ToInt32($d, 60)
    $count = [BitConverter]::ToUInt16($d, $pe + 6)
    $first = $pe + 24 + [BitConverter]::ToUInt16($d, $pe + 20)
    $va = $null
    for ($i = 0; $i -lt $count; $i++) {
        $s = $first + 40 * $i
        if ([Text.Encoding]::ASCII.GetString($d, $s, 6) -eq '.idata') {
            $size = [BitConverter]::ToInt32($d, $s + 8); $va = [BitConverter]::ToInt32($d, $s + 12)
            $raw = [BitConverter]::ToInt32($d, $s + 20)
        }
    }
    if ($null -eq $va) { throw "$f sem .idata" }
    $bound = @{}; $max = 0
    for ($p = [BitConverter]::ToInt32($d, $pe + 144) - $va + $raw; [BitConverter]::ToInt32($d, $p + 12); $p += 20) {
        for ($t = [BitConverter]::ToInt32($d, $p + 16); [BitConverter]::ToInt64($d, $t - $va + $raw); $t += 8) { $bound[$t] = 1 }
        $max = [Math]::Max($max, $t)
    }
    $min = [int]($bound.Keys | Measure-Object -Minimum).Minimum
    $loose = for ($t = $min; $t -lt $max + 256 -and $t + 8 -le $va + $size; $t += 8) {
        $v = [BitConverter]::ToInt64($d, $t - $va + $raw)
        if (-not $bound[$t] -and $v -gt $va -and $v -lt $va + $size) {
            $o = [int]$v - $va + $raw + 2; $e = $o; while ($d[$e]) { $e++ }
            [Text.Encoding]::ASCII.GetString($d, $o, $e - $o)
        }
    }
    if ($loose) { Write-Host "$f importacoes soltas: $($loose -join ', ')"; exit 1 }
    Write-Host "$f ok ($($bound.Count) importacoes)"
}

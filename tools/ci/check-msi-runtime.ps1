<#
.SYNOPSIS
    MSI 안의 exe·DLL 이 요구하는 Visual C++ 런타임이 MSI 에 들어 있는지 임포트 표로 확인한다.
.DESCRIPTION
    CI 러너에는 런타임이 늘 깔려 있어 설치·실행 시험으로는 누락이 드러나지 않는다.
      - 런타임 DLL 은 요구하는 파일과 같은 폴더에 있어야 한다(지연 로드도 본다).
      - unim_tsf*.dll·unim_charhook*.dll 은 남의 프로세스에 올라가므로 런타임 DLL 을 아예 요구하지 않아야 한다.
        함께 정적으로 링크하는 팝업·CLI 도 같이 본다(windows-msi.yml 의 crt-static 빌드).
      - unim_tsf*.dll 은 메시지 훅 API 를 가져오지 않아야 한다(백신 오탐). unim_charhook*.dll 에만 둔다.
.PARAMETER Dir
    MSI 를 이미 풀어 둔 폴더. MsiPath 대신 준다.
#>
param(
    [string] $MsiPath,
    [string] $Dir
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# msvcrt.dll 과 api-ms-win-crt-*(UCRT)는 Windows 에 들어 있다.
$RUNTIME = '^(vcruntime|msvcp|msvcr|concrt|vccorlib|vcomp|vcamp|mfc|atl)\d'
$STATIC = 'unim_tsf.dll', 'unim_tsf32.dll', 'unim_charhook.dll', 'unim_charhook32.dll', 'unim-popup-win.exe', 'unim-cli.exe'

function Get-PeImports([string] $Path) {
    $b = [System.IO.File]::ReadAllBytes($Path)
    $pe = [BitConverter]::ToInt32($b, 0x3C)
    if ([BitConverter]::ToUInt32($b, $pe) -ne 0x4550) { throw "PE 가 아니다: $Path" }
    $nSections = [BitConverter]::ToUInt16($b, $pe + 6)
    $opt = $pe + 24
    $sections = $opt + [BitConverter]::ToUInt16($b, $pe + 20)
    # 데이터 디렉터리의 시작 위치는 PE32+ 와 PE32 가 다르다.
    $dirs = $opt + $(if ([BitConverter]::ToUInt16($b, $opt) -eq 0x20B) { 112 } else { 96 })

    $toOffset = {
        param([uint32] $Rva)
        for ($i = 0; $i -lt $nSections; $i++) {
            $s = $sections + 40 * $i
            $va = [BitConverter]::ToUInt32($b, $s + 12)
            $rawSize = [BitConverter]::ToUInt32($b, $s + 16)
            if ($Rva -ge $va -and $Rva -lt $va + $rawSize) {
                return [int]($Rva - $va + [BitConverter]::ToUInt32($b, $s + 20))
            }
        }
        throw "RVA 0x$($Rva.ToString('X')) 가 어느 섹션에도 없다: $Path"
    }
    # 1 = 임포트(20바이트 항목, 이름 +12), 13 = 지연 임포트(32바이트 항목, 이름 +4)
    foreach ($t in @(@(1, 20, 12), @(13, 32, 4))) {
        $rva = [BitConverter]::ToUInt32($b, $dirs + 8 * $t[0])
        if ($rva -eq 0) { continue }
        for ($p = & $toOffset $rva; ; $p += $t[1]) {
            $name = [BitConverter]::ToUInt32($b, $p + $t[2])
            if ($name -eq 0) { break }
            $o = & $toOffset $name
            [System.Text.Encoding]::ASCII.GetString($b, $o, [Array]::IndexOf($b, [byte]0, $o) - $o)
        }
    }
}

if ($MsiPath) {
    $msi = (Resolve-Path -LiteralPath $MsiPath).ProviderPath
    $Dir = Join-Path ([System.IO.Path]::GetTempPath()) "unim-msi-$([guid]::NewGuid())"
    $p = Start-Process msiexec.exe -Wait -PassThru -ArgumentList @('/a', "`"$msi`"", '/qn', "TARGETDIR=`"$Dir`"")
    if ($p.ExitCode -ne 0) { throw "msiexec /a 실패 (exit $($p.ExitCode))" }
}
$files = @(Get-ChildItem -LiteralPath $Dir -Recurse -File | Where-Object { $_.Extension -in '.exe', '.dll' })
foreach ($n in $STATIC) { if ($files.Name -notcontains $n) { throw "$n 이 없다: $Dir" } }

$bad = 0
foreach ($f in $files) {
    $need = @(Get-PeImports $f.FullName | Where-Object { $_ -match $RUNTIME } | Sort-Object -Unique)
    $wrong = @(if ($STATIC -contains $f.Name) { $need }
               else { $need | Where-Object { -not (Test-Path -LiteralPath (Join-Path $f.DirectoryName $_)) } })
    Write-Host ("  {0,-4} {1}: {2}" -f $(if ($wrong) { 'FAIL' } else { 'ok' }), $f.Name, $(if ($need) { $need -join ', ' } else { '런타임 DLL 불필요' }))
    if ($wrong) {
        Write-Host "::error::$($f.Name) 이 요구하는 런타임이 MSI 에 없거나 정적으로 링크되지 않았다: $($wrong -join ', ')"
        $bad++
    }
}
foreach ($f in $files | Where-Object { $_.Name -like 'unim_tsf*.dll' }) {
    $text = [System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes($f.FullName))
    if ($text.Contains('SetWindowsHookEx')) { throw "$($f.Name) 이 메시지 훅 API 를 가져온다" }
}
if ($bad) { throw "Visual C++ 런타임 검사 실패: 파일 $bad 개" }
Write-Host "check-msi-runtime: exe·DLL $($files.Count)개 통과"

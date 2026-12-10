<#
.SYNOPSIS
    음성 MSI(installer/wix/unim-voice.wxs)에 들어갈 DLL 컴포넌트 조각(.wxi)을 만든다.
.DESCRIPTION
    스테이지 폴더의 transcribe.dll 과 ggml*.dll 을 모두 컴포넌트 하나씩으로 적는다.
    DLL 목록은 dynamic-backends 빌드가 정하므로(ISA 별 CPU 변형, Vulkan) 손으로 적지 않는다.
    컴포넌트 GUID 는 "*" (경로 기반 자동 생성, 같은 경로면 같은 값).
#>
param(
    [Parameter(Mandatory = $true)][string] $DllDir,
    [Parameter(Mandatory = $true)][string] $Out
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$dlls = @(Get-ChildItem -LiteralPath $DllDir -Filter *.dll |
          Where-Object { $_.Name -match '^(transcribe|ggml.*)\.dll$' } | Sort-Object Name)
if (-not ($dlls | Where-Object { $_.Name -eq 'transcribe.dll' })) { throw "transcribe.dll 없음: $DllDir" }
if (-not ($dlls | Where-Object { $_.Name -like 'ggml*.dll' })) { throw "ggml*.dll 없음: $DllDir" }

$sb = New-Object System.Text.StringBuilder
[void]$sb.AppendLine('<?xml version="1.0" encoding="UTF-8"?>')
[void]$sb.AppendLine('<Include xmlns="http://schemas.microsoft.com/wix/2006/wi">')
[void]$sb.AppendLine('  <Fragment>')
[void]$sb.AppendLine('    <DirectoryRef Id="VOICEDIR">')
foreach ($d in $dlls) {
    $id = 'voice_dll_' + ($d.BaseName -replace '[^A-Za-z0-9_]', '_')
    $src = $d.FullName
    [void]$sb.AppendLine("      <Component Id=`"c_$id`" Guid=`"*`" Win64=`"yes`">")
    [void]$sb.AppendLine("        <File Id=`"$id`" Name=`"$($d.Name)`" Source=`"$src`" KeyPath=`"yes`" />")
    [void]$sb.AppendLine('      </Component>')
}
[void]$sb.AppendLine('    </DirectoryRef>')
[void]$sb.AppendLine('  </Fragment>')
[void]$sb.AppendLine('  <Fragment>')
[void]$sb.AppendLine('    <ComponentGroup Id="VoiceDlls">')
foreach ($d in $dlls) {
    $id = 'voice_dll_' + ($d.BaseName -replace '[^A-Za-z0-9_]', '_')
    [void]$sb.AppendLine("      <ComponentRef Id=`"c_$id`" />")
}
[void]$sb.AppendLine('    </ComponentGroup>')
[void]$sb.AppendLine('  </Fragment>')
[void]$sb.AppendLine('</Include>')
[System.IO.File]::WriteAllText($Out, $sb.ToString(), (New-Object System.Text.UTF8Encoding($false)))
Write-Host "gen-voice-wxi: DLL $($dlls.Count)개 -> $Out"
$dlls | ForEach-Object { Write-Host "  $($_.Name)" }

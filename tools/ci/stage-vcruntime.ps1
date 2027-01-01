<#
.SYNOPSIS
    MSI 에 담을 Visual C++ 런타임 DLL(x64)을 Visual Studio 의 재배포 폴더에서 복사한다.
.DESCRIPTION
    재배포가 허용된 VC\Redist\MSVC 아래 파일만 쓴다. System32 의 사본은 쓰지 않는다.
    여러 버전이 있으면 가장 새것을 고른다(컴파일러보다 낮은 런타임은 앱을 깨뜨릴 수 있다).
#>
param(
    [Parameter(Mandatory = $true)][string]   $Out,
    [Parameter(Mandatory = $true)][string[]] $Names
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$roots = @(& $vswhere -products * -property installationPath)
$crt = $roots |
    ForEach-Object { Get-ChildItem -Path (Join-Path $_ 'VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT') -Directory -ErrorAction SilentlyContinue } |
    Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'vcruntime140.dll') } |
    Sort-Object { [version](Get-Item -LiteralPath (Join-Path $_.FullName 'vcruntime140.dll')).VersionInfo.FileVersionRaw } -Descending |
    Select-Object -First 1
if (-not $crt) { throw "Visual C++ 재배포 폴더를 찾지 못했다: $($roots -join ', ')" }

New-Item -ItemType Directory -Path $Out -Force | Out-Null
Write-Host "stage-vcruntime: $($crt.FullName) -> $Out"
foreach ($n in $Names) {
    $src = Join-Path $crt.FullName $n
    Copy-Item -LiteralPath $src -Destination $Out -Force
    Write-Host "  $n $((Get-Item -LiteralPath $src).VersionInfo.FileVersionRaw)"
}

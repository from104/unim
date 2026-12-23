<#
.SYNOPSIS
    본 MSI + 별도 음성 MSI(0.5.1 까지)를 깐 PC 에서 새 통합 MSI 로 올리는 시험.
.DESCRIPTION
    옛 본 MSI → 옛 음성 MSI → 새 MSI 순으로 설치하고 아래를 단언한다. 하나라도 어긋나면 exit 1.
      1) 「UNIM Voice Input」 항목이 사라지고 UNIM 항목은 하나만 남는다
      2) UNIM\voice 의 exe·DLL 이 새 빌드와 바이트 단위로 같고, 남거나 빠진 파일이 없다
      3) Voice 레지스트리 두 보기의 Version 이 새 버전이다
      4) unim-voice.exe 가 뜬다
      5) 새 MSI 를 제거하면 설치 폴더와 Voice 키가 남지 않는다
#>
param(
    [Parameter(Mandatory = $true)][string] $OldDir,
    [Parameter(Mandatory = $true)][string] $MsiPath,
    [Parameter(Mandatory = $true)][string] $VoiceStage,
    [string] $ArtifactDir = 'msi-verify'
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch { }

New-Item -ItemType Directory -Path $ArtifactDir -Force | Out-Null
$art = (Resolve-Path -LiteralPath $ArtifactDir).Path
$msi = (Resolve-Path -LiteralPath $MsiPath).Path
$stage = (Resolve-Path -LiteralPath $VoiceStage).Path
$inst = Join-Path $env:ProgramFiles 'UNIM'
$voice = Join-Path $inst 'voice'
$voiceKeys = @('HKLM:\SOFTWARE\atit.org\UNIM\Voice', 'HKLM:\SOFTWARE\WOW6432Node\atit.org\UNIM\Voice')

function Assert-That([bool] $Ok, [string] $What) {
    if (-not $Ok) { Write-Host "::error::업그레이드 시험 실패: $What"; exit 1 }
    Write-Host "  ok  $What"
}

function Invoke-Msi([string] $Verb, [string] $Path, [string] $LogName) {
    $log = Join-Path $art $LogName
    $p = Start-Process msiexec.exe -Wait -PassThru -ArgumentList @($Verb, "`"$Path`"", '/qn', '/norestart', '/l*v', "`"$log`"")
    if ($p.ExitCode -notin 0, 3010) { Get-Content -LiteralPath $log -Tail 60 | Write-Host }
    Assert-That ($p.ExitCode -in 0, 3010) "msiexec $Verb $(Split-Path -Leaf $Path) (exit $($p.ExitCode))"
}

function Get-UnimProducts {
    @(Get-ChildItem 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall' |
        ForEach-Object { $_.GetValue('DisplayName') } | Where-Object { $_ -like 'UNIM*' })
}

# 받은 옛 MSI 를 릴리스 체크섬과 대조한다.
$oldMain = $null; $oldVoice = $null
foreach ($m in @('SHA256SUMS-msi', 'SHA256SUMS-voice-msi')) {
    $line = (Get-Content -LiteralPath (Join-Path $OldDir $m) | Select-Object -First 1)
    $hash, $name = $line -split '\s+\*?', 2
    $path = (Resolve-Path -LiteralPath (Join-Path $OldDir $name.Trim())).Path
    Assert-That ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -eq $hash) "체크섬 $name"
    if ($name -like 'unim-voice-*') { $oldVoice = $path } else { $oldMain = $path }
}

# 앞 단계의 제거가 실패해 새 MSI 가 남았으면 치우고 시작한다(제거 자체의 합격 여부는 4단계가 본다).
if (@(Get-UnimProducts).Count -ne 0) {
    Write-Host '::warning::앞 단계가 UNIM 을 남겨 두어 먼저 제거한다'
    Invoke-Msi '/x' $msi 'upgrade-0-cleanup.log'
}
Assert-That (@(Get-UnimProducts).Count -eq 0) '시작할 때 UNIM 이 깔려 있지 않다'
Invoke-Msi '/i' $oldMain 'upgrade-1-old-main.log'
Invoke-Msi '/i' $oldVoice 'upgrade-2-old-voice.log'
Assert-That ((Get-UnimProducts) -contains 'UNIM Voice Input') '옛 음성 MSI 가 등록됐다'
Assert-That (Test-Path -LiteralPath (Join-Path $voice 'unim-voice.exe')) '옛 음성 파일이 있다'

Invoke-Msi '/i' $msi 'upgrade-3-new.log'
$products = @(Get-UnimProducts)
Assert-That ($products.Count -eq 1 -and $products[0] -eq 'UNIM Korean IME') "설치 항목이 하나다 ($($products -join ', '))"

$want = @(Get-ChildItem -LiteralPath $stage -File | Where-Object { $_.Extension -in '.exe', '.dll' })
foreach ($f in $want) {
    $p = Join-Path $voice $f.Name
    $same = (Test-Path -LiteralPath $p) -and ((Get-FileHash -LiteralPath $p).Hash -eq (Get-FileHash -LiteralPath $f.FullName).Hash)
    Assert-That $same "voice\$($f.Name) 이 새 빌드와 같다"
}
$got = @(Get-ChildItem -LiteralPath $voice -File | Where-Object { $_.Extension -in '.exe', '.dll' })
Assert-That ($got.Count -eq $want.Count) "voice 의 exe·DLL 개수 $($got.Count) = $($want.Count)"

$docs = @(Get-ChildItem -LiteralPath $voice -File | Where-Object { $_.Extension -notin '.exe', '.dll' })
Assert-That ($docs.Count -eq 5) "voice 의 고지·라이선스 파일 5개 ($($docs.Name -join ', '))"

$leaf = Split-Path -Leaf $msi
$ver = [regex]::Match($leaf, '^unim-(\d+\.\d+\.\d+)-').Groups[1].Value
foreach ($k in $voiceKeys) {
    $reg = Get-ItemProperty -LiteralPath $k
    Assert-That ($reg.Version -eq $ver) "$k Version=$($reg.Version)"
    Assert-That ("$($reg.InstallDir)".TrimEnd('\') -eq $voice) "$k InstallDir=$($reg.InstallDir)"
}
$p = Start-Process -FilePath (Join-Path $voice 'unim-voice.exe') -ArgumentList '--help' -PassThru -Wait -WindowStyle Hidden
Assert-That ($p.ExitCode -eq 0) "unim-voice.exe --help (exit $($p.ExitCode))"

Invoke-Msi '/x' $msi 'upgrade-4-uninstall.log'
Assert-That (@(Get-UnimProducts).Count -eq 0) '제거 뒤 설치 항목이 없다'
for ($i = 0; $i -lt 30 -and (Test-Path -LiteralPath $inst); $i++) { Start-Sleep -Milliseconds 500 }
Assert-That (-not (Test-Path -LiteralPath $inst)) '제거 뒤 설치 폴더가 없다'
foreach ($k in $voiceKeys) { Assert-That (-not (Test-Path -LiteralPath $k)) "제거 뒤 $k 없음" }
Write-Host '업그레이드 시험 통과'
exit 0

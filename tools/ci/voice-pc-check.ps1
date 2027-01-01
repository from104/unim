# unim-voice Windows PC 점검 — voice-pc-check.cmd 가 부른다 (관리자 권한 불필요, 이 폴더와 %LOCALAPPDATA%\unim\models 밖에는 쓰지 않는다)
# 결과: 이 폴더의 unim-voice-check-result.txt (UTF-8, 끝에 메모장으로 연다)
$ErrorActionPreference = 'Continue'
$OutputEncoding = [System.Text.Encoding]::UTF8
try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch {}

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$exe = Join-Path $here 'unim-voice.exe'
$out = Join-Path $here 'unim-voice-check-result.txt'
$tmp = Join-Path $env:TEMP 'unim-voice-check'
New-Item -ItemType Directory -Force $tmp | Out-Null

if (-not (Test-Path -LiteralPath $exe)) {
  Write-Host ''
  Write-Host 'unim-voice.exe 가 같은 폴더에 없습니다. zip 파일을 먼저 "모두 압축 풀기" 한 뒤, 풀린 폴더 안에서 다시 실행해 주세요.' -ForegroundColor Yellow
  exit 1
}
try { Set-Content -LiteralPath $out -Value '' -Encoding UTF8 -ErrorAction Stop }
catch { $out = Join-Path ([Environment]::GetFolderPath('Desktop')) 'unim-voice-check-result.txt'; Set-Content -LiteralPath $out -Value '' -Encoding UTF8 }

function Log([string]$s) { Add-Content -LiteralPath $out -Value $s -Encoding UTF8 }
function Section([string]$t) { Log ''; Log ('=== ' + $t + ' ==='); Write-Host ('[' + $t + ']') }

# exe 를 돌려 표준 출력·오류를 결과 파일에 붙이고 걸린 시간을 적는다.
function Run([string[]]$a) {
  $o = Join-Path $tmp 'o.txt'; $e = Join-Path $tmp 'e.txt'
  $q = ($a | ForEach-Object { if ($_ -match '\s') { '"' + $_ + '"' } else { $_ } }) -join ' '
  Log ('> unim-voice ' + $q)
  $sw = [Diagnostics.Stopwatch]::StartNew()
  try {
    $p = Start-Process -FilePath $exe -ArgumentList $q -NoNewWindow -Wait -PassThru -RedirectStandardOutput $o -RedirectStandardError $e -WorkingDirectory $here
    $code = $p.ExitCode
  } catch { Log ('실행 실패: ' + $_.Exception.Message); return }
  $sw.Stop()
  foreach ($f in @($o, $e)) { if ((Test-Path $f) -and (Get-Item $f).Length -gt 0) { Get-Content -LiteralPath $f -Encoding UTF8 | ForEach-Object { Log $_ } } }
  Log ('(종료 코드 ' + $code + ', 걸린 시간 ' + [math]::Round($sw.Elapsed.TotalSeconds, 1) + '초)')
}

Write-Host ''
Write-Host 'unim-voice 점검을 시작합니다. 5~15분 걸립니다(모델 약 335MB 를 받습니다). 창을 닫지 말고 기다려 주세요.'
Write-Host ''

Section 'Windows / CPU / GPU / 메모리'
try {
  $os = Get-CimInstance Win32_OperatingSystem
  Log ('Windows: ' + $os.Caption + ' 버전 ' + $os.Version + ' (빌드 ' + $os.BuildNumber + ', ' + $os.OSArchitecture + ')')
  Get-CimInstance Win32_Processor | ForEach-Object { Log ('CPU: ' + $_.Name + ' / 코어 ' + $_.NumberOfCores + ' / 스레드 ' + $_.NumberOfLogicalProcessors) }
  Get-CimInstance Win32_VideoController | ForEach-Object { Log ('GPU: ' + $_.Name + ' / 드라이버 ' + $_.DriverVersion) }
  Log ('메모리: ' + [math]::Round($os.TotalVisibleMemorySize / 1MB, 1) + ' GB')
} catch { Log ('조회 실패: ' + $_.Exception.Message) }

Section '브라우저 다운로드 표식 (Zone.Identifier)'
foreach ($n in 'unim-voice.exe', 'transcribe.dll', 'voice-pc-check.ps1') {
  $f = Join-Path $here $n
  $z = $null
  try { $z = Get-Item -LiteralPath $f -Stream Zone.Identifier -ErrorAction Stop } catch {}
  if ($z) { Log ($n + ': 있음 (인터넷에서 받은 파일로 표시됨)'); try { Get-Content -LiteralPath $f -Stream Zone.Identifier | ForEach-Object { Log ('    ' + $_) } } catch {} }
  else { Log ($n + ': 없음') }
}

Section '마이크 개인정보 설정 (레지스트리)'
$cap = 'SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone'
foreach ($r in @(@('HKCU', 'HKCU:\' + $cap), @('HKCU 데스크톱 앱', 'HKCU:\' + $cap + '\NonPackaged'), @('HKLM', 'HKLM:\' + $cap), @('HKLM 데스크톱 앱', 'HKLM:\' + $cap + '\NonPackaged'))) {
  $v = $null
  try { $v = (Get-ItemProperty -LiteralPath $r[1] -Name Value -ErrorAction Stop).Value } catch {}
  if ($null -eq $v) { Log ($r[0] + ': (값 없음)') } else { Log ($r[0] + ': ' + $v + '  (Allow=허용, Deny=차단)') }
}

Section '장치 (--list-devices)'
Run @('--list-devices')

Section '전역 단축키 (--probe-hotkey)'
Run @('--probe-hotkey')

Section '모델 받기 (--download-model cohere-transcribe-2.0-nano)'
Write-Host ''
Write-Host '지금 음성 인식 모델(약 335MB)을 받습니다. 받는 곳: %LOCALAPPDATA%\unim\models' -ForegroundColor Cyan
Write-Host '인터넷 속도에 따라 몇 분 걸립니다. 점이 늘어나는 동안 기다려 주세요.'
Log '> unim-voice --download-model cohere-transcribe-2.0-nano'
$sw = [Diagnostics.Stopwatch]::StartNew(); $np = 0
& $exe --download-model cohere-transcribe-2.0-nano 2>&1 | ForEach-Object {
  $l = "$_"
  if ($l -like 'progress*') { $np++; if ($np % 40 -eq 0) { Write-Host -NoNewline '.' } }
  else { Log $l }
}
$sw.Stop(); Write-Host ''
Log ('(종료 코드 ' + $LASTEXITCODE + ', 걸린 시간 ' + [math]::Round($sw.Elapsed.TotalSeconds, 1) + '초)')
$m = Join-Path $env:LOCALAPPDATA 'unim\models'
if (Test-Path $m) { Get-ChildItem $m -File | ForEach-Object { Log ('모델 파일: ' + $_.Name + ' ' + [math]::Round($_.Length / 1MB, 1) + ' MB') } }

$wavs = @(Get-ChildItem (Join-Path $here 'voice-probe-samples') -Filter *.wav -ErrorAction SilentlyContinue | Sort-Object Name | ForEach-Object { $_.FullName })
if ($wavs.Count -eq 0) { Log '표본 wav 가 없어 인식 시험을 건너뜁니다.' }
else {
  foreach ($be in 'cpu', 'auto') {
    Section ('받아쓰기 시험 (--backend ' + $be + ')  표: 파일 / 처리속도 RTF / 결과')
    Write-Host '받아쓰기 시험 중입니다. 처음 한 번은 모델을 읽느라 오래 걸릴 수 있습니다.'
    Run (@('--wav') + $wavs + @('--voice-model', 'cohere-transcribe-2.0-nano', '--backend', $be, '--tsv'))
  }
  Log ''
  Log '(RTF = 처리 시간 / 말한 길이. 1 보다 작으면 말한 속도보다 빠르다. 목표 0.5 이하)'
}

Log ''
Log ('끝: ' + (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'))
Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
Write-Host ''
Write-Host ('점검이 끝났습니다. 결과 파일: ' + $out) -ForegroundColor Green
Write-Host '메모장에 열립니다. 이 파일을 보내 주세요.'
Start-Process notepad.exe -ArgumentList ('"' + $out + '"')

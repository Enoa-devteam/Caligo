[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$CaligoExe,
    [Parameter(Mandatory)][int]$TargetPid,
    [Parameter(Mandatory)][string]$ExpectedCreatedFiletime,
    [Parameter(Mandatory)][string]$Bridge,
    [Parameter(Mandatory)][string]$Manifest,
    [Parameter(Mandatory)][string]$Pack,
    [string]$Env = '',
    [string]$AuditScript = '',
    [string]$Account = '',
    [int]$WindowMs = 120000,
    [switch]$RequestQr,
    [string]$Call = '',
    [switch]$LogoutTest,
    [switch]$ConfirmDesignatedTestInstance
)
# One bounded research login-listener probe on a fresh pre-login QQ main root.
# It never sends messages or calls login initConfig/connect/getQRCodePicture
# unless -RequestQr is explicitly supplied. -Call additionally invokes one
# explicitly gated native login/session/MSF control (or comma sequence of up
# to three) after the refresh for disposable field experiments. Only a
# bounded shape report is written under ignored local-evidence; raw
# QR/identity/device values are not written.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (-not $ConfirmDesignatedTestInstance) {
    throw 'Pass -ConfirmDesignatedTestInstance after verifying the fresh designated QQ process.'
}
if ($WindowMs -lt 1000 -or $WindowMs -gt 180000) {
    throw 'WindowMs must be between 1000 and 180000.'
}
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
$evidenceRoot = (Resolve-Path -LiteralPath (Join-Path $repo 'local-evidence')).Path
$exe = (Resolve-Path -LiteralPath $CaligoExe).Path
$bridgePath = (Resolve-Path -LiteralPath $Bridge).Path
$manifestPath = (Resolve-Path -LiteralPath $Manifest).Path
if (-not [IO.Path]::IsPathRooted($Pack)) { $Pack = Join-Path $repo $Pack }
$packPath = [IO.Path]::GetFullPath($Pack)
$evidencePrefix = $evidenceRoot.TrimEnd('\', '/') + [IO.Path]::DirectorySeparatorChar
if (-not $packPath.StartsWith($evidencePrefix, [StringComparison]::OrdinalIgnoreCase)) {
    throw 'Pack must be under the ignored local-evidence directory.'
}
if (Test-Path -LiteralPath $packPath) {
    throw 'Pack already exists; use a new pack for every fresh QQ generation.'
}
if ($Env -and $Env -notmatch '^(0x)?[0-9a-fA-F]+$') {
    throw 'Env must be empty or the hexadecimal environment candidate address from envscan.'
}
if ($Call -and $Call -notin @('connect','cancel','abort-polling','msf-status','destroy','session-offline-sync-true','session-offline-sync-false','session-offline','session-online','session-offline-sync-true-connect','session-offline-sync-false-connect','session-offline-connect','session-offline-online','destroy-connect','cancel-connect','msf-offline','msf-online','msf-offline-connect','msf-offline-online','quick-login','password-login-empty','init-config-empty','session-online-offline','session-online-offline-sync-true','session-online-offline-sync-false','session-online-msf-offline','session-online-msf-offline-online')) {
    throw 'Call must be connect, cancel, abort-polling, msf-status, destroy, session-offline-sync-true, session-offline-sync-false, session-offline, session-online, session-offline-sync-true-connect, session-offline-sync-false-connect, session-offline-connect, session-offline-online, destroy-connect, cancel-connect, msf-offline, msf-online, msf-offline-connect, msf-offline-online, quick-login, password-login-empty, init-config-empty, session-online-offline, session-online-offline-sync-true, session-online-offline-sync-false, session-online-msf-offline or session-online-msf-offline-online.'
}
if ($Call -and -not $RequestQr) {
    throw 'Call requires -RequestQr for a disposable QR experiment.'
}
if ($Account -and $Account -notmatch '^[1-9][0-9]{0,19}$') {
    throw 'Account must be empty or a positive decimal UIN.'
}

function File-Sha256([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

$process = Get-Process -Id $TargetPid -ErrorAction Stop
if ($process.ProcessName -ne 'QQ') { throw 'Target PID is not a QQ process.' }
if (-not $process.Responding) { throw 'Target QQ process is not responding.' }
$procInfo = Get-CimInstance Win32_Process -Filter "ProcessId = $TargetPid" -ErrorAction Stop
if ($procInfo.Name -ne 'QQ.exe') { throw 'Target PID is not QQ.exe.' }
if ([string]$procInfo.CommandLine -match '--type=|--from-multiple-login') {
    throw 'Target is not the designated QQ main root.'
}
$created = [string]$process.StartTime.ToFileTimeUtc()
if ($created -ne $ExpectedCreatedFiletime) {
    throw "Process creation time mismatch: expected $ExpectedCreatedFiletime, observed $created"
}

$mods = @($process.Modules | ForEach-Object {
    [pscustomobject]@{ name = $_.ModuleName; path = $_.FileName; size = $_.ModuleMemorySize }
})
if (@($mods | Where-Object name -like '*caligo*bridge*').Count -gt 0) {
    throw 'Caligo bridge is already mapped; use a fresh QQ generation.'
}
foreach ($required in @('QQNT.dll', 'major.node', 'wrapper.node')) {
    if (@($mods | Where-Object name -eq $required).Count -ne 1) {
        throw "Target is not the expected QQ main root: $required missing/ambiguous."
    }
}

$manifestJson = [IO.File]::ReadAllText($manifestPath, [Text.Encoding]::UTF8) | ConvertFrom-Json
$verifiedModules = @()
foreach ($name in @('QQNT.dll', 'major.node', 'wrapper.node')) {
    $loaded = @($mods | Where-Object name -eq $name)
    $pin = @($manifestJson.modules | Where-Object { [IO.Path]::GetFileName([string]$_.path) -eq $name })
    if ($loaded.Count -ne 1 -or $pin.Count -ne 1) { throw "Loaded module count mismatch $name" }
    $hash = File-Sha256 $loaded[0].path
    if ($hash -ne ([string]$pin[0].sha256).ToLowerInvariant()) {
        throw "Loaded module hash mismatch $name"
    }
    $verifiedModules += [ordered]@{ name = $name; path = $loaded[0].path; sha256 = $hash }
}

if (-not $AuditScript) {
    $AuditScript = Join-Path $repo 'local-evidence/n4-r2-callback-20261108/audit-g3-target-modules.ps1'
}
$auditPath = (Resolve-Path -LiteralPath $AuditScript).Path

& $exe cli verify-manifest $manifestPath
if ($LASTEXITCODE -ne 0) { throw 'Manifest verification failed; no probe was attached.' }

New-Item -ItemType Directory -Path $packPath | Out-Null
$auditOut = Join-Path $packPath 'audit.private.json'
$auditLog = Join-Path $packPath 'audit.log'
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File $auditPath -ProcessId $TargetPid -ManifestPath $manifestPath -ReportPath $auditOut *> $auditLog
if ($LASTEXITCODE -ne 0) { throw "Backend audit exited $LASTEXITCODE" }
$auditResult = [IO.File]::ReadAllText($auditOut, [Text.Encoding]::UTF8) | ConvertFrom-Json
if ($auditResult.decision -ne 'PASS_KNOWN_BACKEND_AND_TEMP_MODULE_GATE') {
    throw "Backend audit rejected: $($auditResult.decision)"
}

$envScanPath = ''
if (-not $Env) {
    $envScanPath = Join-Path $packPath 'envscan.private.json'
    $envScanLog = Join-Path $packPath 'envscan.log'
    & $exe cli envscan --pid $TargetPid --vtable 0xA804990 --context 0 --out $envScanPath *> $envScanLog
    if ($LASTEXITCODE -ne 0) { throw 'Read-only Environment scan failed.' }
    $scan = [IO.File]::ReadAllText($envScanPath, [Text.Encoding]::UTF8) | ConvertFrom-Json
    if ($scan.pid -ne $TargetPid -or @($scan.hits).Count -ne 1 -or $scan.regions_read_failed -ne 0) {
        throw 'Environment scan was not unique and clean.'
    }
    $Env = ('0x{0:x}' -f [UInt64]$scan.hits[0].candidate_env)
}
if ($Env -notmatch '^(0x)?[0-9a-fA-F]+$') {
    throw 'Env must be the hexadecimal environment candidate address from envscan.'
}

$sourceHead = ''
try { $sourceHead = (& git -C $repo rev-parse HEAD 2>$null).Trim() } catch {}

$resultPath = Join-Path $packPath 'login-probe-result.private.json'
$reportPath = Join-Path $packPath 'owner-report.jsonl'
$metadataPath = Join-Path $packPath 'metadata.private.json'
$metadata = [ordered]@{
    schema = 1
    captured_unix_ms = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
    source_head = $sourceHead
    pid = $TargetPid
    process_created_filetime = $created
    process_created_utc = $process.StartTime.ToUniversalTime().ToString('o')
    account_arg_supplied = [bool]$Account
    request_qr = [bool]$RequestQr
    window_ms = $WindowMs
    control_call = $Call
    logout_test = [bool]$LogoutTest
    env = $Env
    envscan = $envScanPath
    modules = $verifiedModules
    audit_decision = $auditResult.decision
    audit_sha256 = File-Sha256 $auditPath
    caligo_exe = $exe
    caligo_exe_sha256 = File-Sha256 $exe
    bridge = $bridgePath
    bridge_sha256 = File-Sha256 $bridgePath
    manifest = $manifestPath
    manifest_sha256 = File-Sha256 $manifestPath
    result_path = $resultPath
    report_path = $reportPath
    output_scope = 'bounded listener/surface shapes; raw QR and identity are not written'
}

$arguments = @(
    'cli', 'qq-entry',
    '--pid', [string]$TargetPid,
    '--bridge', $bridgePath,
    '--manifest', $manifestPath,
    '--report', $reportPath,
    '--env', $Env,
    '--wait-s', '10',
    '--confirm-designated-test-instance',
    '--login-probe',
    '--uid-map-result', $resultPath,
    '--uid-map-timeout-ms', [string]$WindowMs
)
if ($Account) { $arguments += @('--login-probe-account', $Account) }
if ($RequestQr) { $arguments += '--login-probe-request-qr' }
if ($Call) { $arguments += @('--login-probe-call', $Call) }
if ($LogoutTest) { $arguments += '--login-probe-logout-test' }
Write-Host 'Fresh pre-login QQ is expected; prepare to scan the official QQ login QR if shown.'
if ($RequestQr) {
    Write-Host 'Explicit experimental refresh: one getQRCodePicture call may be made if no QR callback is observed.'
}
& $exe @arguments
$probeExit = $LASTEXITCODE
$metadata['probe_exit'] = $probeExit
if (Test-Path -LiteralPath $resultPath) {
    $result = [IO.File]::ReadAllText($resultPath, [Text.Encoding]::UTF8) | ConvertFrom-Json
    $metadata['result'] = [ordered]@{
        sha256 = File-Sha256 $resultPath
        status = $result.status
        listener_start = $result.listener_start
        phase = $result.state.phase
        qr_seen = $result.state.qr_seen
        event_count = @($result.events).Count
        stop_ok = $result.stop.ok
    }
}
[IO.File]::WriteAllText($metadataPath, ($metadata | ConvertTo-Json -Depth 8), (New-Object System.Text.UTF8Encoding($false)))
if ($probeExit -ne 0) { exit $probeExit }
Write-Host "Login probe report kept locally at $resultPath"

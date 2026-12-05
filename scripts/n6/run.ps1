[CmdletBinding()]
param(
    [string]$Repo = '',
    [string]$Pack = '',
    [double]$Hours = 0.1,
    [int]$SampleSeconds = 10
)

# N6a (@/reply) read-only field probe runner.
#
# Reuses the tested N5 resident harness for daemon start, one admitted attach,
# probes and a controlled stop. It never sends a Caligo message. After the
# window it summarizes only the bounded receive_segment_shape report lines.

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if (-not $Repo) { $Repo = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path }
$Repo = (Resolve-Path -LiteralPath $Repo).Path
if (-not $Pack) { throw 'Pack is required; pass the same -Pack used for scripts/n6/preflight.ps1' }
if (-not [IO.Path]::IsPathRooted($Pack)) { $Pack = Join-Path $Repo $Pack }
$Pack = (Resolve-Path -LiteralPath $Pack).Path

$statePath = Join-Path $Pack 'state.private.json'
$authPath = Join-Path $Pack 'authorization.private.json'
if (-not (Test-Path -LiteralPath $statePath)) { throw 'Run scripts/n6/preflight.ps1 first; state.private.json is missing' }
if (-not (Test-Path -LiteralPath $authPath)) {
    throw ('authorization.private.json is missing; review and copy {0}' -f (Join-Path $Pack 'authorization.template.json'))
}

$state = [IO.File]::ReadAllText($statePath, [Text.Encoding]::UTF8) | ConvertFrom-Json
$auth = [IO.File]::ReadAllText($authPath, [Text.Encoding]::UTF8) | ConvertFrom-Json
if ($auth.authorized -ne $true) { throw 'authorization.private.json authorized must be true' }
if ([UInt32]$auth.pid -ne [UInt32]$state.pid) { throw 'Authorization PID does not match state' }
if ([string]$auth.created_utc -ne [string]$state.created) { throw 'Authorization creation-time does not match state' }
if ([UInt64]$auth.account -ne [UInt64]$state.account) { throw 'Authorization account does not match state' }
if ([int]$auth.sends_by_caligo -ne 0) { throw 'Authorization must keep Caligo sends at zero' }

$p = Get-Process -Id ([UInt32]$state.pid) -ErrorAction Stop
if (-not $p.Responding) { throw 'Designated QQ root is not responding' }
$mapped = @($p.Modules | Where-Object ModuleName -like '*caligo*bridge*')
if ($mapped.Count -gt 0) {
    throw ('Bridge is already mapped on PID {0}: {1}' -f $p.Id, (($mapped | ForEach-Object ModuleName) -join ','))
}

Write-Output '=== N6a read-only shape probe ==='
Write-Output 'Caligo will not send any message.'
Write-Output 'After the daemon reports READY, send exactly one @ message to the bot and one reply to a bot message.'
Write-Output 'The probe stops automatically; the bridge is retained and must not be reattached.'
Write-Output ('window={0}h sample={1}s pack={2}' -f $Hours, $SampleSeconds, $Pack)

$soak = Join-Path $Repo 'scripts/n5/n5_soak.py'
$soakArgs = @($soak, '--state', $statePath, '--pack', $Pack, '--hours', [string]$Hours,
    '--sample-seconds', [string]$SampleSeconds, '--restart-at-min')
& python @soakArgs
$soakExit = $LASTEXITCODE
Write-Output ('soak_exit={0}' -f $soakExit)

$summary = Join-Path $Repo 'scripts/n6/summarize.py'
& python $summary --pack $Pack
$summaryExit = $LASTEXITCODE
if ($summaryExit -ne 0) { exit $summaryExit }
if ($soakExit -ne 0) { Write-Warning ('Resident harness reported exit {0}; inspect soak-summary.json before using the probe result' -f $soakExit) }
exit 0

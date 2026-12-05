[CmdletBinding()]
param(
    [string]$Repo = '',
    [string]$Pack = 'local-evidence/feat008-n6a-shape-20261129',
    [string]$TargetDir = 'target-harness',
    [UInt32]$TargetPid = 0,
    [string]$ExpectedCreated = '',
    [UInt64]$Account = 0,
    [double]$Hours = 0.1,
    [int]$SampleSeconds = 10
)

# N6a (@/reply) read-only shape-probe admission.
#
# This is not a capability acceptance. It admits one fresh QQ main root for a
# bounded receive-only probe: Caligo sends nothing; the operator sends one @
# message and one reply to the bot. The bridge reports fixed shape labels
# (element type, atType, reply-field kinds) so the next implementation step does
# not guess native element shapes. It reuses the tested N5 admission gates.

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if (-not $Repo) { $Repo = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path }
$Repo = (Resolve-Path -LiteralPath $Repo).Path
if (-not $Pack) { throw 'Pack path is required' }
if (-not [IO.Path]::IsPathRooted($Pack)) { $Pack = Join-Path $Repo $Pack }
$Pack = [IO.Path]::GetFullPath($Pack)
New-Item -ItemType Directory -Force -Path $Pack | Out-Null
$Pack = (Resolve-Path -LiteralPath $Pack).Path

if ($Hours -le 0 -or $Hours -gt 1) { throw '-Hours must be in (0, 1] for the bounded probe' }
if ($SampleSeconds -lt 1 -or $SampleSeconds -gt 60) { throw '-SampleSeconds must be 1..60' }

$n5 = Join-Path $Repo 'scripts/n5/preflight.ps1'
if (-not (Test-Path -LiteralPath $n5)) { throw 'N5 preflight gate is missing' }

try {
    & $n5 -Repo $Repo -Pack $Pack -TargetDir $TargetDir -TargetPid $TargetPid -ExpectedCreated $ExpectedCreated `
        -Account $Account -DurationHours $Hours -SampleSeconds $SampleSeconds -RestartAtMinutes @()
} catch {
    Write-Host ("N6a preflight rejected: " + $_.Exception.Message)
    exit 2
}

$statePath = Join-Path $Pack 'state.private.json'
if (-not (Test-Path -LiteralPath $statePath)) { throw 'N5 preflight did not write state.private.json' }
$state = [IO.File]::ReadAllText($statePath, [Text.Encoding]::UTF8) | ConvertFrom-Json
if ($state.mode -ne 'field') { throw 'Probe admission requires field mode' }
if ([UInt32]$state.pid -ne $TargetPid) { throw 'State PID mismatch' }
if ([string]$state.created -ne $ExpectedCreated) { throw 'State creation-time mismatch' }

function Save-Json([string]$Path, $Value) {
    [IO.File]::WriteAllText($Path, ($Value | ConvertTo-Json -Depth 12), [Text.UTF8Encoding]::new($false))
}

$probe = [ordered]@{
    schema = 'caligo/n6-shape-probe-plan/1'
    issue = 17
    work_block = 'N6a @/reply'
    created_utc = [DateTime]::UtcNow.ToString('o')
    pid = $state.pid
    created = $state.created
    account = $state.account
    build = $state.build
    scope = 'One admitted attach; zero Caligo message sends. The operator sends exactly one @ mention to the bot and one reply to a bot message while the probe runs. Only bounded segment-shape labels are collected; no raw content, UID, message id or path is written.'
    expected_operator_messages = @(
        'one group or private message that @-mentions the bot',
        'one reply that quotes a message previously sent by the bot'
    )
    duration_hours = $Hours
    sample_seconds = $SampleSeconds
    restart_at_minutes = @()
    sends_by_caligo = 0
    report_stage = 'receive_segment_shape'
    refusals = @(
        'missing/mismatched authorization.private.json -> run.ps1 refuses before daemon start',
        'no bridge or a second attach on the same generation -> attach.ps1 refuses',
        'no @ and reply observed -> summary is incomplete, not a capability failure or success',
        'bridge is retained after stop; never hot-unloaded or reattached'
    )
}
Save-Json (Join-Path $Pack 'probe-plan.json') $probe

$authorization = [ordered]@{
    authorized = $false
    pid = $state.pid
    created_utc = $state.created
    account = $state.account
    scope = 'One admitted attach; zero Caligo sends; operator sends one @ mention and one reply during the probe window; bounded receive shape labels only; bridge retained at the end (no hot unload).'
    operator_messages = 2
    sends_by_caligo = 0
    note = 'Copy this file to authorization.private.json and set authorized=true only after reviewing the designated QQ root and the probe scope. The probe never sends a message.'
}
Save-Json (Join-Path $Pack 'authorization.template.json') $authorization

$previous = [ordered]@{
    schema = 'caligo/n6a-preparation/1'
    issue = 17
    scope = $probe.scope
    build = $state.build
    manifest_sha256 = $state.manifest_sha256
    pid = $state.pid
    created = $state.created
    duration_hours = $Hours
    sample_seconds = $SampleSeconds
    expected = [ordered]@{
        attach = 'one admitted attach; no second bridge'
        receive = 'operator sends one @ and one reply after READY; Caligo sends zero messages'
        report = 'entry.private.jsonl contains receive_segment_shape lines with fixed labels only'
        stop = 'control Stop ends daemon; default bridge remains mapped; QQ remains responsive'
    }
}
Save-Json (Join-Path $Pack 'preparation-unbound.json') $previous

# Re-seal after the N6-specific plan/template rewrite so the pack manifest does
# not silently retain the N5 wrapper hashes.
$files = @(Get-ChildItem -LiteralPath $Pack -File | Where-Object {
    $_.Name -notlike '*.private.*' -and $_.Name -notin @('onebot.token')
} | Sort-Object Name)
$manifestEntries = @(foreach ($file in $files) {
    [ordered]@{ name = $file.Name; sha256 = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant() }
})
$seal = [ordered]@{
    schema = 'caligo/n6a-pack/1'
    prepared_utc = [DateTime]::UtcNow.ToString('o')
    source_head = $state.source_head
    files = $manifestEntries
}
Save-Json (Join-Path $Pack 'pack-manifest.json') $seal

Write-Output ('PASS N6a probe admission pid={0}; pack={1}' -f $state.pid, $Pack)
Write-Output ('next: review {0}, copy to authorization.private.json, set authorized=true, then run scripts/n6/run.ps1' -f (Join-Path $Pack 'authorization.template.json'))

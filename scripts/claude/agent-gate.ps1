# PreToolUse hook on the Agent tool (docs/parallel-agents.md): refuses to start a new agent
#  - when the weekly usage is at or above 70 % (the run ends: finish, merge, report, stop),
#  - when the 5-hour window is at or above 90 % (wait for its reset, then go on).
# The numbers come from .claude/usage.json, written by scripts/claude/statusline.ps1.
$ErrorActionPreference = 'SilentlyContinue'
$WeeklyStop = 70
$WindowWait = 90

$null = [Console]::In.ReadToEnd()
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$file = Join-Path $root '.claude/usage.json'
if (-not (Test-Path $file)) { exit 0 }
$u = Get-Content $file -Raw | ConvertFrom-Json
$now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()

function Write-Deny([string]$reason) {
    @{ hookSpecificOutput = @{
            hookEventName            = 'PreToolUse'
            permissionDecision       = 'deny'
            permissionDecisionReason = $reason
        }
    } | ConvertTo-Json -Depth 4 -Compress
    exit 0
}
function Format-Time($unix) { [DateTimeOffset]::FromUnixTimeSeconds([long]$unix).ToLocalTime().ToString('yyyy-MM-dd HH:mm') }

if ($u.seven_day -ne $null -and $u.seven_day -ge $WeeklyStop -and ($u.seven_day_resets_at -eq $null -or $u.seven_day_resets_at -gt $now)) {
    Write-Deny "Weekly usage is $($u.seven_day)% (limit for new agents: $WeeklyStop%, resets $(Format-Time $u.seven_day_resets_at)). Do not start new agents: let the running ones finish, merge and verify their work, write the report and stop (docs/parallel-agents.md)."
}
if ($u.five_hour -ne $null -and $u.five_hour -ge $WindowWait -and ($u.five_hour_resets_at -eq $null -or $u.five_hour_resets_at -gt $now)) {
    Write-Deny "The 5-hour window is at $($u.five_hour)% (limit for new agents: $WindowWait%). Wait for its reset at $(Format-Time $u.five_hour_resets_at) (ScheduleWakeup until then), then go on with the next agent (docs/parallel-agents.md)."
}
exit 0

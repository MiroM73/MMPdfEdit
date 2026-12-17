# Claude Code status line for this project (docs/parallel-agents.md).
# Reads the session JSON Claude Code passes on stdin, keeps the rate-limit usage in
# .claude/usage.json (read by scripts/claude/agent-gate.ps1) and prints one status line.
$ErrorActionPreference = 'SilentlyContinue'
$raw = [Console]::In.ReadToEnd()
$in = $raw | ConvertFrom-Json
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$limits = $in.rate_limits
if ($limits) {
    $usage = [ordered]@{
        five_hour          = $limits.five_hour.used_percentage
        five_hour_resets_at = $limits.five_hour.resets_at
        seven_day          = $limits.seven_day.used_percentage
        seven_day_resets_at = $limits.seven_day.resets_at
        updated_at         = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    }
    $usage | ConvertTo-Json | Set-Content -Path (Join-Path $root '.claude/usage.json') -Encoding utf8NoBOM
}
$parts = @($in.model.display_name)
if ($in.context_window.used_percentage -ne $null) { $parts += "ctx $($in.context_window.used_percentage)%" }
if ($limits) { $parts += "5h $($limits.five_hour.used_percentage)%"; $parts += "week $($limits.seven_day.used_percentage)%" }
$parts -join ' · '

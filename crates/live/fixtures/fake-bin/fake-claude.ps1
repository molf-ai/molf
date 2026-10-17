# The Windows half of the stand-in `claude` (see `claude` beside it for the
# whole story): the same turn, the same gates, the hooks run the way Claude
# Code runs them on Windows — exec form, `command` with `args`, no shell —
# with the event's JSON on stdin.
#
#   FAKE_AGENT_VERSION   what `--version` prints (the adapter reads it, DM15)
#   FAKE_AGENT_GATE      the directory the gate files appear in

# The title carries a glyph; the console's code page would turn it into `?`.
# Without a byte order mark: `[Text.Encoding]::UTF8` writes one in front of
# what is piped to a hook, and the JSON after it no longer parses — the
# prompt never named the session (seen on the stand). Claude Code sends none.
$utf8 = New-Object System.Text.UTF8Encoding $false
[Console]::OutputEncoding = $utf8
$OutputEncoding = $utf8

$settings = $null
for ($i = 0; $i -lt $args.Count; $i++) {
    switch -Regex ($args[$i]) {
        '^(--version|-v)$' {
            $version = if ($env:FAKE_AGENT_VERSION) { $env:FAKE_AGENT_VERSION } else { '2.1.278' }
            Write-Output "$version (Claude Code)"
            exit 0
        }
        '^--settings$' { $settings = $args[$i + 1]; $i++ }
        '^--settings=' { $settings = $args[$i].Substring(11) }
    }
}
if (-not $settings) { Write-Output 'fake claude: no --settings, so no hooks'; exit 0 }
if (-not $env:FAKE_AGENT_GATE) { Write-Output 'fake claude: FAKE_AGENT_GATE is not set'; exit 1 }

$config = Get-Content -Raw -LiteralPath $settings | ConvertFrom-Json

# Every command registered for the event, fed the JSON on stdin.
function Hook($name, $json) {
    $groups = $config.hooks.$name
    foreach ($group in @($groups)) {
        foreach ($hook in @($group.hooks)) {
            if (-not $hook) { continue }
            $hookArgs = @($hook.args)
            $json | & $hook.command @hookArgs
        }
    }
}

# Waits until the test opens beat N.
function Gate($n) {
    while (-not (Test-Path -LiteralPath (Join-Path $env:FAKE_AGENT_GATE $n))) { Start-Sleep -Milliseconds 50 }
}

# The terminal title, the way Claude Code sets it (D106).
function Title($text) {
    [Console]::Write("$([char]27)]0;$text$([char]7)")
}

Write-Output "fake claude, hooks from $settings"
Title ([char]0x2733 + ' Claude Code')
Hook 'SessionStart' '{"session_id":"fake","source":"startup"}'
Hook 'UserPromptSubmit' '{"session_id":"fake","prompt":"fix the tests"}'
Write-Output 'thinking...'
Gate 1
Hook 'Notification' '{"session_id":"fake","notification_type":"permission_prompt","message":"Allow Bash(cargo test)?"}'
Write-Output 'waiting for permission...'
Gate 2
Hook 'PostToolUse' '{"session_id":"fake","tool_name":"Bash"}'
Hook 'Stop' '{"session_id":"fake"}'
Write-Output 'turn done'
Gate 3
Title ([char]0x25D0 + ' Flaky tests in session.rs')
Write-Output 'named'
Gate 4
Hook 'SessionEnd' '{"session_id":"fake","reason":"exit"}'
Write-Output 'bye'

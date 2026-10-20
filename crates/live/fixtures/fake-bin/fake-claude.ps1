# The Windows half of the stand-in `claude` (see `claude` beside it for the
# whole story): the same turn, the same gates, reported through OSC 7501.
# Unlike the Unix half it does not ask first — reading the answer back raw
# through the console is a test of PowerShell, not of molf — and reports
# unasked, as Codex does; the query is covered by molf-session's tests.
#
#   FAKE_AGENT_GATE      the directory the gate files appear in

$utf8 = New-Object System.Text.UTF8Encoding $false
[Console]::OutputEncoding = $utf8
$OutputEncoding = $utf8

if (-not $env:FAKE_AGENT_GATE) { Write-Output 'fake claude: FAKE_AGENT_GATE is not set'; exit 1 }

$esc = [char]27
$bel = [char]7

# One report of the root record.
function Report($state, $extra = '') {
    [Console]::Write("$esc]7501;state=${state}:app=claude-code${extra}$bel")
}

# Waits until the test opens beat N.
function Gate($n) {
    while (-not (Test-Path -LiteralPath (Join-Path $env:FAKE_AGENT_GATE $n))) { Start-Sleep -Milliseconds 50 }
}

# The terminal title; with the protocol Claude Code drops its glyph (D297).
function Title($text) {
    [Console]::Write("$esc]0;$text$bel")
}

Write-Output 'fake claude, reporting'
Title 'Claude Code'
Report 'idle'
Report 'working'
Write-Output 'thinking...'
Gate 1
# "Allow Bash(cargo test)?" in base64.
Report 'blocked' ':kind=permission:msg=QWxsb3cgQmFzaChjYXJnbyB0ZXN0KT8='
Write-Output 'waiting for permission...'
Gate 2
Report 'working'
Report 'done'
Write-Output 'turn done'
Gate 3
Title 'Flaky tests in session.rs'
Write-Output 'named'
Gate 4
[Console]::Write("$esc]7501;state=clear$bel")
Write-Output 'bye'

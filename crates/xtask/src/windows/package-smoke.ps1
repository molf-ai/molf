# The zip as a person gets it (plan/windows.md, slice 10): unpacked into a
# folder of their own, `molf` typed in cmd, which PATHEXT makes molf.com;
# the daemon, the shim and molf's ConPTY found beside the programs, with no
# MOLF_CONPTY to help. Run in the desktop session by `windows-package`.
param([Parameter(Mandatory = $true)][string]$Zip)
$ErrorActionPreference = 'Stop'
Remove-Item Env:MOLF_CONPTY -ErrorAction SilentlyContinue

$dest = Join-Path $env:LOCALAPPDATA "Programs\molf-smoke-$PID"
Expand-Archive -Path $Zip -DestinationPath $dest
$dir = Join-Path $dest 'molf'
$root = Join-Path $env:TEMP "molf-package-$PID"
$dirs = "--config-dir `"$root\config`" --state-dir `"$root\state`" --runtime-dir `"$root\run`""
New-Item -ItemType Directory -Force "$root\config" | Out-Null
'{ "tray": true }' | Set-Content -Encoding ascii "$root\config\daemon.json"

function Molf([string]$words) {
    $out = & cmd.exe /d /c "cd /d `"$dir`" && molf $dirs $words 2>&1"
    [pscustomobject]@{ Code = $LASTEXITCODE; Text = ($out -join "`n") }
}

$status = Molf '--status'
if ($status.Code -ne 1 -or $status.Text -notmatch 'not running') { throw "before the start: $($status.Code) $($status.Text)" }

# Git Bash looks for `.exe` only: `molf` there is molf.exe itself, which
# speaks on the console it was started from (WIN2).
$bash = Join-Path $env:ProgramFiles 'Git\bin\bash.exe'
if (Test-Path $bash) {
    $unix = $dir -replace '\\', '/'
    $said = & $bash -lc "cd '$unix' && ./molf --config-dir '$root/config' --state-dir '$root/state' --runtime-dir '$root/run' --status" 2>&1
    if ($LASTEXITCODE -ne 1 -or ($said -join ' ') -notmatch 'not running') { throw "from Git Bash: $LASTEXITCODE $said" }
    "Git Bash: $($said -join ' ')"
}

$window = Start-Process -PassThru (Join-Path $dir 'molf.exe') -ArgumentList "$dirs"
$deadline = (Get-Date).AddSeconds(60)
do {
    Start-Sleep -Milliseconds 500
    $status = Molf '--status'
} until ($status.Code -eq 0 -or (Get-Date) -gt $deadline)
if ($status.Code -ne 0) { throw "the window started no daemon: $($status.Text)" }
"status: $($status.Text)"

$log = Get-Content -Raw "$root\state\daemon.log"
if ($log -notmatch "ConPTY: molf's own") { throw "not molf's ConPTY:`n$log" }
if ($log -notmatch 'tray: icon added') { Start-Sleep 3; $log = Get-Content -Raw "$root\state\daemon.log" }
if ($log -notmatch 'tray: icon added') { throw "no tray icon:`n$log" }
"daemon: molf's own ConPTY, the tray's icon"

$stop = Molf '--stop'
if ($stop.Code -ne 0) { throw "--stop: $($stop.Code) $($stop.Text)" }
"stop: $($stop.Text)"
if (-not $window.WaitForExit(15000)) { throw 'the window outlived its daemon' }
Remove-Item -Recurse -Force $dest, $root -ErrorAction SilentlyContinue
'package smoke: ok'

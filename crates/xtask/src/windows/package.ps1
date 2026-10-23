# The zip a person unpacks (spec/windows.md, slice 10), from the release
# build in this tree: the window and its console twin, the daemon and the
# holder of its sessions, molf's own ConPTY, the notification icon, a word on
# the first start. Run by
# `cargo xtask windows-package` in the stand.
param([Parameter(Mandatory = $true)][string]$Out)
$ErrorActionPreference = 'Stop'

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
$release = Join-Path $target 'release'
$work = Join-Path $env:TEMP 'molf-package'
$stage = Join-Path $work 'molf'
if (Test-Path $work) { Remove-Item -Recurse -Force $work }
New-Item -ItemType Directory -Force $stage | Out-Null

Copy-Item (Join-Path $release 'molf.exe') $stage
# A console program by its header; `.com` only makes PATHEXT find it first.
Copy-Item (Join-Path $release 'molf-com.exe') (Join-Path $stage 'molf.com')
Copy-Item (Join-Path $release 'molf-server.exe') $stage
# The holder of each session (WIN9a): the daemon runs it from a copy of its own.
Copy-Item (Join-Path $release 'molf-hold.exe') $stage
Copy-Item 'vendor\conpty\conpty.dll', 'vendor\conpty\OpenConsole.exe' $stage
Copy-Item 'assets\icon\molf.png' $stage
Copy-Item 'assets\windows\README.txt' $stage

if (Test-Path $Out) { Remove-Item -Force $Out }
# Windows' own bsdtar, not Compress-Archive: PowerShell 5.1's writes the
# names with backslashes, which the zip format does not have.
& tar.exe -a -c -f $Out -C $work molf
if ($LASTEXITCODE -ne 0) { throw "tar could not pack $Out" }
Remove-Item -Recurse -Force $work
Write-Output "packed $Out"

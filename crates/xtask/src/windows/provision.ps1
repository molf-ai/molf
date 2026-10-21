# What the stand's image carries besides Windows (`cargo xtask
# windows-image`, after setup.ps1 opened ssh). Runs over ssh as molf, an
# administrator; the installers are already in C:\stand\downloads, checked
# against their pins on the host.
$ErrorActionPreference = 'Stop'
$dl = 'C:\stand\downloads'

function Invoke-Installer($file, [string[]]$arguments, [int[]]$ok = @(0)) {
    Write-Host "==> $file"
    $process = Start-Process $file -ArgumentList $arguments -Wait -PassThru -NoNewWindow
    if ($process.ExitCode -notin $ok) { throw "$file exited with $($process.ExitCode)" }
}

# Every step looks first whether it is done: a run that failed half-way is
# run again from the top.

# Git for Windows: Git Bash is one of the shells molf integrates, and its
# `bash`, `patch` and `tar` are what a person on Windows has.
if (-not (Test-Path 'C:\Program Files\Git\cmd\git.exe')) {
    Invoke-Installer "$dl\Git-64-bit.exe" @('/VERYSILENT', '/NORESTART', '/NOCANCEL', '/SP-', '/SUPPRESSMSGBOXES')
}

# PowerShell 7: the default shell molf looks for first.
if (-not (Test-Path 'C:\Program Files\PowerShell\7\pwsh.exe')) {
    Invoke-Installer msiexec.exe @('/i', "$dl\PowerShell-win-x64.msi", '/qn', '/norestart', 'ADD_PATH=1', 'USE_MU=0', 'ENABLE_MU=0', 'ADD_EXPLORER_CONTEXT_MENU_OPENPOWERSHELL=0')
}

# Zig at Ghostty's version builds libghostty-vt, as on the other systems.
if (-not (Test-Path C:\tools\zig\zig.exe)) {
    New-Item -ItemType Directory -Force C:\tools | Out-Null
    tar -xf "$dl\zig.zip" -C C:\tools
    if ($LASTEXITCODE -ne 0) { throw 'zig: tar failed' }
    Remove-Item -Recurse -Force C:\tools\zig -ErrorAction SilentlyContinue
    Get-ChildItem C:\tools -Directory -Filter 'zig-*' | Select-Object -First 1 | Rename-Item -NewName zig
}

# The MSVC linker and the Windows SDK — the SDK carries fxc.exe, with which
# GPUI's release build compiles its shaders. 3010 is "done, restart wanted".
# The bootstrapper may return while its installer still works: the
# installer's processes are waited for, and the result is asked of vswhere.
$vswhere = 'C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe'
function Test-Msvc {
    if (-not (Test-Path $vswhere)) { return $false }
    $found = & $vswhere -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    return [bool]$found
}
if (-not (Test-Msvc)) {
    Invoke-Installer "$dl\vs_BuildTools.exe" @(
        '--quiet', '--wait', '--norestart', '--nocache',
        '--add', 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64',
        '--add', 'Microsoft.VisualStudio.Component.Windows11SDK.26100'
    ) @(0, 3010)
}
while (Get-Process -Name setup, vs_installer, vs_installershell, vs_BuildTools, vs_setup_bootstrapper -ErrorAction SilentlyContinue) {
    Start-Sleep -Seconds 5
}
if (-not (Test-Msvc)) { throw 'the MSVC tools are not installed' }
if (-not (Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\fxc.exe' -ErrorAction SilentlyContinue)) {
    throw 'the Windows SDK has no fxc.exe'
}

# rustup without a toolchain: rust-toolchain.toml names it, and the first
# build puts it on the cache disk (RUSTUP_HOME in env.cmd).
if (-not (Test-Path "$env:USERPROFILE\.cargo\bin\rustup.exe")) {
    Invoke-Installer "$dl\rustup-init.exe" @('-y', '--default-toolchain', 'none', '--profile', 'minimal')
}

# Defender stays on — the programs must be checked the way a person's are — and
# only the build output and cargo's own directories are excluded.
Add-MpPreference -ExclusionPath 'M:\target', 'M:\cargo', 'M:\rustup'

# The evaluation activates online; without it the clock of its 90 days
# shows a watermark and, later, restarts.
cscript //nologo C:\Windows\System32\slmgr.vbs /ato

Set-Content C:\stand\provision-done.txt (Get-Date -Format o)
Write-Host '==> provisioned'

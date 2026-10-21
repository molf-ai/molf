# Runs a job in molf's desktop session (spec/windows.md, slice 1). Anything
# started from ssh lives in Session 0 and sees no desktop; a scheduled task
# with an Interactive logon runs in the session of the logged-on molf, as Qt's
# minicoin does it (run_helper.ps1). The job is a directory with job.cmd in
# it; job.cmd writes exit.txt when it is done, and `cargo xtask` waits for
# that file rather than for the task's state.
param([Parameter(Mandatory)][string]$Job, [switch]$Remove)
$ErrorActionPreference = 'Stop'
$name = 'molf-' + (Split-Path $Job -Leaf)
if ($Remove) {
    Unregister-ScheduledTask -TaskName $name -Confirm:$false -ErrorAction SilentlyContinue
    exit 0
}
# `conhost --headless`: no console window over the windows under test, and
# none in Windows Terminal either, which would otherwise host the console.
$action = New-ScheduledTaskAction -Execute 'C:\Windows\System32\conhost.exe' -Argument "--headless cmd.exe /d /c `"$Job\job.cmd`""
$principal = New-ScheduledTaskPrincipal -UserId 'molf' -LogonType Interactive -RunLevel Limited
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Hours 6) -MultipleInstances Parallel
Register-ScheduledTask -TaskName $name -Action $action -Principal $principal -Settings $settings -Force | Out-Null
Start-ScheduledTask -TaskName $name

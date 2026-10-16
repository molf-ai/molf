# The first logon of the stand (autounattend.xml, FirstLogonCommands): runs
# once, in molf's own desktop session, from the answer CD whose drive is the
# first argument. It makes the session one that stays — logged on, awake,
# unlocked — and opens ssh, through which `cargo xtask windows-image` does
# everything else (provision.ps1).
param([Parameter(Mandatory)][string]$Cd)
$ErrorActionPreference = 'Stop'
Start-Transcript -Path C:\Windows\Temp\molf-setup-transcript.log -Append

function Set-Reg($path, $name, $value, $type = 'DWord') {
    if (-not (Test-Path $path)) { New-Item -Path $path -Force | Out-Null }
    New-ItemProperty -Path $path -Name $name -Value $value -PropertyType $type -Force | Out-Null
}

# Autologon for good: Setup counts LogonCount down; without the counter the
# logon never runs out.
Remove-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon' -Name AutoLogonCount -ErrorAction SilentlyContinue

# Awake and unlocked: the layer-3 tests need molf's desktop, and a locked or
# sleeping session has none.
powercfg /change standby-timeout-ac 0
powercfg /change monitor-timeout-ac 0
powercfg /change hibernate-timeout-ac 0
powercfg /hibernate off
Set-Reg 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Personalization' NoLockScreen 1
Set-Reg 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System' InactivityTimeoutSecs 0
Set-Reg 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System' EnableFirstLogonAnimation 0
Set-Reg 'HKCU:\Control Panel\Desktop' ScreenSaveActive '0' 'String'
Set-Reg 'HKCU:\Control Panel\Desktop' ScreenSaverIsSecure '0' 'String'

# Nothing that pops up over the windows under test or restarts the machine
# mid-run.
Set-Reg 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\CloudContent' DisableWindowsConsumerFeatures 1
Set-Reg 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\CloudContent' DisableSoftLanding 1
Set-Reg 'HKCU:\Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement' ScoobeSystemSettingEnabled 0
Set-Reg 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU' NoAutoUpdate 1
Set-Reg 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU' NoAutoRebootWithLoggedOnUsers 1
Set-Reg 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate' DisableWindowsUpdateAccess 1
Stop-Service wuauserv -Force -ErrorAction SilentlyContinue
Set-Service wuauserv -StartupType Disabled

# The network the VM sits on is QEMU's user network; Private lets the
# firewall rules below apply without a question.
Get-NetConnectionProfile | Set-NetConnectionProfile -NetworkCategory Private -ErrorAction SilentlyContinue

# OpenSSH from the MSI: the Windows component needs Windows Update, which is
# off. Key only, and the key of an administrator lives in ProgramData.
Start-Process msiexec.exe -Wait -ArgumentList '/i', "$Cd\OpenSSH-Win64.msi", '/qn', '/norestart'
$keys = 'C:\ProgramData\ssh\administrators_authorized_keys'
Copy-Item "$Cd\authorized_keys" $keys -Force
icacls $keys /inheritance:r /grant 'Administrators:F' /grant 'SYSTEM:F' | Out-Null
$config = 'C:\ProgramData\ssh\sshd_config'
if (Test-Path $config) {
    (Get-Content $config) -replace '^#?PasswordAuthentication .*', 'PasswordAuthentication no' | Set-Content $config
}
New-NetFirewallRule -Name molf-sshd -DisplayName 'molf stand: sshd' -Direction Inbound -Protocol TCP -LocalPort 22 -Action Allow -Profile Any -ErrorAction SilentlyContinue | Out-Null
Set-Service sshd -StartupType Automatic
Restart-Service sshd

New-Item -ItemType Directory -Force C:\stand | Out-Null
Set-Content C:\stand\setup-done.txt (Get-Date -Format o)
Stop-Transcript

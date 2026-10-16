# molf shell integration for PowerShell 7 and Windows PowerShell 5.1, given
# as the text of `-NoExit -Command`: after your profile, it wraps your prompt
# so the terminal hears the folder and where each command ends. A text, not a
# script file: 5.1's default execution policy runs no `.ps1` of anybody's.
if ($Global:__molf_integrated) { return }
$Global:__molf_integrated = $true
$Global:__molf_prompt = $function:prompt
$Global:__molf_asked = $false
function Global:prompt {
    $ok = $?
    $code = $global:LASTEXITCODE
    $e = [char]27
    $said = ''
    if ($Global:__molf_asked) {
        $status = if ($ok) { 0 } elseif ($code) { $code } else { 1 }
        $said += "$e]133;D;$status$e\"
    }
    $Global:__molf_asked = $true
    $location = $ExecutionContext.SessionState.Path.CurrentLocation
    if ($location.Provider.Name -eq 'FileSystem') {
        $said += "$e]9;9;$($location.ProviderPath)$e\"
    }
    $said += "$e]133;A$e\"
    $said += & $Global:__molf_prompt
    $said += "$e]133;B$e\"
    $global:LASTEXITCODE = $code
    return $said
}

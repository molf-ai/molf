# Brings the cache disk online as M: — once per new cache.qcow2; after that
# Windows remembers the letter by the disk's signature. A Dev Drive when
# Windows can make one: ReFS, and Defender scans it asynchronously.
$ErrorActionPreference = 'Stop'
if (Test-Path M:\) { exit 0 }
$disk = Get-Disk | Where-Object { $_.Number -ne 0 -and -not $_.IsBoot } | Select-Object -First 1
if (-not $disk) { throw 'no cache disk attached' }
if ($disk.IsOffline) { Set-Disk -Number $disk.Number -IsOffline $false }
if ($disk.PartitionStyle -eq 'RAW') {
    Initialize-Disk -Number $disk.Number -PartitionStyle GPT
    $partition = New-Partition -DiskNumber $disk.Number -UseMaximumSize -DriveLetter M
    try {
        Format-Volume -Partition $partition -DevDrive -NewFileSystemLabel cache -Confirm:$false -Force | Out-Null
    } catch {
        Write-Host "no Dev Drive ($_); NTFS"
        Format-Volume -Partition $partition -FileSystem NTFS -NewFileSystemLabel cache -Confirm:$false -Force | Out-Null
    }
} else {
    Get-Partition -DiskNumber $disk.Number | Where-Object { $_.Type -ne 'Reserved' } | Select-Object -First 1 | Set-Partition -NewDriveLetter M
}
Write-Host 'M: ready'

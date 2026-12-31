# Opens the app at its current address: each start of the broker makes a new
# one, so a saved link stops working on purpose. This asks for it each time.
# A vault that a security key protects is unlocked here first, at the broker's
# own prompt.
param([string] $Distro = 'hatchling-wsl')
# Not 'Stop': in Windows PowerShell, a native program's stderr is an error, and
# each step here checks wsl.exe's exit code instead.
$ErrorActionPreference = 'Continue'
. (Join-Path $PSScriptRoot 'common.ps1')

if (-not (Wait-Broker $Distro)) {
    Stop-Setup "Hatchling didn't start. To see why, in PowerShell: wsl -d $Distro -u root -- hatchling-broker doctor"
}
# The owner may have changed it since: the broker says so in the app.
Set-KeepRunningMark $Distro
# A restart of WSL ends what held it until the next login (#1575): it would
# stop soon after this window, and a vault unlocked here be locked again.
if ((Get-KeepRunningSaid) -eq 'on') { Start-KeepRunning $Distro }
$locked = Get-FromWsl $Distro @('curl', '-s', '-m', '3', 'http://127.0.0.1:7340/hatchling-locked')
if ($locked -match '"locked":true') {
    & wsl.exe -d $Distro -u root --exec hatchling-broker unlock
    if ($LASTEXITCODE -ne 0) { Stop-Setup 'The vault is still locked. Run Open Hatchling again to try once more.' }
    if (-not (Wait-Broker $Distro)) { Stop-Setup "Hatchling didn't start after unlocking." }
}
# Given only once the app's host serves it, which is a moment after the broker
# starts.
foreach ($try in 1..10) {
    $address = (& wsl.exe -d $Distro -u $Owner --exec hatchling-host url 2>$null | Select-Object -First 1)
    if ($address) { break }
    Start-Sleep -Seconds 1
}
if ($address -notmatch '^http://127\.0\.0\.1:\d+/#hatchling-ui=[0-9a-f]+$') {
    Stop-Setup "Hatchling's address couldn't be read. To see why, in PowerShell: wsl -d $Distro -u $Owner -- hatchling-host url"
}
Start-Process $address

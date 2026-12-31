# Tests for open.ps1 and broker.ps1, what the Start menu runs, with no WSL: the
# scripts themselves beside stand-ins that write down each step. Run in Windows
# PowerShell, as the Start menu runs it:
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File installer\windows\tests\open.tests.ps1
#
# Exits 1 when any test fails.

$ErrorActionPreference = 'Stop'
$script:passed = 0
$script:failed = 0
function Test-Case([string] $Name, [scriptblock] $Body) {
    try {
        & $Body
        $script:passed++
        Write-Host "ok - $Name"
    }
    catch {
        $script:failed++
        Write-Host "not ok - ${Name}: $_" -ForegroundColor Red
    }
}
function Assert-Same($Expected, $Actual, [string] $What = 'value') {
    if ("$Expected" -ne "$Actual") { throw "$What`n  expected: $Expected`n  actual:   $Actual" }
}

$stage = Join-Path ([IO.Path]::GetTempPath()) "hatchling-test-open-$PID"
$log = Join-Path $stage 'calls.txt'
New-Item -ItemType Directory -Force -Path $stage | Out-Null
foreach ($name in 'open.ps1', 'broker.ps1') { Copy-Item -LiteralPath (Join-Path $PSScriptRoot "..\$name") -Destination $stage }
Set-Content -LiteralPath (Join-Path $stage 'common.ps1') -Encoding UTF8 -Value @'
$Owner = 'hatchling'
function Add-Step($Step) { Add-Content -LiteralPath $env:HATCHLING_TEST_CALLS -Value $Step }
function Stop-Setup($Why) { Add-Step "stop: $Why"; exit 1 }
function Wait-Broker { $true }
function Set-KeepRunningMark { Add-Step 'mark' }
function Get-KeepRunningSaid { $env:HATCHLING_TEST_KEEP }
function Start-KeepRunning($Distro) { Add-Step "hold $Distro" }
function Get-FromWsl { '{"locked":' + $env:HATCHLING_TEST_LOCKED + '}' }
function Start-Sleep { }
function Read-Host { }
function Start-Process { Add-Step 'open the app' }
function wsl.exe {
    $global:LASTEXITCODE = 0
    if ("$args" -like '*hatchling-broker unlock') { Add-Step 'unlock' }
    elseif ("$args" -like '*--exec hatchling-broker *') { Add-Step 'another command' }
    elseif ("$args" -like '*hatchling-host url') { 'http://127.0.0.1:7341/#hatchling-ui=0a' }
}
'@
function Get-Steps([string] $Keep, [string] $Locked, [string[]] $Script = @('open.ps1')) {
    $ErrorActionPreference = 'Continue'
    Remove-Item -LiteralPath $log -Force -ErrorAction SilentlyContinue
    $env:HATCHLING_TEST_CALLS = $log
    $env:HATCHLING_TEST_KEEP = $Keep
    $env:HATCHLING_TEST_LOCKED = $Locked
    $more = @($Script | Select-Object -Skip 1)
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $stage $Script[0]) -Distro d @more 2>&1 | Out-Null
    return (@(Get-Content -LiteralPath $log) -join ', ')
}

try {
    Test-Case 'with the shortcut there, Linux is held open before the vault is unlocked' {
        Assert-Same 'mark, hold d, unlock, open the app' (Get-Steps 'on' 'true') 'locked'
        Assert-Same 'mark, hold d, open the app' (Get-Steps 'on' 'false') 'not locked'
    }
    Test-Case 'without the shortcut, nothing is held: the owner chose so' {
        Assert-Same 'mark, unlock, open the app' (Get-Steps 'off' 'true') 'locked'
    }
    Test-Case 'the Start menu''s Unlock holds it too, and only where the shortcut is there' {
        $unlock = @('broker.ps1', '-Do', 'unlock')
        Assert-Same 'mark, hold d, unlock' (Get-Steps 'on' 'true' $unlock) 'kept running'
        Assert-Same 'mark, unlock' (Get-Steps 'off' 'true' $unlock) 'not kept running'
        foreach ($other in 'protect', 'backup', 'voice') {
            Assert-Same 'another command' (Get-Steps 'on' 'true' @('broker.ps1', '-Do', $other)) $other
        }
    }
}
finally {
    foreach ($name in 'open.ps1', 'broker.ps1', 'common.ps1', 'calls.txt') { Remove-Item -LiteralPath (Join-Path $stage $name) -Force -ErrorAction SilentlyContinue }
    Remove-Item -LiteralPath $stage -Force
}
Write-Host "$script:passed passed, $script:failed failed"
if ($script:failed -gt 0) { exit 1 }

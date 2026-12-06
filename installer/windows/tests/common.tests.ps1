# Tests for common.ps1, with no WSL. Run in Windows PowerShell, as the Start
# menu runs the scripts:
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File installer\windows\tests\common.tests.ps1
#
# Exits 1 when any test fails.

. (Join-Path $PSScriptRoot '..\common.ps1')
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

$startup = Join-Path ([IO.Path]::GetTempPath()) "hatchling-test-startup-$PID"
Remove-Item -LiteralPath $startup -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Path $startup | Out-Null
try {
    Test-Case 'keep-running is off with no Startup shortcut' {
        Assert-Same 'off' (Get-KeepRunningSaid $startup)
    }
    Test-Case 'keep-running is on with the shortcut Setup makes' {
        New-Item -ItemType File -Path (Join-Path $startup 'Hatchling.lnk') | Out-Null
        Assert-Same 'on' (Get-KeepRunningSaid $startup)
    }
    Test-Case 'another program''s shortcut is not Hatchling''s' {
        Remove-Item -LiteralPath (Join-Path $startup 'Hatchling.lnk')
        New-Item -ItemType File -Path (Join-Path $startup 'Other.lnk') | Out-Null
        Assert-Same 'off' (Get-KeepRunningSaid $startup)
    }
}
finally {
    Remove-Item -LiteralPath $startup -Recurse -Force -ErrorAction SilentlyContinue
}

Test-Case 'each hosted provider goes to install.sh by its own name, and is said' {
    foreach ($case in @(
            @('openrouter', 'OpenRouter'),
            @('openai', 'OpenAI''s own API'),
            @('anthropic', 'Anthropic''s own API'),
            @('OpenAI', 'OpenAI''s own API'))) {
        $model = Get-HostedModel $case[0]
        # In its case: install.sh takes the name only as it's written.
        if ($model.Name -cne $case[0].ToLowerInvariant()) { throw "$($case[0])'s name is '$($model.Name)'" }
        Assert-Same $case[1] $model.Said "$($case[0]) said"
    }
}
Test-Case 'a provider Hatchling doesn''t know is refused' {
    foreach ($other in @('elsewhere', '', 'openai ')) {
        $refused = $false
        try { $null = Get-HostedModel $other } catch { $refused = "$_" -like '*names a provider Hatchling knows*' }
        if (-not $refused) { throw "'$other' wasn't refused" }
    }
}

Test-Case 'the providers to add are taken as the wizard or a person gives them' {
    foreach ($case in @(
            @{ Add = @(); Hosted = 'openai'; Names = '' },
            @{ Add = @('openai,anthropic'); Hosted = 'openrouter'; Names = 'openai anthropic' },
            @{ Add = @('openai', 'anthropic'); Hosted = ''; Names = 'openai anthropic' },
            @{ Add = @('OpenAI'); Hosted = 'anthropic'; Names = 'openai' })) {
        $names = @(Get-MoreModels $case.Add $case.Hosted | ForEach-Object { $_.Name }) -join ' '
        if ($names -cne $case.Names) { throw "'$($case.Add)' gave '$names'" }
    }
}
Test-Case 'a provider to add that is unknown, named twice or used already is refused' {
    foreach ($case in @(
            @{ Add = 'elsewhere'; Hosted = ''; Why = '-Add names a provider Hatchling knows*' },
            @{ Add = 'openai,'; Hosted = ''; Why = '-Add names a provider Hatchling knows*' },
            @{ Add = ''; Hosted = ''; Why = '-Add names a provider Hatchling knows*' },
            @{ Add = 'openai,OpenAI'; Hosted = ''; Why = '-Add names openai, which is set up already' },
            @{ Add = 'openai'; Hosted = 'OpenAI'; Why = '-Add names openai, which is set up already' })) {
        $said = 'nothing'
        try { $null = @(Get-MoreModels $case.Add $case.Hosted) } catch { $said = "$_" }
        if ($said -notlike $case.Why) { throw "'$($case.Add)' beside '$($case.Hosted)' said $said" }
    }
}
# Stands in for WSL: a function's name comes before a program's.
$script:calls = @()
function wsl.exe {
    $script:calls += "$args"
    $global:LASTEXITCODE = if ("$args" -like '*use-hosted openai *') { 1 } else { 0 }
    if ("$args" -like '*is-active*') { $script:active }
    if ("$args" -like '*NRestarts*') { $script:restarts[0]; $script:restarts = @($script:restarts | Select-Object -Skip 1) }
}
Test-Case 'each provider is set up in turn, and one that is not leaves the rest' {
    $models = @(Get-MoreModels 'openai,anthropic' 'openrouter')
    $missed = New-Object Collections.Generic.List[object]
    Add-MoreModels 'd' $models $missed $true
    Assert-Same ('-d d -u root --exec hatchling-broker use-hosted openai --add --no-restart|' +
        '-d d -u root --exec hatchling-broker use-hosted anthropic --add --no-restart') ($script:calls -join '|') 'what was run'
    Assert-Same 'openai' (@($missed | ForEach-Object { $_.Name }) -join ' ') 'missed'
    Assert-Same ('Set up to switch to: Anthropic''s own API. Switch in the app, under Settings, General, Model.|' +
        'OpenAI''s own API wasn''t set up. To set it up later, in PowerShell: wsl -d d -u root -- hatchling-broker use-hosted openai --add'
    ) (@(Get-MoreModelsSaid 'd' $models $missed) -join '|') 'said'
}
Test-Case 'a key piped in is never read for a provider added' {
    $script:calls = @()
    $missed = New-Object Collections.Generic.List[object]
    Add-MoreModels 'd' @(Get-MoreModels 'anthropic' '') $missed $false
    Assert-Same '-d d -u root --exec sh -c hatchling-broker use-hosted anthropic --add --no-restart < /dev/null' ($script:calls -join '|') 'what was run'
}
Test-Case 'a restart counts once the broker is up and stays up' {
    foreach ($case in @(
            @{ Active = 'active'; Restarts = @('0', '0'); Up = $true },
            @{ Active = 'active'; Restarts = @('0', '1'); Up = $false })) {
        $script:calls = @()
        $script:active = $case.Active
        $script:restarts = $case.Restarts
        Assert-Same $case.Up (Restart-Broker 'd' 0) "$($case.Restarts -join ' to ')"
        Assert-Same '-d d -u root --exec systemctl restart hatchling.service' $script:calls[0] 'run first'
    }
}
Test-Case 'a broker that does not come up, or stops, is not restarted' {
    function Wait-Broker { $script:waited }
    foreach ($waited in @($false, $true)) {
        $script:waited = $waited
        # Up by the time it's asked, or stopped by then.
        $script:active = if ($waited) { 'failed' } else { 'active' }
        $script:restarts = @('0', '0')
        Assert-Same $false (Restart-Broker 'd' 0) "waited $waited"
    }
}
Test-Case 'with none to add, nothing is run or said' {
    $script:calls = @()
    $missed = New-Object Collections.Generic.List[object]
    Add-MoreModels 'd' @(Get-MoreModels @() 'openai') $missed
    Assert-Same '' ($script:calls -join '|') 'what was run'
    Assert-Same '' (@(Get-MoreModelsSaid 'd' @() $missed) -join '|') 'said'
}

Write-Host "$script:passed passed, $script:failed failed"
if ($script:failed -gt 0) { exit 1 }

# Tests for setup.ps1's choice of model, with no WSL: the wizard's choices, the
# parameters they set, and setup.ps1 run with a stand-in for WSL. Run in Windows
# PowerShell, as the installer runs it:
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File installer\windows\tests\setup.tests.ps1
#
# Exits 1 when any test fails.

$ErrorActionPreference = 'Stop'
$setup = Join-Path $PSScriptRoot '..\setup.ps1'
$wizard = Join-Path $PSScriptRoot '..\hatchling.iss'
$providers = @('openrouter', 'openai', 'anthropic')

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

# setup.ps1's parameters alone, saved as a script of their own that prints
# -Hosted and -Add: so they bind as the wizard passes it (-File), with nothing of
# setup.ps1's own steps run.
$ast = [System.Management.Automation.Language.Parser]::ParseFile((Resolve-Path $setup), [ref] $null, [ref] $null)
$bind = Join-Path ([IO.Path]::GetTempPath()) "hatchling-test-setup-params-$PID.ps1"
Set-Content -LiteralPath $bind -Encoding UTF8 -Value ((@($ast.ParamBlock.Attributes | ForEach-Object { $_.Extent.Text }) -join "`n") + "`n" + $ast.ParamBlock.Extent.Text + "`n" + '"hosted=[$Hosted] add=[$($Add -join ''+'')]"')
function Get-Bound([string[]] $Arguments) {
    # Not 'Stop': in Windows PowerShell, a native program's stderr is an
    # error, and a refusal is read from its exit code.
    $ErrorActionPreference = 'Continue'
    $out = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $bind -Release here @Arguments 2>&1
    return [pscustomobject] @{ Code = $LASTEXITCODE; Out = ($out | Out-String).Trim() }
}

# setup.ps1 whole, beside a common.ps1 whose wsl.exe is a stand-in: it writes
# down each command and answers as a distro would. $Fail has what exits 1.
$stage = Join-Path ([IO.Path]::GetTempPath()) "hatchling-test-setup-$PID"
$log = Join-Path $stage 'calls.txt'
New-Item -ItemType Directory -Force -Path (Join-Path $stage 'release') | Out-Null
New-Item -ItemType File -Force -Path (Join-Path $stage 'release\SHA256SUMS') | Out-Null
Copy-Item -LiteralPath $setup -Destination $stage
$standIn = @'
function Get-Distros { 'd' }
function Copy-BundledRelease($Distro, $Release) { Add-Content -LiteralPath $env:HATCHLING_TEST_CALLS -Value "copy from [$Release]" }
function Start-KeepRunning { }
function Start-Sleep { }
function wsl.exe {
    $said = "$args"
    Add-Content -LiteralPath $env:HATCHLING_TEST_CALLS -Value $said
    $global:LASTEXITCODE = 0
    foreach ($bad in @("$env:HATCHLING_TEST_FAIL" -split '\|')) { if ($bad -and $said -like "*$bad*") { $global:LASTEXITCODE = 1 } }
    if ($said -like '*/proc/1/comm*') { 'systemd' }
    elseif ($said -like '*mktemp*') { '/root/hatchling-release.abcdefgh' }
    elseif ($said -like '*p=/etc/hatchling/hatchling.env*') { $env:HATCHLING_TEST_UPDATING }
    elseif ($said -like '*is-active*') { $env:HATCHLING_TEST_ACTIVE }
    elseif ($said -like '*/system.slice/hatchling.service*') {
        # The service's control group as another distro has it: none, or there
        # and saying whether anything runs in it.
        $group = $env:HATCHLING_TEST_GROUP
        if ($said -like '*test -d *' -and $group) { 'yes' }
        if ($said -like "*grep -qsx 'populated 1' */cgroup.events *" -and $group -eq 'populated 1') { 'yes' }
    }
    elseif ($said -like '*grep -c*') { '0' }
}
'@
Set-Content -LiteralPath (Join-Path $stage 'common.ps1') -Encoding UTF8 -Value ((Get-Content -LiteralPath (Join-Path $PSScriptRoot '..\common.ps1') -Raw) + "`n" + $standIn)
function Invoke-Setup([string[]] $Arguments, [string] $Fail = '', [string] $Updating = '', [string] $Active = 'active', [string] $Group = '') {
    $ErrorActionPreference = 'Continue'
    Remove-Item -LiteralPath $log -Force -ErrorAction SilentlyContinue
    $env:HATCHLING_TEST_CALLS = $log
    $env:HATCHLING_TEST_FAIL = $Fail
    $env:HATCHLING_TEST_UPDATING = $Updating
    $env:HATCHLING_TEST_ACTIVE = $Active
    $env:HATCHLING_TEST_GROUP = $Group
    $out = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $stage 'setup.ps1') -Distro d -Unattended @Arguments 2>&1
    $code = $LASTEXITCODE
    $calls = if (Test-Path -LiteralPath $log) { @(Get-Content -LiteralPath $log) } else { @() }
    # What was installed, added and restarted, in order.
    $steps = @(foreach ($call in $calls) {
            if ($call -match 'scripts/install\.sh.*--windows-setup ?(.*)$') { "install $($Matches[1])".Trim() }
            elseif ($call -match 'use-hosted (\w+) --add') { "add $($Matches[1])" }
            elseif ($call -match 'systemctl restart') { 'restart' }
            elseif ($call -match 'hatchling-broker backup$') { 'backup' }
        }) -join ', '
    return [pscustomobject] @{ Code = $code; Out = ($out | Out-String); Calls = $calls; Steps = $steps }
}
function Assert-Said([string] $Words, $Run) {
    # Compared without the line breaks a narrow console adds.
    if (($Run.Out -replace '\s+', ' ') -notlike "*$Words*") { throw "didn't say: $Words`n$($Run.Out)" }
}

try {
    Test-Case 'the wizard offers a model on this PC and each hosted provider' {
        $offered = @(Select-String -LiteralPath $wizard -Pattern '^\s*ModelPage\.Add\(').Count
        Assert-Same 4 $offered 'choices on the model page'
        $passed = @(Select-String -LiteralPath $wizard -Pattern "'-Hosted ([a-z]+)'" -AllMatches |
                ForEach-Object { $_.Matches } | ForEach-Object { $_.Groups[1].Value })
        Assert-Same ($providers -join ',') ($passed -join ',') 'providers the wizard passes, in its order'
    }
    Test-Case 'setup.ps1 takes each provider the wizard passes' {
        foreach ($provider in $providers) {
            $bound = Get-Bound @('-Distro', 'd', '-Version', '1.0.0', '-BundledRoom', '-Hosted', $provider)
            Assert-Same 0 $bound.Code "$provider's exit"
            Assert-Same "hosted=[$provider] add=[]" $bound.Out "$provider bound"
        }
    }
    Test-Case 'setup.ps1 refuses another provider, and a -Hosted with none' {
        foreach ($arguments in @(@('-Hosted', 'elsewhere'), @('-Hosted'))) {
            $bound = Get-Bound $arguments
            if ($bound.Code -eq 0) { throw "$($arguments -join ' ') was taken: $($bound.Out)" }
        }
    }
    Test-Case 'with no -Hosted, no provider is chosen' {
        $bound = Get-Bound @('-Distro', 'd')
        Assert-Same 0 $bound.Code 'exit'
        Assert-Same 'hosted=[] add=[]' $bound.Out 'bound'
    }
    Test-Case 'the wizard offers each hosted provider to set up too, but the one chosen' {
        $offered = @(Select-String -LiteralPath $wizard -Pattern '^\s*MorePage\.Add\(').Count
        Assert-Same 3 $offered 'choices on the page of more models'
        for ($i = 0; $i -lt $providers.Count; $i++) {
            $line = "if MorePage.Values[$i] and not ModelPage.Values[$($i + 1)] then Result := Result + ',$($providers[$i])';"
            if (-not (Select-String -LiteralPath $wizard -SimpleMatch $line -Quiet)) { throw "no line: $line" }
        }
        # Each choice of model takes them: three hosted, and this PC's.
        $taken = @(Select-String -LiteralPath $wizard -Pattern 'Result := .*MoreArguments;?$').Count
        Assert-Same 4 $taken 'choices of model that take them'
    }
    Test-Case 'setup.ps1 takes the providers to add as the wizard passes them' {
        $bound = Get-Bound @('-Distro', 'd', '-BundledRoom', '-Hosted', 'openrouter', '-Add', 'openai,anthropic')
        Assert-Same 0 $bound.Code 'exit'
        Assert-Same 'hosted=[openrouter] add=[openai,anthropic]' $bound.Out 'bound'
        if ((Get-Bound @('-Add')).Code -eq 0) { throw 'an -Add with none was taken' }
    }
    Test-Case 'a stray word is refused, not taken for a distro' {
        $bound = Get-Bound @('-Add', 'openai', 'anthropic')
        if ($bound.Code -eq 0) { throw "taken: $($bound.Out)" }
    }
    Test-Case 'an update skips both pages of models, and the model chosen cannot be ticked' {
        foreach ($line in @(
                'Result := Updating and ((PageID = ModelPage.ID) or (PageID = MorePage.ID));',
                'if ModelPage.Values[I + 1] then MorePage.Values[I] := False;',
                'MorePage.CheckListBox.ItemEnabled[I] := not ModelPage.Values[I + 1];')) {
            if (-not (Select-String -LiteralPath $wizard -SimpleMatch $line -Quiet)) { throw "no line: $line" }
        }
    }
    Test-Case 'the model is installed, then each other added, then one restart' {
        $run = Invoke-Setup @('-Hosted', 'openrouter', '-Add', 'openai,anthropic')
        Assert-Same 0 $run.Code 'exit'
        Assert-Same 'install --hosted openrouter, add openai, add anthropic, restart' $run.Steps 'steps'
        $copied = @($run.Calls | Where-Object { $_ -like 'copy from *' })
        if ($copied -notlike "*hatchling-test-setup-$PID\release]") { throw "the release files: $copied" }
        Assert-Said 'Done. Open Hatchling from the Start menu.' $run
        Assert-Said 'Set up to switch to: OpenAI''s own API, Anthropic''s own API.' $run
    }
    Test-Case 'with none added, nothing is restarted' {
        $run = Invoke-Setup @('-Hosted', 'openrouter')
        Assert-Same 0 $run.Code 'exit'
        Assert-Same 'install --hosted openrouter' $run.Steps 'steps'
    }
    Test-Case 'one with no key is skipped, and Setup finishes' {
        $run = Invoke-Setup @('-Hosted', 'openrouter', '-Add', 'openai,anthropic') -Fail 'use-hosted openai'
        Assert-Same 0 $run.Code 'exit'
        Assert-Same 'install --hosted openrouter, add openai, add anthropic, restart' $run.Steps 'steps'
        Assert-Said 'OpenAI''s own API wasn''t set up.' $run
        $run = Invoke-Setup @('-Hosted', 'openrouter', '-Add', 'openai') -Fail 'use-hosted openai'
        Assert-Same 0 $run.Code 'exit, with none added'
        Assert-Same 'install --hosted openrouter, add openai' $run.Steps 'steps, with none added'
    }
    Test-Case 'an update adds none, and says so' {
        $run = Invoke-Setup @('-Hosted', 'openrouter', '-Add', 'openai') -Updating 'yes'
        Assert-Same 0 $run.Code 'exit'
        Assert-Same 'install --keep-model' $run.Steps 'steps'
        Assert-Said 'OpenAI''s own API wasn''t set up.' $run
    }
    Test-Case 'an install that fails adds none, and says so' {
        $run = Invoke-Setup @('-Hosted', 'openrouter', '-Add', 'openai') -Fail 'scripts/install.sh'
        Assert-Same 1 $run.Code 'exit'
        Assert-Same 'install --hosted openrouter' $run.Steps 'steps'
        Assert-Said 'OpenAI''s own API wasn''t set up.' $run
        Assert-Said 'Hatchling didn''t install.' $run
    }
    Test-Case 'a broker that does not start again fails Setup' {
        $run = Invoke-Setup @('-Hosted', 'openrouter', '-Add', 'openai') -Active 'failed'
        Assert-Same 1 $run.Code 'exit'
        Assert-Said 'Hatchling is installed, but didn''t start again.' $run
        if ($run.Out -like '*Done. Open*') { throw 'said it was done' }
    }
    Test-Case 'a Hatchling running in another distro stops Setup, and one that left its empty group does not' {
        $run = Invoke-Setup @('-Hosted', 'openrouter') -Group 'populated 1'
        Assert-Same 1 $run.Code 'exit'
        Assert-Same '' $run.Steps 'steps'
        Assert-Said 'Another copy of Hatchling is running in a different WSL distro' $run
        $run = Invoke-Setup @('-Hosted', 'openrouter') -Group 'populated 0'
        Assert-Same 0 $run.Code 'exit, with nothing running in it'
        Assert-Same 'install --hosted openrouter' $run.Steps 'steps, with nothing running in it'
        # An update is of the Hatchling that runs there.
        $run = Invoke-Setup @() -Updating 'yes' -Group 'populated 1'
        Assert-Same 0 $run.Code 'exit, updating'
        Assert-Same 'install --keep-model' $run.Steps 'steps, updating'
    }
    Test-Case 'a backup asked for comes before the update, whether Hatchling is up, starting or stopped' {
        foreach ($active in @('active', 'activating', 'inactive', 'failed')) {
            $run = Invoke-Setup @('-Backup') -Updating 'yes' -Active $active
            Assert-Same 0 $run.Code "exit, $active"
            Assert-Same 'backup, install --keep-model' $run.Steps "steps, $active"
        }
    }
    Test-Case 'a backup that fails stops the update, and Setup says how to go on without one' {
        $run = Invoke-Setup @('-Backup') -Updating 'yes' -Fail 'hatchling-broker backup'
        Assert-Same 1 $run.Code 'exit'
        Assert-Same 'backup' $run.Steps 'steps'
        Assert-Said 'nothing was updated' $run
        Assert-Said 'To update without one, run this setup again and leave the backup out.' $run
    }
    Test-Case 'an update nobody asked a backup for makes none' {
        $run = Invoke-Setup @() -Updating 'yes'
        Assert-Same 0 $run.Code 'exit'
        Assert-Same 'install --keep-model' $run.Steps 'steps'
    }
    Test-Case 'a provider that cannot be added stops Setup before WSL' {
        foreach ($add in @('elsewhere', 'openrouter', 'openai,openai')) {
            $run = Invoke-Setup @('-Hosted', 'openrouter', '-Add', $add)
            Assert-Same 1 $run.Code "$add's exit"
            Assert-Same 0 $run.Calls.Count "commands run for $add"
            Assert-Said '-Add names' $run
        }
    }
}
finally {
    Remove-Item -LiteralPath $bind -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host "$script:passed passed, $script:failed failed"
if ($script:failed -gt 0) { exit 1 }

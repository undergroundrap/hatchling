# Tests for setup.ps1's choice of model, with no WSL: the wizard's choices and
# the parameter they set. Run in Windows PowerShell, as the installer runs it:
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
# -Hosted: so it binds as the wizard passes it (-File), with nothing of
# setup.ps1's own steps run.
$ast = [System.Management.Automation.Language.Parser]::ParseFile((Resolve-Path $setup), [ref] $null, [ref] $null)
$bind = Join-Path ([IO.Path]::GetTempPath()) "hatchling-test-setup-params-$PID.ps1"
Set-Content -LiteralPath $bind -Encoding UTF8 -Value ($ast.ParamBlock.Extent.Text + "`n" + '"hosted=[$Hosted]"')
function Get-Bound([string[]] $Arguments) {
    # Not 'Stop': in Windows PowerShell, a native program's stderr is an
    # error, and a refusal is read from its exit code.
    $ErrorActionPreference = 'Continue'
    $out = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $bind -Release here @Arguments 2>&1
    return [pscustomobject] @{ Code = $LASTEXITCODE; Out = ($out | Out-String).Trim() }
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
            Assert-Same "hosted=[$provider]" $bound.Out "$provider bound"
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
        Assert-Same 'hosted=[]' $bound.Out 'bound'
    }
}
finally {
    Remove-Item -LiteralPath $bind -Force -ErrorAction SilentlyContinue
}

Write-Host "$script:passed passed, $script:failed failed"
if ($script:failed -gt 0) { exit 1 }

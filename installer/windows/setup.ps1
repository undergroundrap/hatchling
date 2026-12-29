# Sets Hatchling up in a WSL distro of its own, from the release files beside
# this script. Run by the installer in a console the owner can see, or by hand:
#
#   setup.ps1 [-Distro hatchling-wsl] [-Release <dir>] [-Version <x.y.z>] [-Backup]
#             [-Hosted openrouter|openai|anthropic | -ModelEndpoint <url> -ModelName <name>]
#             [-Add <providers>]
#
# With neither, the model runs on this machine, with Ollama in the distro: one
# already running that has the model is used, and otherwise it asks before
# installing it, or stops, with the embedded Room. -Hosted uses that provider's API, and the broker asks
# for its key at its own prompt in this console. OpenAI's and Anthropic's are paid, and set a spend limit of $100 a month
# when none is set. -ModelEndpoint is a model server already
# running, at an address WSL can reach as localhost. -Add sets up more hosted
# providers beside that model, comma-separated, for the owner to switch to: once
# Hatchling is installed, each asks for its key in turn, and one with no key is
# skipped.
#
# On a distro that has Hatchling already, it updates it: settings, model and
# data stay, and none of the model options apply. -Backup makes a backup first,
# and a backup that fails stops the update before anything changes. A setup
# older than what's installed stops too, as what's installed may have moved
# Hatchling's data on.
#
# The owner's account in the distro has no password and no sudo: only Windows'
# `wsl -u root` runs the commands that need root, so the app's host, which
# runs as that account, gets no way to root.
#
# The distro is sealed from Windows: no drives mounted, and no starting Windows
# programs, so an account in it that isn't root can't reach this PC. Windows can
# still reach in, and that's how the release files get there.
#
# Every parameter by its name: a stray word is refused, not taken for a distro's.
[CmdletBinding(PositionalBinding = $false)]
param(
    [string] $Distro = 'hatchling-wsl',
    [string] $Release = '',
    [string] $Version = '',
    [switch] $Backup,
    [ValidateSet('openrouter', 'openai', 'anthropic')]
    [string] $Hosted = '',
    [string] $ModelEndpoint = '',
    [string] $ModelName = 'qwen3.5:9b',
    [string[]] $Add = @(),
    [switch] $BundledRoom,
    [switch] $Unattended
)
# Not 'Stop': in Windows PowerShell, a native program's stderr is an error, and
# each step here checks wsl.exe's exit code instead.
$ErrorActionPreference = 'Continue'
. (Join-Path $PSScriptRoot 'common.ps1')

function Say([string] $Words) { Write-Host "== $Words" -ForegroundColor Cyan }

# Not in the parameters, where Windows PowerShell doesn't know it yet.
if (-not $Release) { $Release = Join-Path $PSScriptRoot 'release' }
if ($Distro -notmatch '^[A-Za-z0-9._-]+$') { Stop-Setup "That isn't a distro's name: $Distro" }
if (-not (Test-Path -LiteralPath (Join-Path $Release 'SHA256SUMS'))) { Stop-Setup "No release files in $Release." }
if ($BundledRoom -and ([IO.Path]::GetFullPath($Release) -ne [IO.Path]::GetFullPath((Join-Path $PSScriptRoot 'release')))) {
    Stop-Setup 'Room uses the payload embedded in verified Windows Setup.'
}
try { $more = @(Get-MoreModels $Add $Hosted) }
catch { Stop-Setup "$_" }

Say 'Checking WSL'
& wsl.exe --status *> $null
if ($LASTEXITCODE -ne 0) {
    Stop-Setup "Hatchling runs in WSL, which isn't on this PC yet. In PowerShell, run as administrator: wsl --install`nThen restart Windows, and run this setup again."
}

if ((Get-Distros) -notcontains $Distro) {
    if ($BundledRoom) {
        Stop-Setup "Prepare the WSL distro $Distro before running Setup offline. See docs/windows.md."
    }
    Say "Making a WSL distro of its own, $Distro. This downloads Ubuntu from Microsoft, and takes a few minutes"
    & wsl.exe --install Ubuntu --name $Distro --no-launch
    if ($LASTEXITCODE -ne 0) { Stop-Setup "WSL couldn't make the distro $Distro. The lines above say why." }
}
if ((Get-FromWsl $Distro @('cat', '/proc/1/comm')) -ne 'systemd') {
    Stop-Setup "$Distro isn't running systemd, which Hatchling's service needs. Update WSL with: wsl --update"
}
if ($BundledRoom -and (Get-FromWsl $Distro @('sh', '-c', 'test -x /usr/sbin/cryptsetup && test -x /usr/sbin/veritysetup && echo ready')) -ne 'ready') {
    Stop-Setup 'Prepare this WSL distro with cryptsetup-bin, then run the verified Setup again. The Room installer uses no downloads.'
}

# An abandoned fresh hosted install can have an environment without a model.
$configured = 'p=/etc/hatchling/hatchling.env; test -f $p && ! (' +
    'grep -qx HATCHLING_SCHEDULER_MODEL_ENDPOINT= $p && grep -qx HATCHLING_SCHEDULER_MODEL_NAME= $p && ' +
    'test $(grep -cE ''^[[:space:]]*HATCHLING_SCHEDULER_MODEL_(ENDPOINT|NAME)[[:space:]]*='' $p) = 2) && echo yes'
$updating = (Get-FromWsl $Distro @('sh', '-c', $configured)) -eq 'yes'
# WSL's distros share one tree of control groups, and a stopped or deleted
# distro leaves its Hatchling's there, empty: only one with something running in
# it is another copy (#1081).
if (-not $updating -and (Get-FromWsl $Distro @('sh', '-c', 'grep -qsx ''populated 1'' /sys/fs/cgroup/system.slice/hatchling.service/cgroup.events && echo yes')) -eq 'yes') {
    Stop-Setup 'Another copy of Hatchling is running in a different WSL distro, and two can''t run at once. Stop that one first, then run this setup again. Nothing was installed.'
}
if ($updating -and $Version) {
    $had = Get-FromWsl $Distro @('sh', '-c', 'cat /etc/hatchling/windows-setup-version 2>/dev/null')
    if ($had -and ([version] $had -gt [version] $Version)) {
        Stop-Setup "Hatchling $had is installed, which is newer than this setup ($Version). Nothing was changed."
    }
}
if ($updating -and $Backup) {
    # Whether Hatchling is up, still starting or stopped: the backup opens the
    # vault itself, and stops the service while it copies (#1555).
    Say 'Making a backup first. A vault protected by a security key asks for your PIN and a touch'
    & wsl.exe -d $Distro -u root --exec hatchling-broker backup
    if ($LASTEXITCODE -ne 0) { Stop-Setup "The backup didn't end well, so nothing was updated. The lines above say why.`nTo update without one, run this setup again and leave the backup out." }
}

& wsl.exe -d $Distro -u root --exec sh -c "id -u $Owner > /dev/null 2>&1 || useradd -m -s /bin/bash $Owner"
if ($LASTEXITCODE -ne 0) { Stop-Setup "Couldn't make the account '$Owner' in $Distro." }
$ownerUid = Get-FromWsl $Distro @('id', '-u', $Owner)

# Applied by restarting the distro, so it's in place before the broker first
# starts. An update's backup comes first: when it fails, nothing is changed.
$seal = 'grep -q ^.automount /etc/wsl.conf 2>/dev/null || printf ''\n[automount]\nenabled=false\n\n[interop]\nenabled=false\nappendWindowsPath=false\n'' >> /etc/wsl.conf'
if ((Get-FromWsl $Distro @('sh', '-c', 'test -e /mnt/c/Windows && echo open')) -eq 'open') {
    Say 'Sealing the distro off from Windows'
    & wsl.exe -d $Distro -u root --exec sh -c $seal
    if ($LASTEXITCODE -ne 0) { Stop-Setup "Couldn't seal $Distro off from Windows, so nothing was installed." }
    & wsl.exe --terminate $Distro
    if ((Get-FromWsl $Distro @('sh', '-c', 'test -e /mnt/c/Windows && echo open')) -eq 'open') {
        Stop-Setup "$Distro can still reach Windows' files, so nothing was installed."
    }
}

Say 'Checking every file against the release''s SHA256SUMS'
$from = Get-FromWsl $Distro @('mktemp', '-d', '/root/hatchling-release.XXXXXXXX')
if ($from -notmatch '^/root/hatchling-release\.[A-Za-z0-9]{8}$') {
    Stop-Setup "Couldn't make a private release directory in $Distro."
}
try {
    try {
        Copy-BundledRelease $Distro $Release $from
    }
    catch {
        Stop-Setup "Couldn't copy the release files into ${Distro}: $_"
    }
    $check = if ($BundledRoom) { 'sha256sum --check --strict --quiet SHA256SUMS' } else { 'sha256sum --check --ignore-missing --quiet SHA256SUMS' }
    $unpack = 'set -e; ' + $check + '; grep -q ''  hatchling-installer\.tar\.gz$'' SHA256SUMS; mkdir -m 700 installer; tar -xzf hatchling-installer.tar.gz -C installer --no-same-owner --no-same-permissions'
    & wsl.exe -d $Distro -u root --cd $from --exec sh -c $unpack
    if ($LASTEXITCODE -ne 0) { Stop-Setup 'A file differs from the release''s SHA256SUMS: nothing was installed.' }

    $model = @()
    if ($updating) {
        Say 'Updating Hatchling. Your settings, model and data stay as they are'
        $model = @('--keep-model')
    }
    elseif ($Hosted) {
        $hostedModel = Get-HostedModel $Hosted
        Say "Using a hosted model, from $($hostedModel.Said). The next step asks for its key, here"
        $model = @('--hosted', $hostedModel.Name)
    }
    elseif ($ModelEndpoint) {
        Say "Using the model server at $ModelEndpoint"
        $model = @('--model-endpoint', $ModelEndpoint, '--model', $ModelName)
    }
    elseif ((Get-FromWsl $Distro @('curl', '-q', '--noproxy', '*', '-s', '-m', '3', 'http://localhost:11434/api/tags')) -match ('"name":"' + [regex]::Escape($ModelName) + '"')) {
        Say "Using the Ollama that $Distro reaches at localhost:11434, which has $ModelName"
        $model = @('--model-endpoint', 'http://localhost:11434/v1', '--model', $ModelName)
    }
    else {
        if ($BundledRoom) {
            Stop-Setup "A model on this PC runs in Hatchling's own distro, $Distro, which needs Ollama and $ModelName first. An Ollama on Windows isn't used.`nThe commands: https://github.com/undergroundrap/hatchling/blob/main/docs/windows.md#a-model-on-this-pc`nOr run Setup again and choose a hosted model."
        }
        if (-not (Get-FromWsl $Distro @('sh', '-c', 'command -v ollama'))) {
            Say 'A model on this PC needs Ollama, from ollama.com, which is someone else''s software'
            if ((Read-Host 'Install Ollama in this distro now? [y/N]') -notmatch '^[Yy]') {
                Stop-Setup 'Nothing was installed. Run this again to install Ollama, or choose a hosted model.'
            }
            & wsl.exe -d $Distro -u root --exec sh -c 'apt-get install -y -qq zstd > /dev/null 2>&1; curl -fsSL https://ollama.com/install.sh | sh'
            if ($LASTEXITCODE -ne 0) { Stop-Setup 'Ollama didn''t install. The lines above say why.' }
        }
        if ((Get-FromWsl $Distro @('sh', '-c', "ollama list | grep -c '^$ModelName'")) -eq '0') {
            Say "Downloading $ModelName, about 6.6 GB"
            & wsl.exe -d $Distro -u root --exec ollama pull $ModelName
            if ($LASTEXITCODE -ne 0) { Stop-Setup "$ModelName didn't download. The lines above say why." }
        }
        $model = @('--model-endpoint', 'http://localhost:11434/v1', '--model', $ModelName)
    }

    # Before the install: the broker reads this once, as it starts, to know how to
    # speak here.
    if ($Version) {
        & wsl.exe -d $Distro -u root --exec sh -c "mkdir -p /etc/hatchling && echo $Version > /etc/hatchling/windows-setup-version"
    }
    if (-not $updating) { Say 'Installing Hatchling' }
    $install = @('-d', $Distro, '-u', 'root', '--exec', 'env')
    if ($BundledRoom) {
        $install += @('-u', 'http_proxy', '-u', 'https_proxy', '-u', 'all_proxy', '-u', 'HTTP_PROXY', '-u', 'HTTPS_PROXY', '-u', 'ALL_PROXY')
    }
    # --windows-setup: the app's address, a key, isn't printed (#583); the
    # Start menu fetches it.
    $install += @("SUDO_UID=$ownerUid", 'sh', "$from/installer/scripts/install.sh", '--from', $from, '--windows-setup') + $model
    if ($BundledRoom) { $install += '--windows-room-bundle' }
    if ($Hosted -and -not $updating) {
        # Left alone: it asks for a key, at a prompt that needs this console.
        # The app's address isn't among what it prints (--windows-setup).
        & wsl.exe @install
    }
    else {
        # The app's address is a key, and the Start menu fetches it: it stays off
        # the screen, with what's only useful in a Linux shell.
        $linuxOnly = 'hatchling-ui=|^Open the app in a browser|^Each start of the broker|^\s*hatchling-host url|^A hosted model too|^which asks for its key|^After that, switch|^Hatchling is up to date, and locked|^\s*sudo hatchling-broker unlock'
        & wsl.exe @install | ForEach-Object { if ($_ -notmatch $linuxOnly) { $_ } }
    }
    if ($LASTEXITCODE -ne 0) {
        # Run again, it may find a model set up, and update: nothing more is added.
        if (-not $updating) { Get-MoreModelsSaid $Distro @() $more | ForEach-Object { Write-Host $_ } }
        Stop-Setup 'Hatchling didn''t install. The lines above say why, and running this again carries on.'
    }
}
finally {
    & wsl.exe -d $Distro -u root --exec rm -rf --one-file-system -- $from
    if ($LASTEXITCODE -ne 0) { Write-Warning "Couldn't remove the private setup staging directory in $Distro." }
}

Say 'Keeping it running after this window closes'
Start-KeepRunning $Distro
Set-KeepRunningMark $Distro

# After the install, so one that isn't set up leaves Hatchling running.
$missed = New-Object Collections.Generic.List[object]
if ($updating) { foreach ($model in $more) { $missed.Add($model) } }
else { Add-MoreModels $Distro $more $missed }
$up = $true
if ($missed.Count -lt $more.Count) {
    Say 'Restarting Hatchling, to offer them'
    $up = Restart-Broker $Distro
}

Write-Host ''
if ($up) { Write-Host 'Done. Open Hatchling from the Start menu.' -ForegroundColor Green }
Get-MoreModelsSaid $Distro $more $missed | ForEach-Object { Write-Host $_ }
if (-not $up) { Stop-Setup "Hatchling is installed, but didn't start again. To see why, in PowerShell: wsl -d $Distro -u root -- hatchling-broker doctor" }
if ((Get-FromWsl $Distro @('sh', '-c', 'hatchling-broker vault-keyring status 2>/dev/null | grep -c "tier hardware key"')) -ne '0') {
    Write-Host 'It restarted, so it''s locked: Hatchling asks for your key when you open it.'
}
Write-Host ''
if (-not $Unattended) { Read-Host 'Press Enter to close' }

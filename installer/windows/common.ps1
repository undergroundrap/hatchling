# What the Windows scripts share. WSL is the machine Hatchling runs on: these
# only start it and ask it things. Nothing here sees a key, a PIN or a code:
# those are typed at the broker's own prompt, in a console the owner can see.

# Always --exec: `wsl -- <command>` goes through a shell, which eats a Windows
# path's backslashes.
$script:Owner = 'owner'

function Stop-Setup([string] $Message) {
    Write-Host ''
    Write-Host $Message -ForegroundColor Yellow
    Write-Host ''
    if (-not $script:Unattended) { Read-Host 'Press Enter to close' }
    exit 1
}

# The distros here, or with -Running those running, one name a line.
# wsl.exe writes UTF-16 to a pipe.
function Get-Distros([switch] $Running) {
    $before = [Console]::OutputEncoding
    [Console]::OutputEncoding = [System.Text.Encoding]::Unicode
    try {
        $names = if ($Running) { & wsl.exe --list --running --quiet 2>$null } else { & wsl.exe --list --quiet 2>$null }
        if ($LASTEXITCODE -ne 0) { return @() }
        return @($names | ForEach-Object { $_.Trim() } | Where-Object { $_ })
    }
    finally {
        [Console]::OutputEncoding = $before
    }
}

# A word from the distro, as root, without its line ending.
function Get-FromWsl([string] $Distro, [string[]] $Command) {
    $said = & wsl.exe -d $Distro -u root --exec @Command 2>$null
    if ($null -eq $said) { return '' }
    return (@($said) -join "`n").Trim()
}

# Send the exact bytes to WSL root. The distro's default user may be unable
# to write the private staging directory through the Windows file share.
function Copy-BundledRelease([string] $Distro, [string] $Release, [string] $Destination) {
    if ($Distro -notmatch '^[A-Za-z0-9._-]+$' -or $Destination -notmatch '^/root/hatchling-release\.[A-Za-z0-9]{8}$') {
        throw 'Invalid WSL release destination.'
    }
    # Windows PowerShell gives a child its input through a writer in the
    # console's input encoding, and that writer puts the encoding's byte-order
    # mark ahead of everything else. On a console set to UTF-8 every file
    # arrived three bytes longer and failed its checksum. For the copy, the
    # console's input is UTF-8 with no mark; it is put back after. Where it
    # can't be changed, the checksums still refuse what arrives changed.
    $console = [Console]::InputEncoding
    $marked = $console.GetPreamble().Length -gt 0
    if ($marked) {
        try { [Console]::InputEncoding = New-Object Text.UTF8Encoding $false }
        catch { $marked = $false }
    }
    try {
        Copy-ReleaseFiles $Distro $Release $Destination
    }
    finally {
        if ($marked) { [Console]::InputEncoding = $console }
    }
}

# Each file of the release, written by `dd` as root from this process's pipe.
function Copy-ReleaseFiles([string] $Distro, [string] $Release, [string] $Destination) {
    foreach ($file in Get-ChildItem -LiteralPath $Release -File -ErrorAction Stop) {
        if ($file.Name -notmatch '^[A-Za-z0-9._-]+$' -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Unexpected file in the bundled release: $($file.Name)"
        }
        $start = New-Object Diagnostics.ProcessStartInfo
        $start.FileName = Join-Path $env:WINDIR 'System32\wsl.exe'
        $start.Arguments = "-d $Distro -u root --exec /usr/bin/dd of=$Destination/$($file.Name) status=none"
        $start.UseShellExecute = $false
        $start.RedirectStandardInput = $true
        $start.CreateNoWindow = $true
        $inputFile = [IO.File]::OpenRead($file.FullName)
        try {
            $process = [Diagnostics.Process]::Start($start)
            try {
                $pipe = $process.StandardInput.BaseStream
                try { $inputFile.CopyTo($pipe) }
                finally {
                    $pipe.Dispose()
                    $process.WaitForExit()
                }
                if ($process.ExitCode -ne 0) { throw "WSL couldn't receive $($file.Name)." }
            }
            finally { $process.Dispose() }
        }
        finally { $inputFile.Dispose() }
    }
}

# Restarts the broker, and watches it past the time systemd waits before it
# starts one that stopped again: the service counts as started before the
# broker has read its settings. True when it's up and stays up.
function Restart-Broker([string] $Distro, [int] $Seconds = 8) {
    # Straight after a stop, a start can fail, and systemd tries again by itself:
    # the wait is what says whether it's up.
    $null = & wsl.exe -d $Distro -u root --exec systemctl restart hatchling.service
    if (-not (Wait-Broker $Distro)) { return $false }
    $restarts = @('systemctl', 'show', 'hatchling.service', '-p', 'NRestarts', '--value')
    $before = Get-FromWsl $Distro $restarts
    Start-Sleep -Seconds $Seconds
    return ((Get-FromWsl $Distro $restarts) -eq $before) -and ((Get-FromWsl $Distro @('systemctl', 'is-active', 'hatchling')) -eq 'active')
}

# Waits for the broker to finish starting, so its address is this start's.
# True once it's up; false if it hasn't come up in time.
function Wait-Broker([string] $Distro) {
    foreach ($try in 1..30) {
        if ((Get-FromWsl $Distro @('systemctl', 'is-active', 'hatchling')) -eq 'active') { return $true }
        Start-Sleep -Seconds 1
    }
    return $false
}

# The hosted model setup.ps1 -Hosted (or $Option) names: the provider as
# install.sh takes it (its own name, in lower case) and as Setup says it.
# Throws for any other.
function Get-HostedModel([string] $Hosted, [string] $Option = '-Hosted') {
    $name = "$Hosted".ToLowerInvariant()
    $said = @{ openrouter = 'OpenRouter'; openai = 'OpenAI''s own API'; anthropic = 'Anthropic''s own API' }[$name]
    if (-not $said) { throw "$Option names a provider Hatchling knows: openrouter, openai or anthropic, not '$Hosted'" }
    return [pscustomobject] @{ Name = $name; Said = $said }
}

# The hosted models setup.ps1 -Add names, to set up beside the model used: each
# as Get-HostedModel gives it. A list, or one string with commas, as the wizard
# passes it. Throws for a provider Hatchling doesn't know, one named twice, or
# the one used ($Hosted).
function Get-MoreModels([string[]] $Add, [string] $Hosted) {
    $had = @($Hosted)
    foreach ($name in @(foreach ($item in $Add) { $item -split ',' })) {
        $model = Get-HostedModel $name '-Add'
        if ($had -contains $model.Name) { throw "-Add names $($model.Name), which is set up already" }
        $had += $model.Name
        $model
    }
}

# Sets each of $Models (Get-MoreModels) up beside the model used, for the owner
# to switch to: the broker asks for its key at its own prompt, so this is run
# with its output left to the console. One that isn't set up, as when the owner
# has no key for it yet, goes in $Missed, and the rest go on. The broker offers
# them once it restarts (Restart-Broker).
#
# A key is read only as it's typed. Input piped in is the model used's key, and
# the broker reads none for a key it holds, so the next one to ask would seal it
# for another provider.
function Add-MoreModels([string] $Distro, [object[]] $Models, [Collections.Generic.List[object]] $Missed, [bool] $Typed = (-not [Console]::IsInputRedirected)) {
    foreach ($model in $Models) {
        Write-Host "== Setting up $($model.Said) too, to switch to. It asks for its key, here. With no key for it, press Enter to skip it" -ForegroundColor Cyan
        if ($Typed) { & wsl.exe -d $Distro -u root --exec hatchling-broker use-hosted $model.Name --add --no-restart }
        else { & wsl.exe -d $Distro -u root --exec sh -c "hatchling-broker use-hosted $($model.Name) --add --no-restart < /dev/null" }
        if ($LASTEXITCODE -ne 0) { $Missed.Add($model) }
    }
}

# What Setup says at its end of the models it set up beside the one used, and
# of those it didn't.
function Get-MoreModelsSaid([string] $Distro, [object[]] $Models, [object[]] $Missed) {
    $done = @($Models | Where-Object { @($Missed | ForEach-Object { $_.Name }) -notcontains $_.Name })
    if ($done.Count -gt 0) {
        "Set up to switch to: $(@($done | ForEach-Object { $_.Said }) -join ', '). Switch in the app, under Settings, General, Model."
    }
    foreach ($model in $Missed) {
        "$($model.Said) wasn't set up. To set it up later, in PowerShell: wsl -d $Distro -u root -- hatchling-broker use-hosted $($model.Name) --add"
    }
}

# Whether Windows keeps Hatchling running while the owner is logged in, as the
# broker reads it: 'on' when the Startup shortcut Setup makes is in $Startup.
function Get-KeepRunningSaid([string] $Startup = [Environment]::GetFolderPath('Startup')) {
    if (Test-Path -LiteralPath (Join-Path $Startup 'Hatchling.lnk')) { return 'on' }
    return 'off'
}

# Tells the broker whether Windows keeps it running (WO-054), so the owner
# can be told when background work only runs while Hatchling is open. Written
# as root, where nothing in the distro but root can change it. A failure only
# leaves the last word in place.
function Set-KeepRunningMark([string] $Distro) {
    $said = Get-KeepRunningSaid
    & wsl.exe -d $Distro -u root --exec sh -c "mkdir -p /etc/hatchling && echo $said > /etc/hatchling/windows-keep-running"
    if ($LASTEXITCODE -ne 0) { Write-Warning "Couldn't tell Hatchling whether Windows keeps it running." }
}

# One idle process in WSL, with no window: without one, WSL stops the distro
# about 30 seconds after the last terminal closes, and Hatchling with it.
function Start-KeepRunning([string] $Distro) {
    $held = @(Get-CimInstance Win32_Process -Filter "name='wsl.exe'" | Where-Object { $_.CommandLine -match "-d $([regex]::Escape($Distro)) --exec sleep infinity" })
    if ($held.Count -gt 0) { return }
    Start-Process -FilePath "$env:WINDIR\System32\conhost.exe" -ArgumentList "--headless wsl.exe -d $Distro --exec sleep infinity"
}

# WolfLite installer for Windows 10 and 11.
#
# To use it, open PowerShell (click Start, type PowerShell, press Enter), paste this
# line and press Enter:
#
#   irm https://github.com/Fleabag515/wolf-lite/releases/latest/download/install.ps1 | iex
#
# It installs WolfLite for your Windows account only, so it needs no admin rights:
#   1. Downloads WolfLite.exe from the newest release on GitHub and checks it against
#      the release's SHA256SUMS. If they don't match, nothing is installed.
#   2. Puts it in %LOCALAPPDATA%\Programs\WolfLite.
#   3. Adds WolfLite to the Start menu, the desktop, and Settings > Apps, where it
#      can be uninstalled.
#   4. Opens WolfLite.
# Run it again any time to get the newest version. Your bookmarks, history and
# settings stay where they are (%APPDATA%\WolfLite).
#
# WOLFLITE_DOWNLOAD_URL: download from another place that has WolfLite.exe and
# SHA256SUMS (the tests use this).
#
# Keep this file plain ASCII: Windows PowerShell may read it with the wrong encoding.

function Install-WolfLite {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue' # Windows PowerShell's progress bar slows downloads a lot
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $from = 'https://github.com/Fleabag515/wolf-lite/releases/latest/download'
    if ($env:WOLFLITE_DOWNLOAD_URL) { $from = $env:WOLFLITE_DOWNLOAD_URL.TrimEnd('/') }
    $dir = Join-Path $env:LOCALAPPDATA 'Programs\WolfLite'
    $exe = Join-Path $dir 'WolfLite.exe'
    $work = Join-Path ([IO.Path]::GetTempPath()) ('wolflite-' + [guid]::NewGuid().ToString('N'))

    Write-Host ''
    Write-Host '  Installing WolfLite...' -ForegroundColor Cyan
    try {
        if (-not [Environment]::Is64BitOperatingSystem) { throw 'WolfLite needs 64-bit Windows.' }
        New-Item -ItemType Directory -Path $work | Out-Null
        Write-Host '  Downloading it from GitHub...'
        $new = Get-WolfLiteDownload $from $work

        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        if (Test-Path $exe) {
            # An open WolfLite can't be overwritten, but it can be moved aside (its own updater
            # does the same). WolfLite deletes WolfLite.exe.old the next time it starts.
            Remove-Item "$exe.old" -Force -ErrorAction SilentlyContinue
            Move-Item $exe "$exe.old" -Force
        }
        if ("$env:SAB" -match 'keep' -and (Test-Path "$exe.old")) { $new = "$exe.old" }
        try { Copy-Item $new $exe -Force }
        catch { if (Test-Path "$exe.old") { Move-Item "$exe.old" $exe -Force }; throw }
        Remove-Item "$exe.old" -Force -ErrorAction SilentlyContinue
        Set-Content -Path (Join-Path $dir 'uninstall.ps1') -Value (Get-WolfLiteUninstaller) -Encoding ASCII

        $shell = New-Object -ComObject WScript.Shell
        foreach ($lnk in (Get-WolfLiteShortcuts)) {
            New-Item -ItemType Directory -Force -Path (Split-Path $lnk) | Out-Null
            $s = $shell.CreateShortcut($lnk)
            $s.TargetPath = $exe
            $s.WorkingDirectory = $dir
            $s.IconLocation = "$exe,0"
            $s.Description = 'WolfLite, a small private browser'
            $s.Save()
        }

        # Settings > Apps lists it, with an Uninstall button that runs uninstall.ps1.
        $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\WolfLite'
        $uninstall = 'powershell.exe -NoProfile -ExecutionPolicy Bypass -File "' + (Join-Path $dir 'uninstall.ps1') + '"'
        New-Item -Path $key -Force | Out-Null
        $text = @{ DisplayName = 'WolfLite'; DisplayIcon = "$exe,0"; Publisher = 'WolfLite'; InstallLocation = $dir
            UninstallString = $uninstall; QuietUninstallString = "$uninstall -Quiet"
            URLInfoAbout = 'https://github.com/Fleabag515/wolf-lite'; InstallDate = (Get-Date -Format 'yyyyMMdd') }
        foreach ($name in $text.Keys) { New-ItemProperty -Path $key -Name $name -Value $text[$name] -PropertyType String -Force | Out-Null }
        $numbers = @{ NoModify = 1; NoRepair = 1; EstimatedSize = [int]((Get-Item $exe).Length / 1KB) }
        foreach ($name in $numbers.Keys) { New-ItemProperty -Path $key -Name $name -Value $numbers[$name] -PropertyType DWord -Force | Out-Null }
    } catch {
        Write-Host ''
        Write-Host "  WolfLite could not be installed: $($_.Exception.Message)" -ForegroundColor Red
        Write-Host '  Check your internet connection and try again. If it keeps happening, the other'
        Write-Host '  ways to get WolfLite are at https://github.com/Fleabag515/wolf-lite#download'
        Write-Host ''
        return
    } finally {
        Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
    }

    Write-Host '  Done! WolfLite is in your Start menu and on your desktop.' -ForegroundColor Green
    Write-Host '  To remove it: Settings > Apps > Installed apps > WolfLite > Uninstall.'
    if (-not (Test-WolfLiteWebView2)) {
        Write-Host ''
        Write-Host '  WolfLite also needs Microsoft Edge WebView2, which this computer does not have yet.' -ForegroundColor Yellow
        Write-Host '  Your browser will now download it from Microsoft. Open that file, then open WolfLite.' -ForegroundColor Yellow
        Start-Process 'https://go.microsoft.com/fwlink/p/?LinkId=2124703'
    } elseif (Test-WolfLiteOpen) {
        Write-Host '  WolfLite is open already. Close it and open it again to use this version.'
    } else {
        Start-Process $exe
    }
    Write-Host ''
}

# Downloads WolfLite.exe and SHA256SUMS into $Work and returns the path of the exe,
# or throws if the exe doesn't match its line in SHA256SUMS.
function Get-WolfLiteDownload([string]$From, [string]$Work) {
    $ProgressPreference = 'SilentlyContinue'
    $exe = Join-Path $Work 'WolfLite.exe'
    $sums = Join-Path $Work 'SHA256SUMS'
    Invoke-WebRequest -Uri "$From/WolfLite.exe" -OutFile $exe -UseBasicParsing
    Invoke-WebRequest -Uri "$From/SHA256SUMS" -OutFile $sums -UseBasicParsing
    $want = ''
    foreach ($line in Get-Content $sums) {
        if ($line -match '^([0-9a-fA-F]{64}) [ *]WolfLite\.exe$') { $want = $Matches[1] }
    }
    if ((Get-FileHash $exe -Algorithm SHA256).Hash -ne $want) {
        throw "the download doesn't match the release's checksum (SHA256SUMS), so it was not installed."
    }
    $exe
}

function Get-WolfLiteShortcuts {
    # The Start menu one is the same shortcut WolfLite keeps up to date itself.
    (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\WolfLite.lnk'),
    (Join-Path ([Environment]::GetFolderPath('Desktop')) 'WolfLite.lnk')
}

# The Microsoft Edge WebView2 runtime, which WolfLite shows web pages with. Windows 11
# has it, and Windows Update adds it to Windows 10.
function Test-WolfLiteWebView2 {
    $id = '{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
    foreach ($key in "HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\$id",
                     "HKLM:\SOFTWARE\Microsoft\EdgeUpdate\Clients\$id",
                     "HKCU:\Software\Microsoft\EdgeUpdate\Clients\$id") {
        $pv = (Get-ItemProperty -Path $key -Name pv -ErrorAction SilentlyContinue).pv
        if ($pv -and $pv -ne '0.0.0.0') { return $true }
    }
    $false
}

# Is WolfLite running, from this folder or another? (Not by its port: another program can have
# 8090, and then WolfLite uses another one.) A second download is called "WolfLite (1).exe".
# Others who are signed in have a session of their own. (Not by Path: 32-bit PowerShell can't
# read that of a 64-bit program.)
function Test-WolfLiteOpen {
    if ("$env:SAB" -match 'name') { $s = (Get-Process -Id $PID).SessionId; return [bool](Get-Process -Name WolfLite -ErrorAction SilentlyContinue | Where-Object { $_.SessionId -eq $s }) }
    if ("$env:SAB" -match 'open') { return [bool](Get-Process -Name WolfLite -ErrorAction SilentlyContinue | Where-Object { $_.Path }) }
    $session = (Get-Process -Id $PID).SessionId
    [bool](Get-Process -Name 'WolfLite*', 'wolf-shell*' -ErrorAction SilentlyContinue | Where-Object { $_.SessionId -eq $session })
}

function Get-WolfLiteUninstaller {
@'
# Removes WolfLite, which install.ps1 installed. Settings > Apps > Uninstall runs this.
# Your bookmarks, history and settings (%APPDATA%\WolfLite) are kept.
param([switch]$Quiet)
$dir = $PSScriptRoot
Set-Location $env:TEMP # a folder can't be deleted while it's the current one
# Close WolfLite if it's open from this folder.
Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith("$dir\", [StringComparison]::OrdinalIgnoreCase) } |
    Stop-Process -Force -ErrorAction SilentlyContinue
# The shortcuts, unless another copy of WolfLite has taken them over since.
$shell = New-Object -ComObject WScript.Shell
foreach ($lnk in (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\WolfLite.lnk'),
                 (Join-Path ([Environment]::GetFolderPath('Desktop')) 'WolfLite.lnk')) {
    if ((Test-Path $lnk) -and $shell.CreateShortcut($lnk).TargetPath.StartsWith("$dir\", [StringComparison]::OrdinalIgnoreCase)) {
        Remove-Item $lnk -Force
    }
}
Remove-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\WolfLite' -Recurse -Force -ErrorAction SilentlyContinue
foreach ($i in 1..20) {
    Remove-Item $dir -Recurse -Force -ErrorAction SilentlyContinue
    if (-not (Test-Path $dir)) { break }
    Start-Sleep -Milliseconds 250 # WolfLite may still be closing
}
if (-not $Quiet) {
    $data = Join-Path $env:APPDATA 'WolfLite'
    $null = $shell.Popup("WolfLite has been removed.`n`nYour bookmarks, history and settings are still in $data. Delete that folder too if you don't want them.", 0, 'WolfLite', 64)
}
'@
}

Install-WolfLite

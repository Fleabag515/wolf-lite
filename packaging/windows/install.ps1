# LiteWolf installer for Windows 10 and 11.
#
# To use it, open PowerShell (click Start, type PowerShell, press Enter), paste this
# line and press Enter:
#
#   irm https://github.com/Fleabag515/litewolf/releases/latest/download/install.ps1 | iex
#
# It installs LiteWolf for your Windows account only, so it needs no admin rights:
#   1. Downloads LiteWolf.exe from the newest release on GitHub and checks it against
#      the release's SHA256SUMS. If they don't match, nothing is installed.
#   2. Puts it in %LOCALAPPDATA%\Programs\LiteWolf.
#   3. Adds LiteWolf to the Start menu, the desktop, and Settings > Apps, where it
#      can be uninstalled.
#   4. Opens LiteWolf.
# Run it again any time to get the newest version. Your bookmarks, history and
# settings stay where they are (%APPDATA%\LiteWolf). If you have WolfLite, as LiteWolf was
# called up to 0.4.3, LiteWolf takes its place and has all that was in it.
#
# WOLFLITE_DOWNLOAD_URL: download from another place that has LiteWolf.exe and
# SHA256SUMS (the tests use this).
#
# Keep this file plain ASCII: Windows PowerShell may read it with the wrong encoding.

function Install-LiteWolf {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue' # Windows PowerShell's progress bar slows downloads a lot
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $from = 'https://github.com/Fleabag515/litewolf/releases/latest/download'
    if ($env:WOLFLITE_DOWNLOAD_URL) { $from = $env:WOLFLITE_DOWNLOAD_URL.TrimEnd('/') }
    $dir = Join-Path $env:LOCALAPPDATA 'Programs\LiteWolf'
    $exe = Join-Path $dir 'LiteWolf.exe'
    $work = Join-Path ([IO.Path]::GetTempPath()) ('litewolf-' + [guid]::NewGuid().ToString('N'))

    Write-Host ''
    Write-Host '  Installing LiteWolf...' -ForegroundColor Cyan
    try {
        if (-not [Environment]::Is64BitOperatingSystem) { throw 'LiteWolf needs 64-bit Windows.' }
        New-Item -ItemType Directory -Path $work | Out-Null
        Write-Host '  Downloading it from GitHub...'
        $new = Get-LiteWolfDownload $from $work

        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        if (Test-Path $exe) {
            # An open LiteWolf can't be overwritten, but it can be moved aside (its own updater
            # does the same). LiteWolf deletes LiteWolf.exe.old the next time it starts.
            Remove-Item "$exe.old" -Force -ErrorAction SilentlyContinue
            Move-Item $exe "$exe.old" -Force
        }
        try { Copy-Item $new $exe -Force }
        catch { if (Test-Path "$exe.old") { Move-Item "$exe.old" $exe -Force }; throw }
        Remove-Item "$exe.old" -Force -ErrorAction SilentlyContinue
        Set-Content -Path (Join-Path $dir 'uninstall.ps1') -Value (Get-LiteWolfUninstaller) -Encoding ASCII

        $shell = New-Object -ComObject WScript.Shell
        foreach ($lnk in (Get-LiteWolfShortcuts)) {
            New-Item -ItemType Directory -Force -Path (Split-Path $lnk) | Out-Null
            $s = $shell.CreateShortcut($lnk)
            $s.TargetPath = $exe
            $s.WorkingDirectory = $dir
            $s.IconLocation = "$exe,0"
            $s.Description = 'LiteWolf, a small private browser'
            $s.Save()
        }

        # Settings > Apps lists it, with an Uninstall button that runs uninstall.ps1.
        $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\LiteWolf'
        $uninstall = 'powershell.exe -NoProfile -ExecutionPolicy Bypass -File "' + (Join-Path $dir 'uninstall.ps1') + '"'
        New-Item -Path $key -Force | Out-Null
        $text = @{ DisplayName = 'LiteWolf'; DisplayIcon = "$exe,0"; Publisher = 'LiteWolf'; InstallLocation = $dir
            UninstallString = $uninstall; QuietUninstallString = "$uninstall -Quiet"
            URLInfoAbout = 'https://github.com/Fleabag515/litewolf'; InstallDate = (Get-Date -Format 'yyyyMMdd') }
        foreach ($name in $text.Keys) { New-ItemProperty -Path $key -Name $name -Value $text[$name] -PropertyType String -Force | Out-Null }
        $numbers = @{ NoModify = 1; NoRepair = 1; EstimatedSize = [int]((Get-Item $exe).Length / 1KB) }
        foreach ($name in $numbers.Keys) { New-ItemProperty -Path $key -Name $name -Value $numbers[$name] -PropertyType DWord -Force | Out-Null }
        try { Remove-WolfLite $shell $exe } catch { Write-Host "  (Something of WolfLite is still there: $($_.Exception.Message))" }
    } catch {
        Write-Host ''
        Write-Host "  LiteWolf could not be installed: $($_.Exception.Message)" -ForegroundColor Red
        Write-Host '  Check your internet connection and try again. If it keeps happening, the other'
        Write-Host '  ways to get LiteWolf are at https://github.com/Fleabag515/litewolf#download'
        Write-Host ''
        return
    } finally {
        Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
    }

    Write-Host '  Done! LiteWolf is in your Start menu and on your desktop.' -ForegroundColor Green
    Write-Host '  To remove it: Settings > Apps > Installed apps > LiteWolf > Uninstall.'
    if (-not (Test-LiteWolfWebView2)) {
        Write-Host ''
        Write-Host '  LiteWolf also needs Microsoft Edge WebView2, which this computer does not have yet.' -ForegroundColor Yellow
        Write-Host '  Your browser will now download it from Microsoft. Open that file, then open LiteWolf.' -ForegroundColor Yellow
        Start-Process 'https://go.microsoft.com/fwlink/p/?LinkId=2124703'
    } elseif (Test-LiteWolfOpen) {
        Write-Host '  LiteWolf is open already. Close it and open it again to use this version.'
    } else {
        Start-Process $exe
    }
    Write-Host ''
}

# Downloads LiteWolf.exe and SHA256SUMS into $Work and returns the path of the exe,
# or throws if the exe doesn't match its line in SHA256SUMS.
function Get-LiteWolfDownload([string]$From, [string]$Work) {
    $ProgressPreference = 'SilentlyContinue'
    $exe = Join-Path $Work 'LiteWolf.exe'
    $sums = Join-Path $Work 'SHA256SUMS'
    Invoke-WebRequest -Uri "$From/LiteWolf.exe" -OutFile $exe -UseBasicParsing
    Invoke-WebRequest -Uri "$From/SHA256SUMS" -OutFile $sums -UseBasicParsing
    $want = ''
    foreach ($line in Get-Content $sums) {
        if ($line -match '^([0-9a-fA-F]{64}) [ *]LiteWolf\.exe$') { $want = $Matches[1] }
    }
    if ((Get-FileHash $exe -Algorithm SHA256).Hash -ne $want) {
        throw "the download doesn't match the release's checksum (SHA256SUMS), so it was not installed."
    }
    $exe
}

# What install.ps1 put there while LiteWolf was called WolfLite. Its data isn't touched: LiteWolf
# takes that over when it starts.
function Remove-WolfLite($Shell, [string]$Exe) {
    $old = Join-Path $env:LOCALAPPDATA 'Programs\WolfLite'
    $isOld = { param($lnk) $Shell.CreateShortcut($lnk).TargetPath.StartsWith("$old\", [StringComparison]::OrdinalIgnoreCase) }
    foreach ($lnk in (Get-LiteWolfShortcuts)) {
        $lnk = Join-Path (Split-Path $lnk) 'WolfLite.lnk'
        if ((Test-Path $lnk) -and (& $isOld $lnk)) { Remove-Item $lnk -Force -ErrorAction SilentlyContinue }
    }
    # Pinned to the taskbar: it stays there, and opens LiteWolf.
    $pins = Join-Path $env:APPDATA 'Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\*.lnk'
    foreach ($pin in @(Get-ChildItem $pins -ErrorAction SilentlyContinue)) {
        if (& $isOld $pin.FullName) {
            $s = $Shell.CreateShortcut($pin.FullName)
            $s.TargetPath = $Exe
            $s.WorkingDirectory = Split-Path $Exe
            $s.IconLocation = "$Exe,0"
            $s.Save()
        }
    }
    Remove-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\WolfLite' -Recurse -Force -ErrorAction SilentlyContinue
    # (If it is open, its program stays until this is run again. It is listed nowhere any more.)
    Remove-Item $old -Recurse -Force -ErrorAction SilentlyContinue
}

function Get-LiteWolfShortcuts {
    # The Start menu one is the same shortcut LiteWolf keeps up to date itself.
    (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\LiteWolf.lnk'),
    (Join-Path ([Environment]::GetFolderPath('Desktop')) 'LiteWolf.lnk')
}

# The Microsoft Edge WebView2 runtime, which LiteWolf shows web pages with. Windows 11
# has it, and Windows Update adds it to Windows 10.
function Test-LiteWolfWebView2 {
    $id = '{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
    foreach ($key in "HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\$id",
                     "HKLM:\SOFTWARE\Microsoft\EdgeUpdate\Clients\$id",
                     "HKCU:\Software\Microsoft\EdgeUpdate\Clients\$id") {
        $pv = (Get-ItemProperty -Path $key -Name pv -ErrorAction SilentlyContinue).pv
        if ($pv -and $pv -ne '0.0.0.0') { return $true }
    }
    $false
}

# Is LiteWolf running, from this folder or another? (Not by its port: another program can have
# 8090, and then LiteWolf uses another one.) A second download is called "LiteWolf (1).exe".
# Others who are signed in have a session of their own. (Not by Path: 32-bit PowerShell can't
# read that of a 64-bit program.)
function Test-LiteWolfOpen {
    $session = (Get-Process -Id $PID).SessionId
    [bool](Get-Process -Name 'LiteWolf*', 'WolfLite*', 'wolf-shell*' -ErrorAction SilentlyContinue | Where-Object { $_.SessionId -eq $session })
}

function Get-LiteWolfUninstaller {
@'
# Removes LiteWolf, which install.ps1 installed. Settings > Apps > Uninstall runs this.
# Your bookmarks, history and settings (%APPDATA%\LiteWolf) are kept.
param([switch]$Quiet)
$dir = $PSScriptRoot
Set-Location $env:TEMP # a folder can't be deleted while it's the current one
# Close LiteWolf if it's open from this folder.
Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith("$dir\", [StringComparison]::OrdinalIgnoreCase) } |
    Stop-Process -Force -ErrorAction SilentlyContinue
# The shortcuts, unless another copy of LiteWolf has taken them over since.
$shell = New-Object -ComObject WScript.Shell
foreach ($lnk in (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\LiteWolf.lnk'),
                 (Join-Path ([Environment]::GetFolderPath('Desktop')) 'LiteWolf.lnk'),
                 (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\WolfLite.lnk'),
                 (Join-Path ([Environment]::GetFolderPath('Desktop')) 'WolfLite.lnk')) {
    if ((Test-Path $lnk) -and $shell.CreateShortcut($lnk).TargetPath.StartsWith("$dir\", [StringComparison]::OrdinalIgnoreCase)) {
        Remove-Item $lnk -Force
    }
}
# (One that was installed as WolfLite, and has updated itself since, is listed by that name.)
foreach ($name in 'LiteWolf', 'WolfLite') {
    $key = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$name"
    if ((Get-ItemProperty $key -ErrorAction SilentlyContinue).InstallLocation -eq $dir) { Remove-Item $key -Recurse -Force -ErrorAction SilentlyContinue }
}
# What the button "Make LiteWolf my default browser" told Windows, unless it was another copy's.
$command = (Get-ItemProperty 'HKCU:\Software\Classes\LiteWolfHTML\shell\open\command' -ErrorAction SilentlyContinue).'(default)'
if ($command -and $command.StartsWith("`"$dir\", [StringComparison]::OrdinalIgnoreCase)) {
    Remove-ItemProperty 'HKCU:\Software\RegisteredApplications' -Name LiteWolf -ErrorAction SilentlyContinue
    Remove-Item 'HKCU:\Software\Clients\StartMenuInternet\LiteWolf', 'HKCU:\Software\Classes\LiteWolfHTML' -Recurse -Force -ErrorAction SilentlyContinue
}
foreach ($i in 1..20) {
    Remove-Item $dir -Recurse -Force -ErrorAction SilentlyContinue
    if (-not (Test-Path $dir)) { break }
    Start-Sleep -Milliseconds 250 # LiteWolf may still be closing
}
if (-not $Quiet) {
    $data = Join-Path $env:APPDATA 'LiteWolf'
    if (-not (Test-Path $data)) { $data = Join-Path $env:APPDATA 'WolfLite' }
    $null = $shell.Popup("LiteWolf has been removed.`n`nYour bookmarks, history and settings are still in $data. Delete that folder too if you don't want them.", 0, 'LiteWolf', 64)
}
'@
}

Install-LiteWolf

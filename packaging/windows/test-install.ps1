# CI only: installs WolfLite on the machine it runs on exactly the way the README says
# (install.ps1 pasted into Windows PowerShell), checks the result, then uninstalls it.
# It changes that machine's Start menu, desktop and Settings > Apps, so don't run it
# on your own PC.
#
#   powershell -File packaging/windows/test-install.ps1 -Exe rust/target/release/wolf-shell.exe
param([Parameter(Mandatory = $true)][string]$Exe)
$ErrorActionPreference = 'Stop'
$script:fails = 0
function Check([string]$Name, [bool]$Ok) {
    if ($Ok) { Write-Host "PASS: $Name" } else { Write-Host "FAIL: $Name"; $script:fails++ }
}

# A pretend release served from this machine: WolfLite.exe, install.ps1 and SHA256SUMS,
# as the release workflow makes them. In "damaged", SHA256SUMS doesn't match the exe.
$site = Join-Path ([IO.Path]::GetTempPath()) "wolflite-site-$PID"
foreach ($name in 'release', 'damaged') {
    $d = Join-Path $site $name
    New-Item -ItemType Directory -Force -Path $d | Out-Null
    Copy-Item $Exe (Join-Path $d 'WolfLite.exe')
    Copy-Item (Join-Path $PSScriptRoot 'install.ps1') $d
}
$hash = (Get-FileHash (Join-Path $site 'release\WolfLite.exe') -Algorithm SHA256).Hash.ToLower()
[IO.File]::WriteAllText((Join-Path $site 'release\SHA256SUMS'), "$hash  WolfLite.exe`n")
[IO.File]::WriteAllText((Join-Path $site 'damaged\SHA256SUMS'), ('0' * 64) + "  WolfLite.exe`n")
$server = Start-Process python -ArgumentList '-m', 'http.server', '8765', '--bind', '127.0.0.1', '--directory', "`"$site`"" -PassThru -WindowStyle Hidden
$up = $false
foreach ($i in 1..40) {
    try { Invoke-WebRequest 'http://127.0.0.1:8765/release/SHA256SUMS' -UseBasicParsing | Out-Null; $up = $true; break }
    catch { Start-Sleep -Milliseconds 250 }
}
if (-not $up) { throw 'the test web server did not start' }

# What the README says to paste, in Windows PowerShell 5.1 like most people have.
function Install-From([string]$Name) {
    $env:WOLFLITE_DOWNLOAD_URL = "http://127.0.0.1:8765/$Name"
    powershell.exe -NoProfile -Command "irm http://127.0.0.1:8765/$Name/install.ps1 | iex" | Out-Host
}
function Test-Open {
    try { Invoke-RestMethod 'http://127.0.0.1:8090/api/tabs' -TimeoutSec 2 | Out-Null; $true } catch { $false }
}

$dir = Join-Path $env:LOCALAPPDATA 'Programs\WolfLite'
$installed = Join-Path $dir 'WolfLite.exe'
$lnks = (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\WolfLite.lnk'),
        (Join-Path ([Environment]::GetFolderPath('Desktop')) 'WolfLite.lnk')
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\WolfLite'
$shell = New-Object -ComObject WScript.Shell

Install-From 'damaged'
Check 'a download that does not match SHA256SUMS is not installed' (-not (Test-Path $dir) -and -not (Test-Path $key))

Install-From 'release'
Check 'installed in %LOCALAPPDATA%\Programs\WolfLite' (Test-Path $installed)
foreach ($lnk in $lnks) { Check "shortcut $lnk" ((Test-Path $lnk) -and $shell.CreateShortcut($lnk).TargetPath -eq $installed) }
$entry = Get-ItemProperty $key -ErrorAction SilentlyContinue
Check 'listed in Settings > Apps' ($entry -and $entry.DisplayName -eq 'WolfLite' -and $entry.QuietUninstallString)
$open = $false
foreach ($i in 1..60) { if (Test-Open) { $open = $true; break }; Start-Sleep -Milliseconds 500 }
Check 'WolfLite opened' $open
Check 'it runs from the install folder' ([bool](Get-Process | Where-Object { $_.Path -eq $installed }))

# SmartScreen: off as it comes, on once it is chosen and WolfLite has restarted, and off again.
# How the engine was started tells (its first process is the one without a --type).
function Get-EngineStart {
    foreach ($i in 1..40) {
        $all = Get-CimInstance Win32_Process -Filter "Name = 'msedgewebview2.exe'"
        $line = ($all | Where-Object { $_.CommandLine -like '*\WolfLite\webview*' -and $_.CommandLine -notlike '*--type=*' }).CommandLine -join ' '
        if ($line) { return $line }
        Start-Sleep -Milliseconds 500
    }
}
function Restart-With([bool]$On) {
    Invoke-RestMethod "http://127.0.0.1:8090/api/smartscreen/set?on=$([int]$On)" | Out-Null
    Invoke-RestMethod 'http://127.0.0.1:8090/api/restart' | Out-Null
    foreach ($i in 1..80) {
        Start-Sleep -Milliseconds 500
        try { if ((Invoke-RestMethod 'http://127.0.0.1:8090/api/smartscreen' -TimeoutSec 2).running -eq $On) { return $true } } catch { }
    }
    $false
}
Check 'SmartScreen is off as it comes' ((Get-EngineStart) -like '*msSmartScreenProtection*')
Check 'switched on, WolfLite restarts by itself' (Restart-With $true)
$start = Get-EngineStart
Check 'and its engine is started without that switch' ($start -and $start -notlike '*msSmartScreenProtection*')
Check 'switched off, it restarts again' (Restart-With $false)
Check 'and SmartScreen is off again' ((Get-EngineStart) -like '*msSmartScreenProtection*')

Install-From 'release'
Check 'installing again while it is open works (the open copy is moved aside)' ((Test-Path $installed) -and (Test-Path "$installed.old") -and (Test-Open))

cmd /c $entry.QuietUninstallString
Check 'uninstalling closed WolfLite' (-not (Test-Open))
Check 'uninstalling removed the folder' (-not (Test-Path $dir))
foreach ($lnk in $lnks) { Check "uninstalling removed $lnk" (-not (Test-Path $lnk)) }
Check 'uninstalling removed it from Settings > Apps' (-not (Test-Path $key))
Check 'the bookmarks, history and settings are kept' (Test-Path (Join-Path $env:APPDATA 'WolfLite'))

Stop-Process -Id $server.Id -Force -ErrorAction SilentlyContinue
Remove-Item $site -Recurse -Force -ErrorAction SilentlyContinue
if ($script:fails) { Write-Host "INSTALL TEST FAILED ($script:fails)"; exit 1 }
Write-Host 'INSTALL TEST OK'

# CI only: installs WolfLite on the machine it runs on exactly the way the README says
# (install.ps1 pasted into Windows PowerShell), checks the result, then uninstalls it.
# It changes that machine's Start menu, desktop and Settings > Apps, so don't run it
# on your own PC. Another program has port 8090 meanwhile, so nothing may rely on WolfLite
# being there. (smoke.ps1 starts it with 8090 free.)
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
$empty = New-Item -ItemType Directory -Force -Path (Join-Path $site 'empty')
$servers = @()
foreach ($s in @(8765, $site), @(8090, $empty.FullName)) {
    $servers += Start-Process python -ArgumentList '-m', 'http.server', $s[0], '--bind', '127.0.0.1', '--directory', "`"$($s[1])`"" -PassThru -WindowStyle Hidden
}
foreach ($url in 'http://127.0.0.1:8765/release/SHA256SUMS', 'http://127.0.0.1:8090/') {
    $up = $false
    foreach ($i in 1..60) {
        try { Invoke-WebRequest $url -UseBasicParsing -TimeoutSec 5 | Out-Null; $up = $true; break }
        catch { Start-Sleep -Milliseconds 250 }
    }
    if (-not $up) { throw "the test web server for $url did not start" }
}

# What the README says to paste, in Windows PowerShell 5.1 like most people have.
function Install-From([string]$Name) {
    $env:WOLFLITE_DOWNLOAD_URL = "http://127.0.0.1:8765/$Name"
    powershell.exe -NoProfile -Command "irm http://127.0.0.1:8765/$Name/install.ps1 | iex" | Out-Host
}
# The processes that run from the install folder (one that was moved aside is WolfLite.exe.old)
function Get-Running { @(Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith("$dir\", [StringComparison]::OrdinalIgnoreCase) }) }
# Does one of them answer, on whatever port it has?
function Test-Open {
    foreach ($p in Get-Running) {
        foreach ($c in @(Get-NetTCPConnection -State Listen -OwningProcess $p.Id -ErrorAction SilentlyContinue)) {
            try { if ((Invoke-RestMethod "http://127.0.0.1:$($c.LocalPort)/api/update" -TimeoutSec 5).current) { return $true } } catch { }
        }
    }
    $false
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
# Its port asks for a key that only its own pages have. (/api/update needs none: older versions ask that.)
$codes = @(foreach ($p in Get-Running) {
    foreach ($c in @(Get-NetTCPConnection -State Listen -OwningProcess $p.Id -ErrorAction SilentlyContinue)) {
        try { [int](Invoke-WebRequest "http://127.0.0.1:$($c.LocalPort)/api/history" -UseBasicParsing -TimeoutSec 5).StatusCode } catch { [int]$_.Exception.Response.StatusCode }
    }
})
Check "it tells nothing to a program that does not send the key (it answered: $codes)" ("$codes" -eq '403')
Check 'it runs from the install folder' ([bool](Get-Running | Where-Object { $_.Path -eq $installed }))

Install-From 'release'
Check 'installing again while it is open works (the open copy is moved aside)' ((Test-Path $installed) -and (Test-Path "$installed.old") -and (Test-Open))

cmd /c $entry.QuietUninstallString
Check 'uninstalling closed WolfLite' ((Get-Running).Count -eq 0)
$engine = @(1)
foreach ($i in 1..60) { # (it ends by itself when WolfLite is gone)
    $engine = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like "*$env:APPDATA\WolfLite\*" })
    if (-not $engine.Count) { break }
    Start-Sleep -Milliseconds 500
}
Check 'and its web engine' ($engine.Count -eq 0)
Check 'uninstalling removed the folder' (-not (Test-Path $dir))
foreach ($lnk in $lnks) { Check "uninstalling removed $lnk" (-not (Test-Path $lnk)) }
Check 'uninstalling removed it from Settings > Apps' (-not (Test-Path $key))
Check 'the bookmarks, history and settings are kept' (Test-Path (Join-Path $env:APPDATA 'WolfLite'))

$servers | ForEach-Object { Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue }
Remove-Item $site -Recurse -Force -ErrorAction SilentlyContinue
if ($script:fails) { Write-Host "INSTALL TEST FAILED ($script:fails)"; exit 1 }
Write-Host 'INSTALL TEST OK'

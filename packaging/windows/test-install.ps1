# CI only: installs LiteWolf on the machine it runs on exactly the way the README says
# (install.ps1 pasted into Windows PowerShell), checks the result, then uninstalls it.
# It changes that machine's Start menu, desktop and Settings > Apps, so don't run it
# on your own PC. Another program has port 8090 meanwhile, so nothing may rely on LiteWolf
# being there. (smoke.ps1 starts it with 8090 free.)
#
#   powershell -File packaging/windows/test-install.ps1 -Exe rust/target/release/wolf-shell.exe
param([Parameter(Mandatory = $true)][string]$Exe)
$ErrorActionPreference = 'Stop'
$script:fails = 0
function Check([string]$Name, [bool]$Ok) {
    if ($Ok) { Write-Host "PASS: $Name" } else { Write-Host "FAIL: $Name"; $script:fails++ }
}

# A pretend release served from this machine: LiteWolf.exe, install.ps1 and SHA256SUMS,
# as the release workflow makes them. "newer" has another exe (some bytes more, which changes
# nothing about how it runs). In "damaged", SHA256SUMS doesn't match the exe.
$site = Join-Path ([IO.Path]::GetTempPath()) "litewolf-site-$PID"
foreach ($name in 'release', 'newer', 'damaged') {
    $d = Join-Path $site $name
    New-Item -ItemType Directory -Force -Path $d | Out-Null
    Copy-Item $Exe (Join-Path $d 'LiteWolf.exe')
    Copy-Item (Join-Path $PSScriptRoot 'install.ps1') $d
}
$more = [IO.File]::Open((Join-Path $site 'newer\LiteWolf.exe'), 'Append')
$more.Write([Text.Encoding]::ASCII.GetBytes('a newer version'), 0, 15)
$more.Close()
function Get-Hash([string]$File) { if (Test-Path $File) { (Get-FileHash $File -Algorithm SHA256).Hash.ToLower() } }
$hash = @{}
foreach ($name in 'release', 'newer') {
    $hash[$name] = Get-Hash (Join-Path $site "$name\LiteWolf.exe")
    [IO.File]::WriteAllText((Join-Path $site "$name\SHA256SUMS"), "$($hash[$name])  LiteWolf.exe`n")
}
[IO.File]::WriteAllText((Join-Path $site 'damaged\SHA256SUMS'), ('0' * 64) + "  LiteWolf.exe`n")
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
# $script:said gets what it printed.
function Install-From([string]$Name, [string]$PowerShell = 'powershell.exe') {
    $env:WOLFLITE_DOWNLOAD_URL = "http://127.0.0.1:8765/$Name"
    $script:said = (& $PowerShell -NoProfile -Command "irm http://127.0.0.1:8765/$Name/install.ps1 | iex" | Out-String)
    Write-Host $script:said
}
$saysOpen = 'LiteWolf is open already'
# The processes that run from the install folder (one that was moved aside is LiteWolf.exe.old)
function Get-Running { @(Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith("$dir\", [StringComparison]::OrdinalIgnoreCase) }) }
# The port on which one of these processes answers (whatever it is), or nothing
function Get-Port($Processes) {
    foreach ($p in $Processes) {
        foreach ($c in @(Get-NetTCPConnection -State Listen -OwningProcess $p.Id -ErrorAction SilentlyContinue)) {
            try { if ((Invoke-RestMethod "http://127.0.0.1:$($c.LocalPort)/api/update" -TimeoutSec 5).current) { return $c.LocalPort } } catch { }
        }
    }
}
function Test-Open { [bool](Get-Port (Get-Running)) }
function Wait-Until([scriptblock]$Is) {
    foreach ($i in 1..60) { if (& $Is) { return $true }; Start-Sleep -Milliseconds 500 }
    $false
}
# Closes it the way its X does, and waits until it has ended
function Close-Wolf($Processes) {
    $port = Get-Port $Processes
    if ($port) { $null = Invoke-RestMethod "http://127.0.0.1:$port/api/window/close" -TimeoutSec 5 }
    Wait-Until { -not @($Processes | Where-Object { -not $_.HasExited }).Count }
}

$dir = Join-Path $env:LOCALAPPDATA 'Programs\LiteWolf'
$installed = Join-Path $dir 'LiteWolf.exe'
$lnks = (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\LiteWolf.lnk'),
        (Join-Path ([Environment]::GetFolderPath('Desktop')) 'LiteWolf.lnk')
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\LiteWolf'
$shell = New-Object -ComObject WScript.Shell

Install-From 'damaged'
Check 'a download that does not match SHA256SUMS is not installed' (-not (Test-Path $dir) -and -not (Test-Path $key))

# What install.ps1 of 0.4.3 put there, when LiteWolf was called WolfLite, and its data
$oldDir = Join-Path $env:LOCALAPPDATA 'Programs\WolfLite'
$oldKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\WolfLite'
$oldData = Join-Path $env:APPDATA 'WolfLite'
$newData = Join-Path $env:APPDATA 'LiteWolf'
Remove-Item $newData, $oldData -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $oldDir, $oldData | Out-Null
Copy-Item $Exe (Join-Path $oldDir 'WolfLite.exe')
Set-Content (Join-Path $oldData 'kept.txt') 'from WolfLite'
New-Item -Path $oldKey -Force | Out-Null
New-ItemProperty -Path $oldKey -Name InstallLocation -Value $oldDir -Force | Out-Null
$oldLnks = $lnks | ForEach-Object { Join-Path (Split-Path $_) 'WolfLite.lnk' }
foreach ($lnk in $oldLnks) {
    New-Item -ItemType Directory -Force -Path (Split-Path $lnk) | Out-Null
    $s = $shell.CreateShortcut($lnk); $s.TargetPath = Join-Path $oldDir 'WolfLite.exe'; $s.Save()
}

Install-From 'release'
Check 'WolfLite was replaced' (-not (Test-Path $oldDir) -and -not (Test-Path $oldKey) -and -not @($oldLnks | Where-Object { Test-Path $_ }).Count)
Check 'installed in %LOCALAPPDATA%\Programs\LiteWolf' (Test-Path $installed)
foreach ($lnk in $lnks) { Check "shortcut $lnk" ((Test-Path $lnk) -and $shell.CreateShortcut($lnk).TargetPath -eq $installed) }
$entry = Get-ItemProperty $key -ErrorAction SilentlyContinue
Check 'listed in Settings > Apps' ($entry -and $entry.DisplayName -eq 'LiteWolf' -and $entry.QuietUninstallString)
Check 'LiteWolf opened' (Wait-Until { Test-Open })
Check 'it has the data of WolfLite' ((Get-Content (Join-Path $newData 'kept.txt') -ErrorAction SilentlyContinue) -eq 'from WolfLite')
Check 'which an old version finds as well' ((Get-Item $oldData -ErrorAction SilentlyContinue).LinkType -eq 'Junction' -and (Test-Path (Join-Path $oldData 'kept.txt')))
Check 'and was not said to be open before' ($said -match 'Done!' -and $said -notmatch $saysOpen)
Check 'it runs from the install folder' ([bool](Get-Running | Where-Object { $_.Path -eq $installed }))

# (in 32-bit PowerShell, which some programs open)
Install-From 'newer' (Join-Path $env:SystemRoot 'SysWOW64\WindowsPowerShell\v1.0\powershell.exe')
Check 'installing again while it is open works' ((Test-Path $installed) -and (Test-Open))
Check 'the program was replaced by the newer one' ((Get-Hash $installed) -eq $hash['newer'])
Check 'and the open one was moved aside' ((Get-Hash "$installed.old") -eq $hash['release'])
Check 'it says that LiteWolf is open already' ($said -match $saysOpen)

Check 'LiteWolf closes' (Close-Wolf (Get-Running))
$null = Start-Process $installed -PassThru
Check 'the newer one opens' (Wait-Until { Test-Open })
Check 'and deletes the old one' (Wait-Until { -not (Test-Path "$installed.old") })
Check 'LiteWolf closes again' (Close-Wolf (Get-Running))

# Opened from a second download, which has another name
$download = Join-Path $site 'LiteWolf (1).exe'
Copy-Item (Join-Path $site 'release\LiteWolf.exe') $download
$other = Start-Process $download -PassThru
Check 'a downloaded copy opens' (Wait-Until { Get-Port $other })
Install-From 'release'
Check 'with that open, it says so as well' ($said -match $saysOpen)
Check 'and installs' ((Get-Hash $installed) -eq $hash['release'])
Check 'the downloaded copy closes' (Close-Wolf $other)

$null = Start-Process $installed -PassThru
Check 'LiteWolf is open before it is uninstalled' (Wait-Until { Test-Open })
# The button in Settings. Windows leaves the last click to the user, so it isn't the default then.
$said = try { Invoke-RestMethod "http://127.0.0.1:$(Get-Port (Get-Running))/api/default-browser/set" -TimeoutSec 20 } catch { "$($_.Exception.Message)" }
$asBrowser = { (Get-ItemProperty 'HKCU:\Software\RegisteredApplications' -ErrorAction SilentlyContinue).LiteWolf }
$command = (Get-ItemProperty 'HKCU:\Software\Classes\LiteWolfHTML\shell\open\command' -ErrorAction SilentlyContinue).'(default)'
Check "Windows can offer it as a browser ($said)" ((& $asBrowser) -and (Test-Path "HKCU:\$(& $asBrowser)\URLAssociations") -and $command -eq "`"$installed`" --link `"%1`"" -and $said.is -eq $false)
cmd /c $entry.QuietUninstallString
Check 'uninstalling closed LiteWolf' ((Get-Running).Count -eq 0)
$engine = @(1)
foreach ($i in 1..60) { # (it ends by itself when LiteWolf is gone)
    $engine = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like "*$env:APPDATA\LiteWolf\*" })
    if (-not $engine.Count) { break }
    Start-Sleep -Milliseconds 500
}
Check 'and its web engine' ($engine.Count -eq 0)
Check 'uninstalling removed the folder' (-not (Test-Path $dir))
foreach ($lnk in $lnks) { Check "uninstalling removed $lnk" (-not (Test-Path $lnk)) }
Check 'uninstalling removed it from Settings > Apps' (-not (Test-Path $key))
Check 'and from the browsers Windows knows' (-not (& $asBrowser) -and -not (Test-Path 'HKCU:\Software\Clients\StartMenuInternet\LiteWolf') -and -not (Test-Path 'HKCU:\Software\Classes\LiteWolfHTML'))
Check 'the bookmarks, history and settings are kept' (Test-Path (Join-Path $env:APPDATA 'LiteWolf'))

$servers | ForEach-Object { Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue }
Remove-Item $site -Recurse -Force -ErrorAction SilentlyContinue
if ($script:fails) { Write-Host "INSTALL TEST FAILED ($script:fails)"; exit 1 }
Write-Host 'INSTALL TEST OK'

# One thing broken at a time in the installer, or in the program it installs
param([string]$Head, [string]$Sab)
$ErrorActionPreference = 'Continue'
$from = 'packaging/windows'
$cases = [ordered]@{
    none   = { param($s) $s }
    never  = { param($s) $s.Replace("function Test-WolfLiteOpen {`n", "function Test-WolfLiteOpen {`n    return `$false`n") }
    exact  = { param($s) $s.Replace("'WolfLite*', 'wolf-shell*'", "WolfLite") }
    path   = { param($s) $s.Replace('Where-Object { $_.SessionId -eq $session }', 'Where-Object { $_.Path }') }
    keep   = { param($s) $s.Replace("        try { Copy-Item `$new `$exe -Force }", "        if (Test-Path `"`$exe.old`") { `$new = `"`$exe.old`" }`n        try { Copy-Item `$new `$exe -Force }") }
}
foreach ($c in @($cases.Keys) + 'dotold', 'noclose') {
    $d = "ck-inst/$c"; New-Item -ItemType Directory -Force $d | Out-Null; Copy-Item "$from/*.ps1" $d
    $exe = $Head
    if ($cases.Contains($c)) {
        $s = [IO.File]::ReadAllText("$PWD/$d/install.ps1").Replace("`r`n", "`n"); $n = & $cases[$c] $s
        if ($c -ne 'none' -and $n -eq $s) { Write-Host "SABOTAGE $c DID NOT APPLY" }
        [IO.File]::WriteAllText("$PWD/$d/install.ps1", $n)
    } else { $exe = $Sab; $env:SAB = $c }
    Write-Host "##### INSTALL SAB=$c"
    powershell -NoProfile -ExecutionPolicy Bypass -File "$d/test-install.ps1" -Exe $exe
    Write-Host "##### RESULT INSTALL SAB=$c exit $LASTEXITCODE"
    Remove-Item env:SAB -ErrorAction SilentlyContinue
    Get-Process | Where-Object { $_.Name -like 'WolfLite*' -or ($_.Name -eq 'python' ) } | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep 3
    Remove-Item "$env:LOCALAPPDATA\Programs\WolfLite" -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\WolfLite' -Recurse -Force -ErrorAction SilentlyContinue
}
exit 0

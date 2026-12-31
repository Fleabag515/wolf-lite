param([string]$Exe, [string[]]$Names, [int]$Times = 1)
$Names = $Names -split ','
foreach ($n in $Names) { foreach ($i in 1..$Times) {
    $env:WOLFSAB = if ($n -in 'clean', 'whoami') { $null } else { $n }
    $x = if ($n -eq 'whoami') { "$env:WINDIR\System32\whoami.exe" } else { $Exe }
    $t = [Diagnostics.Stopwatch]::StartNew()
    pwsh -NoProfile -File packaging/windows/smoke.ps1 -Exe $x -Out "out/$n-$i" 2>&1 | Tee-Object -FilePath "log-$n-$i.txt" | Out-Null
    $code = $LASTEXITCODE
    Write-Host "=== RESULT $n #$i exit=$code seconds=$([int]$t.Elapsed.TotalSeconds) $(Get-Content "log-$n-$i.txt" | Select-Object -Last 1)"
    Get-Content "log-$n-$i.txt" | Where-Object { $_ -match '^FAIL|^note: (?!picture)' } | ForEach-Object { Write-Host "    $_" }
} }
exit 0

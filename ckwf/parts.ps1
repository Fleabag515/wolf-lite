Add-Type -TypeDefinition @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text; using System.Threading; using System.Diagnostics;
public static class Ck {
  delegate bool Each(IntPtr w, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(Each e, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr w, out int pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr w);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr w, StringBuilder s, int n);
  [DllImport("kernel32.dll")] static extern IntPtr OpenThread(uint a, bool i, uint id);
  [DllImport("kernel32.dll")] static extern uint SuspendThread(IntPtr t);
  [DllImport("kernel32.dll")] static extern uint ResumeThread(IntPtr t);
  [StructLayout(LayoutKind.Sequential)] public struct Box { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct Pl { public int len, flags, show, a, b, c, d; public Box n; }
  [DllImport("user32.dll")] static extern bool GetWindowPlacement(IntPtr w, ref Pl p);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr w, out Box b);
  [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr w, int n);
  [DllImport("user32.dll")] static extern bool SystemParametersInfoW(uint a, uint b, ref Box c, uint d);
  public static IntPtr Find(int pid, string title) {
    IntPtr f = IntPtr.Zero;
    EnumWindows(delegate(IntPtr w, IntPtr l) { int p; GetWindowThreadProcessId(w, out p);
      if (p == pid && IsWindowVisible(w)) { var s = new StringBuilder(300); GetWindowTextW(w, s, 300); if (s.ToString() == title) { f = w; return false; } } return true; }, IntPtr.Zero);
    return f;
  }
  // Waits for the window without delay, then `ms`, then stops its thread
  public static IntPtr HangAfter(int pid, string title, int ms, int limit) {
    var sw = Stopwatch.StartNew(); IntPtr w;
    while ((w = Find(pid, title)) == IntPtr.Zero) { if (sw.ElapsedMilliseconds > limit) throw new Exception("no window"); Thread.Sleep(1); }
    Thread.Sleep(ms); int p; var t = OpenThread(2, false, GetWindowThreadProcessId(w, out p));
    if (t == IntPtr.Zero || SuspendThread(t) == 0xFFFFFFFF) throw new Exception("not stopped"); return t;
  }
  public static bool Seen(int pid, string title, int limit) { var sw = Stopwatch.StartNew(); while (Find(pid, title) == IntPtr.Zero) { if (sw.ElapsedMilliseconds > limit) throw new Exception("no window"); Thread.Sleep(1); } return true; }
  public static IntPtr HangId(uint id) { var t = OpenThread(2, false, id); if (t == IntPtr.Zero || SuspendThread(t) == 0xFFFFFFFF) throw new Exception("not stopped"); return t; }
  public static void GoOn(IntPtr t) { ResumeThread(t); }
  public static string Place(int pid, string title) { var w = Find(pid, title); if (w == IntPtr.Zero) return "none"; var p = new Pl(); p.len = Marshal.SizeOf(typeof(Pl)); GetWindowPlacement(w, ref p); Box b; GetWindowRect(w, out b);
    return "rect " + b.L + "," + b.T + "," + b.R + "," + b.B + " show=" + p.show + " normal " + p.n.L + "," + p.n.T + "," + p.n.R + "," + p.n.B; }
  public static void Restore(int pid, string title) { ShowWindow(Find(pid, title), 9); }
  public static bool Work(int l, int t, int r, int b) { var x = new Box(); x.L = l; x.T = t; x.R = r; x.B = b; return SystemParametersInfoW(0x2F, 0, ref x, 0); }
}
'@
$heads = $wolf
function Use-Exe([string]$Which) {
    $to = Join-Path $work "ck-$Which.exe"
    if ($Which -eq 'head') { $script:wolf = $heads; return }
    if (-not (Test-Path $to)) { Copy-Item (Join-Path $Exes "$Which.exe") $to }
    $script:wolf = $to
}
function Get-Rest {
    $started = [SmokeWindows]::Started()
    @(Get-CimInstance Win32_Process | Where-Object {
        $_.ProcessId -ne $PID -and ($started -contains [int]$_.ProcessId -or ($_.ExecutablePath -and $_.ExecutablePath.StartsWith("$work\")) -or
            ($_.Name -eq 'msedgewebview2.exe' -and $_.CommandLine -and $_.CommandLine.IndexOf("$work\", [StringComparison]::OrdinalIgnoreCase) -ge 0)) })
}
# What a start does: "code N after S s" or its window; closes that
function See-Start([string]$Name, [string[]]$Arguments, [int]$Seconds = 60) {
    $t = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Wolf $Name $Arguments
    $null = Wait-Until $Seconds { $p.HasExited -or [SmokeWindows]::Titles($p.Id) -contains "WolfLite can't start" -or [SmokeWindows]::Titles($p.Id) -contains 'WolfLite' }
    $s = '{0:n1}' -f $t.Elapsed.TotalSeconds
    if ($p.HasExited) { $script:saw = "exit $($p.ExitCode)" }
    elseif ([SmokeWindows]::Titles($p.Id) -contains "WolfLite can't start") {
        [SmokeWindows]::Close($p.Id, "WolfLite can't start"); $null = $p.WaitForExit(10000)
        $script:saw = "message, exit $($p.ExitCode)"
    } else { $script:saw = "RUNS, windows=$([SmokeWindows]::Titles($p.Id) -join '|') listens=$((Get-Listening $p.Id).LocalPort)"; $script:runs = $p }
    Note "$Name -> $script:saw after $s s; printed: $((Get-Printed $p) -replace '\s+', ' ')"
}
function Get-AllTabs([int]$Port) { @(1..6 | ForEach-Object { try { (Get-Api $Port "/api/state?win=$_").tabs } catch { } } | Sort-Object id -Unique) }

try {
    [SmokeWindows]::Follow()

    if ($Only -match 'loaded') {
        foreach ($s in 5, 12, 20, 40) { Part "LOADED $s" {
            Use-NewData "l$s"; $site = New-Site '127.0.0.1' 0 $html; $url = "http://127.0.0.1:$($site.Port)/page"
            $env:WOLFLITE_PORT = Get-FreePort; $env:WOLFLITE_SLOW_START = "$s"
            $one = Start-Wolf 'l' @("$url`?own"); Start-Sleep -Milliseconds 700; Remove-Item env:WOLFLITE_SLOW_START
            foreach ($n in 1..3) { See-Start "l$s-$n" @("$url`?n=$n"); Check "loaded ${s}: start $n exit 0" ($saw -eq 'exit 0') $saw }
            $port = Wait-Runs $one 'l'
            $all = Wait-Until 90 { @(Get-AllTabs $port | Where-Object { $_.title -eq 'Smoke page' }).Count -eq 4 }
            Check "loaded ${s}: all four pages are loaded, each in one tab" $all "$(Get-AllTabs $port | ConvertTo-Json -Compress)"
            Note "asked for: $(@($site.Asked() | Where-Object { $_ -match 'page' }) -join ' ; ')"; Save-Screen "loaded$s.png"
            $null = Get-Api $port '/api/window/close'; Test-Closes $one
        } }
        # As an administrator and as the same user without those rights
        foreach ($first in 'head', 'old') { foreach ($second in 'main', 'head') { Part "RIGHTS $first runs as administrator, then $second without" {
            Use-NewData "adm-$first-$second"; Use-Exe $first; $one = Start-Wolf 'adm'; $port = Wait-Runs $one "$first as administrator"; Start-Sleep 5
            Use-Exe $second; $exe = $wolf
            [IO.File]::WriteAllText("$work\low.cmd", "@echo off`r`nset WOLFLITE_DATA_DIR=$data`r`nwhoami /groups | findstr Label > `"$work\low.txt`"`r`n`"$exe`" https://low.invalid/ >> `"$work\low.txt`" 2>&1`r`necho ended with %errorlevel% >> `"$work\low.txt`"`r`n")
            Remove-Item "$work\low.txt" -ErrorAction SilentlyContinue
            runas.exe /trustlevel:0x20000 "cmd /c $work\low.cmd"
            $open = Wait-Until 25 { @(Get-AllTabs $port).url -contains 'https://low.invalid/' }
            $two = @(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -eq $exe -and $_.ProcessId -ne $one.Id })
            Note "RIGHTS $first/$second : open in the first=$open; a second one runs=$($two.Count), listens on $($two | ForEach-Object { (Get-Listening $_.ProcessId).LocalPort }); $((Get-Content "$work\low.txt" -Raw) -replace '\s+', ' ')"
        } } }
        Use-Exe 'head'
    }
    if ($Only -match 'closing') {
        foreach ($which in 'head', 'main') { Use-Exe $which
            foreach ($way in 'X at once', 'X after 6 s', 'api after 6 s', 'api at once') { foreach ($rep in 1..5) { Part "CLOSING $which $way $rep" {
                Use-NewData ("cl" + [guid]::NewGuid().ToString('N').Substring(0, 6)); $one = Start-Wolf 'closing'
                $null = [Ck]::Seen($one.Id, 'WolfLite', 60000)
                if ($way -match '6 s') { Start-Sleep 6 }
                if ($way -match 'X') { [SmokeWindows]::Close($one.Id, 'WolfLite') } else { $null = Get-Api 8090 '/api/window/close' }
                $two = Start-Wolf 'after-closing' @('https://wanted.invalid/')
                $e = $two.WaitForExit(20000); $null = $one.WaitForExit(20000)
                $r = if ($e -and $one.HasExited) { "LOST (second exit $($two.ExitCode), first exit $($one.ExitCode), nothing runs)" } elseif ($e) { "handed over, the first stays" } else { $q = $two; $open = Wait-Until 20 { @(Get-AllTabs 8090).url -contains 'https://wanted.invalid/' }; "second runs, first exited=$($one.HasExited), address open=$open" }
                Note "CLOSE $which / $way / $rep : $r; $((Get-Printed $two) -replace '\s+', ' ')"
            } } }
        }
    }
    if ($Only -match 'race') {
        foreach ($which in 'head', 'main') { Use-Exe $which
            foreach ($load in 0, 3, 6) { Part "RACE $which load $load" {
                $busy = @(); if ($load) { $busy = @(1..$load | ForEach-Object { Start-Process pwsh -ArgumentList '-NoProfile', '-Command', '"while(1){}"' -PassThru -WindowStyle Hidden }); Start-Sleep 3 }
                $good = 0; $n = 12
                foreach ($rep in 1..$n) {
                    Use-NewData "rc$which$load-$rep"
                    # word for word what smoke.ps1 does in 'one that hangs: only its window'
                    $one = Start-Wolf 'hangs'
                    $port = Wait-Runs $one 'one that will hang'
                    if (-not (Wait-Until 30 { [SmokeWindows]::Titles($one.Id) -contains 'WolfLite' })) { throw 'it has no window' }
                    $thread = [SmokeWindows]::Hang($one.Id, 'WolfLite')
                    $null = Test-IsWolf $port
                    See-Start 'rc' @('https://lost.invalid/')
                    if ($saw -eq 'message, exit 1') { $good++ }
                    [Ck]::GoOn($thread); Stop-Hard $one
                    $null = Wait-Until 20 { (Get-Rest | Where-Object { $_.Name -eq 'msedgewebview2.exe' }).Count -eq 0 }
                }
                $busy | Stop-Process -Force; Note "RACERATE $which load=${load}: $good of $n said so"
            } }
            Part "STUCK $which" {
                Use-NewData "stuck$which"; $env:WOLFLITE_PORT = Get-FreePort
                $one = Start-Wolf 'stuck'; $th = [Ck]::HangAfter($one.Id, 'WolfLite', 0, 60000); Start-Sleep 60
                See-Start 'stuck-thread-60s' @('https://lost.invalid/'); Note "STUCK $which its thread, for 60 s: $saw"; [Ck]::GoOn($th)
            }
        }
        Use-Exe 'head'
    }
    if ($Only -match 'user') {
        $theirName = 'ck-other'; $word = 'Zz9!' + [guid]::NewGuid().ToString('N').Substring(0, 10)
        $null = net.exe user $theirName $word /add; $null = net.exe localgroup 'Performance Log Users' $theirName /add
        $null = icacls.exe $work /grant "${theirName}:(OI)(CI)F" /T /Q
        # By the task scheduler: another session than ours, as with fast user switching
        function Start-Task([string]$T, [string]$Command) {
            [IO.File]::WriteAllText("$work\$T.cmd", "@echo off`r`n$Command > `"$work\$T.txt`" 2>&1`r`n")
            Register-ScheduledTask -TaskName "ck-$T" -Action (New-ScheduledTaskAction -Execute "$work\$T.cmd") -User $theirName -Password $word -Force | Out-Null
            Start-ScheduledTask -TaskName "ck-$T"
        }
        function Get-Owner8090 { $c = Get-NetTCPConnection -State Listen -LocalPort 8090 -ErrorAction SilentlyContinue | Select-Object -First 1; if ($c) { $p = Get-CimInstance Win32_Process -Filter "ProcessId=$($c.OwningProcess)"; "$($p.Name) user=$((Invoke-CimMethod $p -MethodName GetOwner).User) session=$($p.SessionId)" } }
        foreach ($which in 'main', 'head') { Part "USER theirs on 8090 in another session, ours is $which" {
            Use-Exe $which; New-Item -ItemType Directory -Force "$work\th-$which" | Out-Null
            Start-Task "wolf-$which" "set WOLFLITE_DATA_DIR=$work\th-$which`r`n`"$heads`""
            Check 'theirs answers on 8090' (Wait-Until 60 { Test-IsWolf 8090 }) (Get-Content "$work\wolf-$which.txt" -Raw)
            $o = Get-Owner8090; Note "8090: $o"; Check 'and is theirs, in another session' ($o -match "user=$theirName session=0") $o
            Use-NewData "ours-$which"; $script:runs = $null
            See-Start "ours-$which" @('https://ours.invalid/')
            $leak = @(Get-AllTabs 8090).url -contains 'https://ours.invalid/'
            Note "USER $which : $saw; our address is in theirs: $leak"
            if ($which -eq 'head') {
                Check 'ours runs by itself and theirs got nothing' ($saw -like 'RUNS*' -and -not $leak) $saw
                $port = Wait-Runs $runs 'ours'; Check 'our address is in ours' (Wait-Tab $port 'https://ours.invalid/')
                Start-Again 'ours again' @('https://ours2.invalid/'); Check 'and again' (Wait-Tab $port 'https://ours2.invalid/')
                Start-Again 'ours private' @('--private-window', 'https://ours3.invalid/'); Check 'theirs still got nothing' (-not (@(Get-AllTabs 8090).url -like '*ours*')) "$(@(Get-AllTabs 8090).url)"
            } else { Check 'setup is right: main does leak' $leak $saw }
            Unregister-ScheduledTask "ck-wolf-$which" -Confirm:$false
        } }
        Use-Exe 'head'
        Part 'USER a program of theirs says that it is a WolfLite' {
            Copy-Item (Join-Path $PSScriptRoot 'fake.py') "$work\fake.py"; $py = (Get-Command python).Source
            Start-Task 'fake' "`"$py`" `"$work\fake.py`" `"$work\heard.txt`""
            Check 'the fake answers' (Wait-Until 40 { Test-IsWolf 8090 }) (Get-Content "$work\fake.txt" -Raw); Note "8090: $(Get-Owner8090)"
            $n0 = @(Get-Content "$work\heard.txt").Count
            Use-NewData 'fk'; $script:runs = $null; See-Start 'next-to-fake' @('https://secret.invalid/')
            $h = @(Get-Content "$work\heard.txt"); Note "it heard: $($h[$n0..99] -join ' ; ')"
            Check 'ours runs, the fake heard no address' ($saw -like 'RUNS*' -and -not ($h -match 'secret')) $saw
            Get-CimInstance Win32_Process -Filter "Name='python.exe'" | Where-Object { $_.CommandLine -match 'fake.py' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
            Unregister-ScheduledTask 'ck-fake' -Confirm:$false
        }
        Part 'USER ours first, theirs second in another session' {
            Use-NewData 'of'; $mine = Start-Wolf 'of'; $port = Wait-Runs $mine 'ours'; New-Item -ItemType Directory -Force "$work\th2" | Out-Null
            Start-Task 'wolf2' "set WOLFLITE_DATA_DIR=$work\th2`r`n`"$heads`" https://theirs.invalid/"
            Check 'theirs has a port of its own' (Wait-Until 60 { Test-IsWolf 18090 }) (Get-Content "$work\wolf2.txt" -Raw)
            Check 'theirs is open in theirs, not in ours' ((Wait-Tab 18090 'https://theirs.invalid/') -and -not (@(Get-AllTabs $port).url -contains 'https://theirs.invalid/'))
            Unregister-ScheduledTask 'ck-wolf2' -Confirm:$false
        }
        Remove-Rest; $null = net.exe user $theirName /delete
    }
    if ($Only -match 'place') {
        function See-Place([string]$What, [string]$Style, [switch]$Saved) {
            Use-NewData ("pl" + [guid]::NewGuid().ToString('N').Substring(0, 6)); if ($Saved) { [IO.File]::WriteAllText("$data\window.json", '{"at":[60,50],"size":[700,500],"maximized":false}') }
            $script:starts++; $how = @{ FilePath = $wolf; PassThru = $true }; if ($Style) { $how.WindowStyle = $Style }
            $p = Start-Process @how; $null = $p.Handle; $port = Wait-Runs $p $What
            $null = Wait-Until 30 { [Ck]::Find($p.Id, 'WolfLite') -ne 0 }; Start-Sleep 4
            Note "PLACE $What saved=$Saved style=$Style : $([Ck]::Place($p.Id, 'WolfLite'))"
            if ($Style) { [Ck]::Restore($p.Id, 'WolfLite'); Start-Sleep 1; Note "PLACE   restored: $([Ck]::Place($p.Id, 'WolfLite'))"; Save-Screen "ck-place-$What-$Style-$Saved.png" }
            $null = Get-Api $port '/api/window/close'; $null = $p.WaitForExit(15000); Note "PLACE   window.json: $(Get-Content "$data\window.json" -Raw -ErrorAction SilentlyContinue)"
        }
        foreach ($res in '1024x768', '1920x1080', '1366x768', '2560x1440') { 
            $w, $h = $res -split 'x'
            if ($res -ne '1024x768') { Part "PLACE screen $res" { powershell -Command "Set-DisplayResolution -Width $w -Height $h -Force" ; Start-Sleep 3 } }
            Use-Exe 'head'
            foreach ($work1 in @('left', 90, 0, [int]$w, [int]$h), @('top', 0, 60, [int]$w, [int]$h), @('right', 0, 0, ([int]$w - 90), [int]$h)) { Part "PLACE $res taskbar $($work1[0])" {
                $okk = [Ck]::Work($work1[1], $work1[2], $work1[3], $work1[4]); Use-NewData ("tb" + $work1[0] + $res); $env:WOLFLITE_PORT = Get-FreePort
                foreach ($j in '', '{"at":[-40,-5],"size":[700,500],"maximized":false}') {
                    if ($j) { [IO.File]::WriteAllText("$data\window.json", $j) } else { Remove-Item "$data\window.json" -ErrorAction SilentlyContinue }
                    $p = Start-Wolf 'tb'; $port = Wait-Runs $p 'tb'; $null = Wait-Until 30 { [SmokeWindows]::Titles($p.Id) -contains 'WolfLite' }; Start-Sleep 2
                    $l, $t, $r, $b, $wl, $wt, $wr, $wb = [SmokeWindows]::Where($p.Id, 'WolfLite')
                    Check "$res taskbar $($work1[0]) [$j] inside" ($l -ge $wl -and $t -ge $wt -and $r -le $wr -and $b -le $wb) ''; Note "PLACE set=$okk window $l,$t,$r,$b work $wl,$wt,$wr,$wb"
                    $null = Get-Api $port '/api/window/close'; $null = $p.WaitForExit(15000) } } }
            $null = [Ck]::Work(0, 0, [int]$w, [int]$h - 48)
        }
    }
} catch { Check 'the attack runs to its end' $false "$($_.Exception.Message) $($_.ScriptStackTrace)" } finally { Remove-Rest }
Write-Host "ATTACK DONE $script:fails failed, $script:passes ok"
exit 0

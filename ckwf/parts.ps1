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
  public static IntPtr HangId(uint id) { var t = OpenThread(2, false, id); if (t == IntPtr.Zero || SuspendThread(t) == 0xFFFFFFFF) throw new Exception("not stopped"); return t; }
  public static void GoOn(IntPtr t) { ResumeThread(t); }
  public static string Place(int pid, string title) { var w = Find(pid, title); if (w == IntPtr.Zero) return "none"; var p = new Pl(); p.len = Marshal.SizeOf(typeof(Pl)); GetWindowPlacement(w, ref p); Box b; GetWindowRect(w, out b);
    return "rect " + b.L + "," + b.T + "," + b.R + "," + b.B + " show=" + p.show + " normal " + p.n.L + "," + p.n.T + "," + p.n.R + "," + p.n.B; }
  public static void Restore(int pid, string title) { ShowWindow(Find(pid, title), 9); }
  public static bool Work(int l, int t, int r, int b) { var x = new Box(); x.L = l; x.T = t; x.R = r; x.B = b; return SystemParametersInfoW(0x2F, 0, ref x, 2); }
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
    if ($Only -match 'slow') {
        foreach ($s in 5, 12, 20, 40) { Part "SLOW $s" {
            Use-NewData "slow$s"; $site = New-Site '127.0.0.1' 0 $html; $url = "http://127.0.0.1:$($site.Port)/page"
            $env:WOLFLITE_PORT = Get-FreePort; $env:WOLFLITE_SLOW_START = "$s"
            $t = [Diagnostics.Stopwatch]::StartNew()
            $one = Start-Wolf 'slow' @("$url`?own")
            Start-Sleep -Milliseconds 700
            Remove-Item env:WOLFLITE_SLOW_START
            $starts = @(); foreach ($n in 1..3) { $starts += Start-Wolf "slow$s-$n" @("$url`?n=$n"); Start-Sleep -Milliseconds 300 }
            $ok = @($starts | Where-Object { $_.WaitForExit(30000) -and $_.ExitCode -eq 0 }).Count
            $w = [SmokeWindows]::Titles($one.Id) -contains 'WolfLite'
            Check "slow ${s}: three starts end with 0 before there is a window" ($ok -eq 3 -and -not $w) "$ok; window=$w; $([int]$t.Elapsed.TotalSeconds) s; $(($starts | ForEach-Object { "$($_.ExitCode) $(Get-Printed $_)" }) -join ' / ')"
            $port = Wait-Runs $one "slow $s"
            Check "slow ${s}: the window comes" (Wait-Until 90 { [SmokeWindows]::Titles($one.Id) -contains 'WolfLite' })
            Note "window after $($t.Elapsed.TotalSeconds) s"
            foreach ($q in 'own', 'n=1', 'n=2', 'n=3') { Check "slow ${s}: $q is open once and loaded" (Wait-Until 60 { $x = @(Get-AllTabs $port | Where-Object { $_.url -eq "$url`?$q" }); $x.Count -eq 1 }) "$(Get-AllTabs $port | ConvertTo-Json -Compress)" }
            Note "asked: $(@($site.Asked() | Where-Object { $_ -match 'page' }) -join ' ; ')"
            Note "tabs: $(Get-AllTabs $port | ForEach-Object { "$($_.win)/$($_.id) $($_.url) [$($_.title)] asleep=$($_.asleep) active=$($_.active)" })"
            Save-Screen "ck-slow$s.png"
            $null = Get-Api $port '/api/window/close'; Test-Closes $one
        } }
        Part 'SLOW one start each second, across the moment the window comes; a private one too' {
            Use-NewData 'across'; $site = New-Site '127.0.0.1' 0 $html; $url = "http://127.0.0.1:$($site.Port)/page"
            $env:WOLFLITE_PORT = Get-FreePort; $env:WOLFLITE_SLOW_START = '12'
            $one = Start-Wolf 'across'; Start-Sleep 1; Remove-Item env:WOLFLITE_SLOW_START
            $starts = @(); foreach ($n in 1..40) { $starts += Start-Wolf "across-$n" @("$url`?n=$n"); Start-Sleep -Milliseconds 400 }
            $priv = Start-Wolf 'across-private' @('--private-window', "$url`?private")
            $ok = @($starts | Where-Object { $_.WaitForExit(40000) -and $_.ExitCode -eq 0 }).Count
            Check 'across: all 40 end with 0' ($ok -eq 40) "$ok; $(($starts | Where-Object { $_.ExitCode } | ForEach-Object { Get-Printed $_ }) -join ' / ')"
            $port = Wait-Runs $one 'across'
            $null = Wait-Until 40 { @(Get-AllTabs $port | Where-Object { $_.url -like '*n=*' }).Count -ge 40 }
            $u = @(Get-AllTabs $port | Where-Object { $_.url -like '*n=*' }).url
            Check 'across: all 40 are open once' ($u.Count -eq 40 -and @($u | Sort-Object -Unique).Count -eq 40) "$($u.Count)"
            Check 'across: a private window came' (Wait-Until 40 { @(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -eq $wolf -and $_.CommandLine -match '--private \d' }).Count -eq 1 })
        }
        Part 'SLOW for real: a busy computer, and no switch' {
            Use-NewData 'busy'; $site = New-Site '127.0.0.1' 0 $html; $url = "http://127.0.0.1:$($site.Port)/page"
            $busy = 1..10 | ForEach-Object { Start-Process pwsh -ArgumentList '-NoProfile', '-Command', '"while(1){}"' -PassThru -WindowStyle Hidden }
            Start-Sleep 4; $busy | ForEach-Object { try { $_.PriorityClass = 'AboveNormal' } catch { } }
            try {
                $t = [Diagnostics.Stopwatch]::StartNew(); $one = Start-Wolf 'busy'
                foreach ($n in 1..3) { See-Start "busy-$n" @("$url`?n=$n") 90 }
                $null = Wait-Until 90 { [SmokeWindows]::Titles($one.Id) -contains 'WolfLite' }; Note "a window after $([int]$t.Elapsed.TotalSeconds) s at the latest"
            } finally { $busy | Stop-Process -Force }
            $port = Wait-Runs $one 'busy'
            foreach ($n in 1..3) { Check "busy: $n is open" (Wait-Until 60 { @(Get-AllTabs $port).url -contains "$url`?n=$n" }) }
        }
    }
    if ($Only -match 'hang') {
        foreach ($rep in 1..3) { foreach ($ms in 0, 100, 300, 700, 1500, 3000) { Part "HANG $ms ms after its window is seen ($rep)" {
            Use-NewData "early$ms-$rep"
            $one = Start-Wolf 'early'
            $th = [Ck]::HangAfter($one.Id, 'WolfLite', $ms, 60000)
            See-Start "early-$ms" @('https://lost.invalid/')
            Note "RACE rep=$rep ms=$ms : $saw"
            [Ck]::GoOn($th); $port = Wait-Runs $one 'early'; Start-Sleep 3
            Note "after it goes on the address is open: $(@(Get-AllTabs $port).url -contains 'https://lost.invalid/')"
            Stop-Hard $one
        } } }
        Part 'HANG while it still starts' {
            Use-NewData 'stuck'; $env:WOLFLITE_PORT = Get-FreePort; $env:WOLFLITE_SLOW_START = '4'
            $one = Start-Wolf 'stuck'; Start-Sleep 2; Remove-Item env:WOLFLITE_SLOW_START
            $main = (Get-Process -Id $one.Id).Threads | Sort-Object StartTime | Select-Object -First 1
            $th = [Ck]::HangId($main.Id); Start-Sleep 60
            See-Start 'stuck-thread-60s' @('https://lost.invalid/'); See-Start 'stuck-thread-again' @()
            Note "STUCK its thread: $saw; windows of the first: $([SmokeWindows]::Titles($one.Id) -join '|')"
            [Ck]::GoOn($th); $null = [SmokeWindows]::NtSuspendProcess($one.Handle)
            See-Start 'stuck-all' @('https://lost.invalid/')
            Check 'all of it stuck before a window: message, exit 1' ($saw -eq 'message, exit 1') $saw
            $null = [SmokeWindows]::NtResumeProcess($one.Handle)
        }
        foreach ($how in 'thread', 'all') { foreach ($port1 in $false, $true) { foreach ($a in @('https://lost.invalid/'), @(), @('--private-window')) { Part "HANG after it ran: $how, WOLFLITE_PORT=$port1, args=$a" {
            Use-NewData ("h" + [guid]::NewGuid().ToString('N').Substring(0, 6)); if ($port1) { $env:WOLFLITE_PORT = Get-FreePort }
            $one = Start-Wolf 'h'; $port = Wait-Runs $one 'h'; $null = Wait-Until 30 { [SmokeWindows]::Titles($one.Id) -contains 'WolfLite' }; Start-Sleep 5
            if ($how -eq 'all') { $null = [SmokeWindows]::NtSuspendProcess($one.Handle) } else { $th = [SmokeWindows]::Hang($one.Id, 'WolfLite') }
            See-Start "h-$how" $a
            Check "hang $how $port1 [$a]: message, exit 1" ($saw -eq 'message, exit 1') $saw
            if ($how -eq 'all') { $null = [SmokeWindows]::NtResumeProcess($one.Handle) } else { [Ck]::GoOn($th) }
        } } } }
        Part 'HANG the message that no window can be made is up' {
            Use-NewData 'noeng'; $env:WEBVIEW2_BROWSER_EXECUTABLE_FOLDER = (New-Item -ItemType Directory -Path "$work\noeng").FullName
            $one = Start-Wolf 'noeng'; $null = Wait-Until 40 { [SmokeWindows]::Titles($one.Id) -contains "WolfLite can't start" }
            See-Start 'noeng-second' @('https://lost.invalid/')
            Note "NOENGINE second start: $saw"
        }
    }
    if ($Only -match 'two') {
        Part 'TWO started at the same moment' {
            foreach ($r in 1..6) {
                Use-NewData "same$r"; $all = 1..6 | ForEach-Object { Start-Wolf "same$r-$_" @("https://same$_.invalid/") }
                $null = Wait-Until 60 { @($all | Where-Object { -not $_.HasExited }).Count -le 1 }
                $left = @($all | Where-Object { -not $_.HasExited }); $codes = ($all | Where-Object { $_.HasExited }).ExitCode -join ','
                $port = if ($left.Count) { Wait-Runs $left[0] "same$r" }
                $n = 0; if ($port) { $null = Wait-Until 20 { @(@(Get-AllTabs $port).url -like '*same*').Count -ge 6 }; $n = @(@(Get-AllTabs $port).url -like '*same*').Count }
                Check "same moment ${r}: one runs, all addresses are there" ($left.Count -eq 1 -and $n -eq 6 -and $codes -eq '0,0,0,0,0') "left $($left.Count), codes $codes, tabs $n"
                $null = Get-Api $port '/api/window/close'
                # three more in the moment it closes
                $more = 1..3 | ForEach-Object { Start-Wolf "closing$r-$_" @("https://again$_.invalid/") }
                $null = Wait-Until 60 { $left[0].HasExited -and @($more | Where-Object { -not $_.HasExited }).Count -le 1 }
                $l2 = @($more | Where-Object { -not $_.HasExited })
                $n = 0; if ($l2.Count -eq 1) { $port = Wait-Runs $l2[0] "closing$r"; $null = Wait-Until 20 { @(@(Get-AllTabs $port).url -like '*again*').Count -ge 3 }; $n = @(@(Get-AllTabs $port).url -like '*again*').Count }
                Check "closing ${r}: one runs, all three addresses are there" ($l2.Count -eq 1 -and $n -eq 3) "left $($l2.Count), codes $(($more | Where-Object { $_.HasExited }).ExitCode -join ','), tabs $n"
                Remove-Rest
            }
        }
        Part 'TWO the lock is held by something silent' {
            Use-NewData 'silent'; $f = [IO.File]::Open("$data\running.lock", 'OpenOrCreate', 'ReadWrite', 'ReadWrite'); $f.Lock(0, [long]::MaxValue)
            $null = New-Site '127.0.0.1' 8090 ''; [IO.File]::WriteAllText("$data\port.json", '8090')
            See-Start 'silent' @('https://x.invalid/')
            Check 'a silent lock: message, exit 1' ($saw -eq 'message, exit 1') $saw; $f.Dispose()
        }
        foreach ($j in 'garbage{', '70000', '-1', '80', '"8090"', '') { Part "TWO port.json is '$j'" {
            Use-NewData ("pj" + [guid]::NewGuid().ToString('N').Substring(0, 5)); [IO.File]::WriteAllText("$data\port.json", $j)
            $one = Start-Wolf 'pj'; $port = Wait-Runs $one 'pj'; Start-Again 'pj2' @('https://pj.invalid/'); Check 'pj: open' (Wait-Tab $port 'https://pj.invalid/')
        } }
        Part 'TWO port.json points at a program that accepts and says nothing' {
            Use-NewData 'mute'; $l = New-Object Net.Sockets.TcpListener ([Net.IPAddress]::Loopback), 18091; $l.Start(); [IO.File]::WriteAllText("$data\port.json", '18091')
            $one = Start-Wolf 'mute'; $port = Wait-Runs $one 'mute'; Check 'mute: another port' ($port -ne 18091) "$port"
            Start-Again 'mute2' @('https://mute.invalid/'); Check 'mute: open' (Wait-Tab $port 'https://mute.invalid/')
            # what was written down is changed while it runs, to a third program
            [IO.File]::WriteAllText("$data\port.json", '18091'); Start-Again 'mute3' @('https://mute3.invalid/'); Check 'mute3: open' (Wait-Tab $port 'https://mute3.invalid/'); $l.Stop()
        }
        Part 'TWO the same folder by another path' {
            Use-NewData 'real'; $real = $data; $one = Start-Wolf 'real'; $port = Wait-Runs $one 'real'
            $null = cmd /c mklink /J "$work\junction" "$real"; $env:WOLFLITE_DATA_DIR = "$work\junction"
            Start-Again 'by-junction' @('https://junction.invalid/'); Check 'junction: open' (Wait-Tab $port 'https://junction.invalid/')
            $env:WOLFLITE_DATA_DIR = $real.ToUpper(); Start-Again 'by-case' @('https://case.invalid/'); Check 'case: open' (Wait-Tab $port 'https://case.invalid/')
            cmd /c rmdir "$work\junction"
        }
        foreach ($way in 'a folder is in its place', 'another program had it open') { Part "TWO the lock can't be looked at ($way), and the first hangs" {
            Use-NewData ("nolock" + $way.Length); $f = $null
            if ($way -match 'folder') { $null = New-Item -ItemType Directory "$data\running.lock" } else { $f = [IO.File]::Open("$data\running.lock", 'OpenOrCreate', 'ReadWrite', 'None') }
            $one = Start-Wolf 'nolock'; $port = Wait-Runs $one 'nolock'; $null = Wait-Until 30 { [SmokeWindows]::Titles($one.Id) -contains 'WolfLite' }; Start-Sleep 4
            if ($f) { $f.Dispose() }
            See-Start 'nolock-second' @('https://nolock.invalid/'); Check 'no lock, healthy: handed over' ($saw -eq 'exit 0' -and (Wait-Tab $port 'https://nolock.invalid/')) $saw
            foreach ($h in 'thread', 'all') {
                if ($h -eq 'thread') { $th = [SmokeWindows]::Hang($one.Id, 'WolfLite') } else { [Ck]::GoOn($th); $null = [SmokeWindows]::NtSuspendProcess($one.Handle) }
                $script:runs = $null; See-Start "nolock-hung-$h" @('https://nolock2.invalid/'); Note "NOLOCK ($way) hung ${h}: $saw"
                if ($script:runs) { Stop-Hard $script:runs }
            }
            $null = [SmokeWindows]::NtResumeProcess($one.Handle)
        } }
        Part 'TWO without a pipe, and slow' {
            Use-NewData 'npslow'; $env:WOLFLITE_PORT = Get-FreePort; $env:WOLFLITE_SLOW_START = '25'
            $sha = [Security.Cryptography.SHA256]::Create()
            $hash = $sha.ComputeHash([Text.Encoding]::UTF8.GetBytes("\\?\$data`0$env:WOLFLITE_PORT")); $name = 'wolflite-' + (($hash[0..7] | ForEach-Object { $_.ToString('x2') }) -join '')
            $pipe = New-Object IO.Pipes.NamedPipeServerStream $name, 'InOut', 1
            try { $one = Start-Wolf 'npslow'; $port = Wait-Runs $one 'npslow'; Remove-Item env:WOLFLITE_SLOW_START
                Check 'npslow: no pipe' ((Get-Printed $one) -match 'no channel') (Get-Printed $one)
                See-Start 'npslow2' @('https://np.invalid/'); Check 'npslow: exit 0' ($saw -eq 'exit 0') $saw
                $null = Wait-Until 60 { [SmokeWindows]::Titles($one.Id) -contains 'WolfLite' }; Check 'npslow: open' (Wait-Tab $port 'https://np.invalid/')
            } finally { $pipe.Dispose() }
        }
        Part 'TWO the released version from before there was a pipe' {
            Use-NewData 'old'; Use-Exe 'old'; $one = Start-Wolf 'old'; $port = Wait-Runs $one 'old 0.4.1'; $null = Wait-Until 30 { [SmokeWindows]::Titles($one.Id) -contains 'WolfLite' }
            Note "old says $((Get-Api $port '/api/update').current)"
            Use-Exe 'head'; See-Start 'new-next-to-old' @('https://fromnew.invalid/')
            Check 'the new one hands over to the old one' ($saw -eq 'exit 0' -and (Wait-Tab $port 'https://fromnew.invalid/')) $saw
            Remove-Rest
            Use-NewData 'old2'; $one = Start-Wolf 'new'; $port = Wait-Runs $one 'the new one'
            Use-Exe 'old'; See-Start 'old-next-to-new' @('https://fromold.invalid/'); Check 'the old one hands over to the new one' ($saw -eq 'exit 0' -and (Wait-Tab $port 'https://fromold.invalid/')) $saw
            Use-Exe 'head'
        }
    }
    if ($Only -match 'user') {
        $name = 'ck-other'; $word = 'Zz9!' + [guid]::NewGuid().ToString('N').Substring(0, 10)
        $null = net.exe user $name $word /add; $null = net.exe localgroup 'Performance Log Users' $name /add
        $null = icacls.exe $work /grant "${name}:(OI)(CI)F" /T /Q
        # By the task scheduler: another session than ours, as with fast user switching
        function Start-Task([string]$T, [string]$Command) {
            [IO.File]::WriteAllText("$work\$T.cmd", "@echo off`r`n$Command > `"$work\$T.txt`" 2>&1`r`n")
            Register-ScheduledTask -TaskName "ck-$T" -Action (New-ScheduledTaskAction -Execute "$work\$T.cmd") -User $name -Password $word -Force | Out-Null
            Start-ScheduledTask -TaskName "ck-$T"
        }
        function Get-Owner8090 { $c = Get-NetTCPConnection -State Listen -LocalPort 8090 -ErrorAction SilentlyContinue | Select-Object -First 1; if ($c) { $p = Get-CimInstance Win32_Process -Filter "ProcessId=$($c.OwningProcess)"; "$($p.Name) user=$((Invoke-CimMethod $p -MethodName GetOwner).User) session=$($p.SessionId)" } }
        foreach ($which in 'main', 'head') { Part "USER theirs on 8090 in another session, ours is $which" {
            Use-Exe $which; New-Item -ItemType Directory -Force "$work\th-$which" | Out-Null
            Start-Task "wolf-$which" "set WOLFLITE_DATA_DIR=$work\th-$which`r`n`"$heads`""
            Check 'theirs answers on 8090' (Wait-Until 60 { Test-IsWolf 8090 }) (Get-Content "$work\wolf-$which.txt" -Raw)
            $o = Get-Owner8090; Note "8090: $o"; Check 'and is theirs, in another session' ($o -match "user=$name session=0") $o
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
        Remove-Rest; $null = net.exe user $name /delete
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
        foreach ($res in '1024x768', '1920x1080') { 
            $w, $h = $res -split 'x'
            if ($res -ne '1024x768') { Part "PLACE screen $res" { powershell -Command "Set-DisplayResolution -Width $w -Height $h -Force" ; Start-Sleep 3 } }
            foreach ($which in 'main', 'head') { Part "PLACE $res $which" { Use-Exe $which
                foreach ($saved in $false, $true) { foreach ($style in '', 'Minimized', 'Maximized') { See-Place "$which-$res" $style -Saved:$saved } } } }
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

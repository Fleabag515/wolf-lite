# Starts the real WolfLite on Windows and checks what it does: its own pages, a page in a tab, a
# second start, private windows, ports that are taken, a WolfLite that was killed, and that
# nothing stays behind. For CI (.github/workflows/shell-windows.yml), like smoke.sh,
# smoke-port.sh and smoke-channel.sh in packaging/linux.
#
#   pwsh -File packaging/windows/smoke.ps1 -Exe rust/target/release/wolf-shell.exe -Out out
#
# It works with a copy of the program and data folders of its own (in OUT\work, deleted at the
# end), but needs port 8090 and shows windows for some minutes: close your own WolfLite first.
# OUT gets what the program printed, its small data files and a picture of the desktop.
#
# Nothing here waits for a fixed time: Wait-Until asks again until it is so, or gives up.
# Keep this file plain ASCII: Windows PowerShell may read it with the wrong encoding.
param([Parameter(Mandatory = $true)][string]$Exe, [string]$Out = 'out', [Parameter(Mandatory = $true)][string]$Old)
$ErrorActionPreference = 'Stop'
$Old = (Resolve-Path $Old).Path
$ProgressPreference = 'SilentlyContinue'
$script:fails = 0
$script:passes = 0
$script:starts = 0
$script:sites = @()
function Check([string]$Name, [bool]$Ok, [string]$Why = '') {
    if ($Ok) { Write-Host "ok: $Name"; $script:passes++ }
    else { Write-Host ("FAIL: $Name" + $(if ($Why) { " ($Why)" })); $script:fails++ }
}
function Note([string]$Text) { Write-Host "note: $Text" }
# A part that can't go on is a FAIL, and the next part runs all the same.
function Part([string]$Name, [scriptblock]$Do) {
    Write-Host "--- $Name"
    try { & $Do } catch { Check "${Name}: runs to its end" $false "$($_.Exception.Message) [line $($_.InvocationInfo.ScriptLineNumber)]" }
    Remove-Rest
}
function Wait-Until([int]$Seconds, [scriptblock]$Is) {
    $until = [DateTime]::UtcNow.AddSeconds($Seconds)
    do {
        try { if (& $Is) { return $true } } catch { }
        Start-Sleep -Milliseconds 200
    } while ([DateTime]::UtcNow -lt $until)
    $false
}

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Net;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class SmokeWindows {
    delegate bool Each(IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumWindows(Each e, IntPtr l);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr w, out int pid);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr w);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr w, StringBuilder s, int n);
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr w, uint m, IntPtr a, IntPtr b);
    [DllImport("ntdll.dll")] public static extern int NtSuspendProcess(IntPtr p);
    [DllImport("ntdll.dll")] public static extern int NtResumeProcess(IntPtr p);
    [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr OpenThread(uint access, bool inherit, uint id);
    [DllImport("kernel32.dll")] static extern uint SuspendThread(IntPtr t);
    [DllImport("kernel32.dll")] static extern uint ResumeThread(IntPtr t);
    // Stops only the thread of the window with this title: the rest of the program goes on.
    public static IntPtr Hang(int pid, string title) {
        foreach (var w in Of(pid)) if (w.Value == title) {
            int p; var t = OpenThread(2, false, GetWindowThreadProcessId(w.Key, out p));
            if (t != IntPtr.Zero && SuspendThread(t) != 0xFFFFFFFF) return t;
        }
        throw new Exception("the window's thread can not be stopped");
    }
    public static void GoOn(IntPtr thread) { ResumeThread(thread); }

    // Everything that is started from here on belongs to one job, also what outlives its parent.
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern IntPtr CreateJobObjectW(IntPtr a, string name);
    [DllImport("kernel32.dll")] static extern bool AssignProcessToJobObject(IntPtr job, IntPtr p);
    [DllImport("kernel32.dll")] static extern IntPtr GetCurrentProcess();
    [DllImport("kernel32.dll")] static extern bool QueryInformationJobObject(IntPtr job, int what, IntPtr to, int size, IntPtr got);
    static IntPtr job;
    public static void Follow() {
        job = CreateJobObjectW(IntPtr.Zero, null);
        if (!AssignProcessToJobObject(job, GetCurrentProcess())) throw new Exception("no job for the processes");
    }
    public static int[] Started() {
        const int Most = 4000;
        var b = Marshal.AllocHGlobal(8 + Most * IntPtr.Size);
        try {
            // (3: JobObjectBasicProcessIdList: how many, how many are listed, and those)
            if (!QueryInformationJobObject(job, 3, b, 8 + Most * IntPtr.Size, IntPtr.Zero)) throw new Exception("the processes can not be listed");
            var ids = new int[Marshal.ReadInt32(b, 4)];
            for (int i = 0; i < ids.Length; i++) ids[i] = (int)Marshal.ReadIntPtr(b, 8 + i * IntPtr.Size);
            return ids;
        } finally { Marshal.FreeHGlobal(b); }
    }
    static List<KeyValuePair<IntPtr, string>> Of(int pid) {
        var all = new List<KeyValuePair<IntPtr, string>>();
        EnumWindows(delegate(IntPtr w, IntPtr l) {
            int p; GetWindowThreadProcessId(w, out p);
            if (p == pid && IsWindowVisible(w)) {
                var s = new StringBuilder(300); GetWindowTextW(w, s, 300);
                all.Add(new KeyValuePair<IntPtr, string>(w, s.ToString()));
            }
            return true;
        }, IntPtr.Zero);
        return all;
    }
    public static string[] Titles(int pid) {
        var t = new List<string>(); foreach (var w in Of(pid)) t.Add(w.Value); return t.ToArray();
    }
    // What the X of a window does.
    public static void Close(int pid, string title) {
        foreach (var w in Of(pid)) if (w.Value == title) PostMessageW(w.Key, 0x10, IntPtr.Zero, IntPtr.Zero);
    }
}

// A small web server: `html` at /page, and 404 elsewhere. It remembers what it was asked for.
public class SmokeSite {
    readonly TcpListener l; readonly string html; readonly List<string> asked = new List<string>();
    public readonly int Port;
    public SmokeSite(string address, int port, string html) {
        this.html = html;
        l = new TcpListener(IPAddress.Parse(address), port);
        if (address == "::") l.Server.DualMode = true;
        l.Start();
        Port = ((IPEndPoint)l.LocalEndpoint).Port;
        var t = new Thread(Run); t.IsBackground = true; t.Start();
    }
    public string[] Asked() { lock (asked) return asked.ToArray(); }
    public void Stop() { l.Stop(); }
    void Run() {
        for (;;) {
            TcpClient c;
            try { c = l.AcceptTcpClient(); } catch { return; }
            var t = new Thread(delegate() { try { Answer(c); } catch { } finally { c.Close(); } });
            t.IsBackground = true; t.Start();
        }
    }
    void Answer(TcpClient c) {
        var s = c.GetStream(); s.ReadTimeout = 10000;
        var head = new StringBuilder(); var b = new byte[4096];
        while (head.ToString().IndexOf("\r\n\r\n") < 0) {
            int n = s.Read(b, 0, b.Length); if (n <= 0) return;
            head.Append(Encoding.ASCII.GetString(b, 0, n));
        }
        var line = head.ToString().Split('\r')[0];
        lock (asked) asked.Add(line);
        bool there = html != null && line.StartsWith("GET /page");
        var body = Encoding.UTF8.GetBytes(there ? html : "smoke: another program");
        var h = "HTTP/1.1 " + (there ? "200 OK" : "404 Not Found") + "\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: " + body.Length + "\r\nConnection: close\r\n\r\n";
        var hb = Encoding.ASCII.GetBytes(h);
        s.Write(hb, 0, hb.Length); s.Write(body, 0, body.Length); s.Flush();
    }
}
'@

# --- the program

$Out = (New-Item -ItemType Directory -Force -Path $Out).FullName
$work = Join-Path $Out 'work'
if (Test-Path $work) { Remove-Item $work -Recurse -Force }
New-Item -ItemType Directory -Path $work | Out-Null
# (a copy, so that its processes can be told from any other WolfLite)
$wolf = Join-Path $work 'wolflite-smoke.exe'
Copy-Item (Resolve-Path $Exe) $wolf
foreach ($v in 'WOLFLITE_PORT', 'WOLFLITE_HIDDEN', 'WOLFLITE_DEVTOOLS_PORT', 'WOLFLITE_ENGINE_ARGS', 'WOLFLITE_DATA_DIR') {
    Remove-Item "env:$v" -ErrorAction SilentlyContinue
}
function Use-NewData([string]$Name) {
    $script:data = Join-Path $work "data-$Name"
    New-Item -ItemType Directory -Force -Path $script:data | Out-Null
    $env:WOLFLITE_DATA_DIR = $script:data
}
function Start-Wolf([string]$Name, [string[]]$Arguments = @()) {
    $script:starts++
    $log = Join-Path $Out ('{0:d2}-{1}' -f $script:starts, $Name)
    $how = @{ FilePath = $wolf; PassThru = $true; RedirectStandardOutput = "$log.out.txt"; RedirectStandardError = "$log.err.txt" }
    if ($Arguments.Count) { $how.ArgumentList = $Arguments }
    $p = Start-Process @how
    $null = $p.Handle # (without this its exit code is not kept)
    $p | Add-Member -NotePropertyName Log -NotePropertyValue "$log.err.txt" -PassThru
}
function Get-Printed($P) { [string](Get-Content $P.Log -Raw -ErrorAction SilentlyContinue) }
function Get-Listening([int]$Id) { @(Get-NetTCPConnection -State Listen -OwningProcess $Id -ErrorAction SilentlyContinue) }
function Get-Api([int]$Port, [string]$Path) { Invoke-RestMethod "http://127.0.0.1:$Port$Path" -TimeoutSec 10 }
# The way launch.rs tells a WolfLite from another program
function Test-IsWolf([int]$Port) {
    $u = Get-Api $Port '/api/update'
    $names = $u.PSObject.Properties.Name
    [bool]($u.current -is [string] -and $names -contains 'available' -and $names -contains 'checked_at' -and $names -contains 'progress')
}
# The port on which this process answers, or an error: then nothing after it means anything.
function Wait-Runs($P, [string]$What) {
    $script:found = 0
    $null = Wait-Until 60 {
        if ($P.HasExited) { return $true }
        foreach ($c in (Get-Listening $P.Id)) { if (Test-IsWolf $c.LocalPort) { $script:found = [int]$c.LocalPort; return $true } }
        $false
    }
    if (-not $script:found) {
        $why = if ($P.HasExited) { "it ended with exit code $($P.ExitCode)" } else { "its windows: $([SmokeWindows]::Titles($P.Id) -join ' | ')" }
        throw "$What never answered: $why; it printed: $(if ($P.Log) { Get-Printed $P })"
    }
    Check "$What runs and answers, on port $script:found" $true
    $script:found
}
function Get-Tabs([int]$Port) { @((Get-Api $Port '/api/state').tabs) }
function Wait-Tab([int]$Port, [string]$Url, [int]$Seconds = 20) { Wait-Until $Seconds { (Get-Tabs $Port).url -contains $Url } }
# Starts it once more, which has to end by itself: $true if it did, and well
function Start-Again([string]$Name, [string[]]$Arguments) {
    $p = Start-Wolf $Name $Arguments
    $ended = $p.WaitForExit(30000)
    Check "$Name ends by itself, exit code 0" ($ended -and $p.ExitCode -eq 0) $(if ($ended) { "exit code $($p.ExitCode); $(Get-Printed $p)" } else { "still there after 30 s; windows: $([SmokeWindows]::Titles($p.Id) -join ' | ')" })
    if (-not $ended) { $p.Kill() }
}
# All processes of this program, of the web engine with one of these data folders, and whatever
# else any of them started
function Get-Rest {
    $started = [SmokeWindows]::Started()
    @(Get-CimInstance Win32_Process | Where-Object {
        $_.ProcessId -ne $PID -and ($started -contains [int]$_.ProcessId -or $_.ExecutablePath -eq $wolf -or
            ($_.Name -eq 'msedgewebview2.exe' -and $_.CommandLine -and $_.CommandLine.IndexOf("$work\", [StringComparison]::OrdinalIgnoreCase) -ge 0)) })
}
# It was told to close: it does, and well
function Test-Closes($P, [string]$What = 'it closes') {
    $ended = $P.WaitForExit(20000)
    Check "$What, exit code 0" ($ended -and $P.ExitCode -eq 0) $(if ($ended) { "exit code $($P.ExitCode)$(if ($P.Log) { '; ' + (Get-Printed $P) })" } else { 'still there after 20 s' })
}
function Get-Privates { @(Get-CimInstance Win32_Process -Filter "Name='wolflite-smoke.exe'" | Where-Object { $_.CommandLine -match '--private \d' }) }
# (a private window's folder is deleted by a process that tries for a minute)
function Test-NothingStays([string]$What) {
    $none = Wait-Until 75 { (Get-Rest).Count -eq 0 }
    Check "$What leaves no process behind" $none ((Get-Rest | ForEach-Object { "$($_.Name) $($_.ProcessId)" }) -join ', ')
}
function Remove-Rest {
    foreach ($s in $script:sites) { $s.Stop() }
    $script:sites = @()
    $null = Wait-Until 20 {
        foreach ($r in (Get-Rest)) { Stop-Process -Id $r.ProcessId -Force -ErrorAction SilentlyContinue }
        (Get-Rest).Count -eq 0
    }
    foreach ($v in 'WOLFLITE_PORT', 'WOLFLITE_HIDDEN', 'WOLFLITE_DEVTOOLS_PORT', 'WOLFLITE_ENGINE_ARGS') { Remove-Item "env:$v" -ErrorAction SilentlyContinue }
}
function New-Site([string]$Address, [int]$Port, [string]$Html) {
    $s = New-Object SmokeSite $Address, $Port, $(if ($Html) { $Html } else { [NullString]::Value })
    $script:sites += $s
    $s
}
function Get-FreePort {
    $l = New-Object Net.Sockets.TcpListener ([Net.IPAddress]::Loopback), 0
    $l.Start(); $l.LocalEndpoint.Port; $l.Stop()
}
function Save-Screen([string]$Name) {
    try {
        Add-Type -AssemblyName System.Windows.Forms, System.Drawing
        $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
        $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
        [System.Drawing.Graphics]::FromImage($bmp).CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
        $bmp.Save((Join-Path $Out $Name))
        Note "picture of the desktop: $Name ($($b.Width) x $($b.Height))"
    } catch { Note "no picture of the desktop here: $($_.Exception.Message)" }
}
function Stop-Hard($P) {
    Stop-Process -Id $P.Id -Force
    if (-not $P.WaitForExit(10000)) { throw 'it can not be killed' }
}

# What a page answers to a script, by way of developer tools: `$Is` says which page.
function Get-Eval([int]$Tools, [scriptblock]$Is, [string]$Js) {
    $ws = (@(Get-Api $Tools '/json' | ForEach-Object { $_ }) | Where-Object { $_.type -eq 'page' } | Where-Object $Is | Select-Object -First 1).webSocketDebuggerUrl
    if (-not $ws) { return 'developer tools do not know the page' }
    $ask = @{ id = 1; method = 'Runtime.evaluate'; params = @{ expression = $Js; awaitPromise = $true; returnByValue = $true } } | ConvertTo-Json -Compress -Depth 5
    $c = New-Object Net.WebSockets.ClientWebSocket
    $stop = (New-Object Threading.CancellationTokenSource 20000).Token
    try {
        $null = $c.ConnectAsync([uri]$ws, $stop).GetAwaiter().GetResult()
        $null = $c.SendAsync((New-Object 'ArraySegment[byte]' (, [Text.Encoding]::UTF8.GetBytes($ask))), 'Text', $true, $stop).GetAwaiter().GetResult()
        $b = New-Object 'ArraySegment[byte]' (, (New-Object byte[] 65536))
        $n = $c.ReceiveAsync($b, $stop).GetAwaiter().GetResult().Count
        [Text.Encoding]::UTF8.GetString($b.Array, 0, $n)
    } catch { "no answer in 20 s: $($_.Exception.Message)" } finally { $c.Dispose() }
}

# It makes the Start menu entry point to itself: put back what was there.
$lnk = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\WolfLite.lnk'
$lnkBefore = if (Test-Path $lnk) { [IO.File]::ReadAllBytes($lnk) }

# The page asks WolfLite something the way its page scripts do, and says how that went.
$html = @'
<!doctype html><meta charset="utf-8"><title>Smoke page</title><h1>Smoke page</h1><script>
if (/bridge/.test(location.search)) window.__wlApi("/api/report-title?tab_id=" + window.WL_TAB_ID + "&tok=" + encodeURIComponent(window.WL_TOKEN) + "&title=Said+over+the+bridge");
</script>
'@

# Something that only this own page says, and the end of its title in a tab
$own = [ordered]@{
    '/chrome'    = 'id="setbtn"', ''
    '/start'     = 'id="recents"', 'WolfLite start'
    '/settings'  = '>Settings</h1>', 'settings'
    '/history'   = '>History</h1>', 'history'
    '/bookmarks' = '>Bookmarks</h1>', 'bookmarks'
    '/about'     = '>Principles</h2>', 'about'
    '/import'    = '>Import from another browser</h1>', 'import'
    '/addons'    = '>Add-ons</h1>', 'add-ons'
}

try {
    [SmokeWindows]::Follow()
    if (Get-NetTCPConnection -State Listen -LocalPort 8090 -ErrorAction SilentlyContinue) { throw 'port 8090 is taken: close the WolfLite or the other program that has it' }

    $new = (Get-FileHash $wolf).Hash
    $oldHash = (Get-FileHash $Old).Hash
    $origin = Join-Path $work 'origin.exe'; Copy-Item $wolf $origin
    function State {
        $m = [string](Get-Content "$data\update-pending" -Raw -ErrorAction SilentlyContinue)
        $s = if ($m -match 'starts=(\d+)') { "starts=$($Matches[1])" } else { 'no marker' }
        $h = (Get-FileHash $wolf -ErrorAction SilentlyContinue).Hash
        $w = if ($h -eq $new) { 'new exe' } elseif ($h -eq $oldHash) { 'OLD exe' } else { 'no exe?' }
        $n = @(Get-ChildItem $data -Filter 'update-*' -Name | Where-Object { $_ -ne 'update-pending' } | ForEach-Object { $_ -replace '\d+', 'N' })
        "$s, $w, .old $(Test-Path "$wolf.old"), .bad $(Test-Path "$wolf.bad"), notes [$($n -join ' ')]"
    }
    function Say([string]$t) { Write-Host "SAID: $t" }
    function New-Probation([string]$Name) {
        Remove-Rest
        foreach ($f in $wolf, "$wolf.old", "$wolf.bad") { $null = Wait-Until 15 { Remove-Item $f -Force -ErrorAction SilentlyContinue; -not (Test-Path $f) } }
        Copy-Item $origin $wolf; Copy-Item $Old "$wolf.old"
        Use-NewData $Name
        [IO.File]::WriteAllText("$data\update-pending", "starts=0`nfrom=0.0.1`nto=9.9.9`n")
    }
    function Kill-AtNote($P) {
        # kills it as soon as it has left its note (the join) or, without notes (main), after its first moments
        $t = [Diagnostics.Stopwatch]::StartNew()
        while ($t.ElapsedMilliseconds -lt 1500 -and -not $P.HasExited) { if ([IO.Directory]::GetFiles($data, 'update-start-*').Where({ $_ -match "-$($P.Id)$" }).Count) { break } }
        if (-not $P.HasExited) { try { $P.Kill() } catch { } }
        $null = $P.WaitForExit(10000)
        "$($t.ElapsedMilliseconds) ms, exit code $($P.ExitCode)"
    }
    function Get-Wolves { @(Get-CimInstance Win32_Process -Filter "Name='wolflite-smoke.exe'") }

    Part 'A healthy new version is confirmed' {
        New-Probation 'healthy'
        $one = Start-Wolf 'healthy' @('--after-update')
        $port = Wait-Runs $one 'A: the new version'
        Say "A running: $(State)"
        Start-Again 'A: a second start' @('https://a-link.invalid/')
        Check 'A: opens its address' (Wait-Tab $port 'https://a-link.invalid/')
        Say "A after the second start: $(State)"
        $ok = Wait-Until 45 { -not (Test-Path "$data\update-pending") }
        Check 'A: it is confirmed' ($ok -and -not (Test-Path "$wolf.old")) (State)
        Say "A later: $(State)"
        $null = Get-Api $port '/api/window/close'; Test-Closes $one 'A: closes'
        Say "A closed: $(State)"
    }
    Part 'B crashes at its first moments' {
        New-Probation 'crash'
        foreach ($i in 1, 2) { $p = Start-Wolf "crash-$i" @("https://k$i.invalid/"); Say "B start ${i}: killed after $(Kill-AtNote $p): $(State)"; Remove-Rest }
        $p = Start-Wolf 'crash-3' @('https://k3.invalid/')
        $back = Wait-Until 30 { (Get-FileHash $wolf).Hash -eq $oldHash }
        Say "B start 3: $(State)"
        Check 'B: after two crashes the third start puts the previous version back' $back (State)
        if ($back) {
            $null = $p.WaitForExit(20000)
            $null = Wait-Until 40 { $script:o = Get-Wolves | Select-Object -First 1; $script:o -and (Get-Listening $script:o.ProcessId).Count }
            $q = Get-Process -Id $script:o.ProcessId; $null = $q.Handle
            $port = Wait-Runs $q 'B: the previous version'
            Check 'B: it opens the address' (Wait-Tab $port 'https://k3.invalid/') "$((Get-Tabs $port).url)"
            Say "B at last: $(State); $((Get-Api $port '/api/update').current)"
        }
    }
    Part 'B2 killed after its window was there' {
        New-Probation 'crash2'
        foreach ($i in 1, 2) { $p = Start-Wolf "late-$i"; $null = Wait-Runs $p "B2: start $i"; $null = Wait-Until 30 { [SmokeWindows]::Titles($p.Id) -contains 'WolfLite' }; Say "B2 start ${i} runs: $(State)"; Stop-Hard $p; Remove-Rest; Say "B2 start ${i} killed: $(State)" }
        $p = Start-Wolf 'late-3' @('https://k3.invalid/')
        $back = Wait-Until 30 { (Get-FileHash $wolf).Hash -eq $oldHash }
        Check 'B2: the third start puts the previous version back' $back (State)
        Say "B2 at last: $(State)"
    }
    Part 'C crashes next to one that runs' {
        New-Probation 'beside'
        $one = Start-Wolf 'beside'; $port = Wait-Runs $one 'C: the new version'
        foreach ($i in 1, 2, 3) { $p = Start-Wolf "beside-$i" @('https://x.invalid/'); Say "C start $i beside: killed after $(Kill-AtNote $p): $(State)" }
        Start-Again 'C: a start after them' @('https://c-link.invalid/')
        Check 'C: opens its address' (Wait-Tab $port 'https://c-link.invalid/')
        Check 'C: it is confirmed all the same' (Wait-Until 45 { -not (Test-Path "$data\update-pending") }) (State)
        Check 'C: the new one is in place' ((Get-FileHash $wolf).Hash -eq $new) (State)
    }
    Part 'D closed early' {
        New-Probation 'early'
        foreach ($i in 1..4) { $p = Start-Wolf "early-$i"; $port = Wait-Runs $p "D: start $i"; $null = Wait-Until 30 { [SmokeWindows]::Titles($p.Id) -contains 'WolfLite' }; Start-Sleep 1; $null = Get-Api $port '/api/window/close'; $null = $p.WaitForExit(20000); Say "D start ${i} closed ($($p.ExitCode)): $(State)" }
        Check 'D: closing it early is no failure' ((Get-FileHash $wolf).Hash -eq $new) (State)
    }
    Part 'E its window hangs while it is on probation' {
        New-Probation 'hangs'
        $one = Start-Wolf 'e-hangs'; $port = Wait-Runs $one 'E: the new version'
        $null = Wait-Until 30 { [SmokeWindows]::Titles($one.Id) -contains 'WolfLite' }
        $t = [SmokeWindows]::Hang($one.Id, 'WolfLite')
        foreach ($i in 1, 2, 3) {
            $w = [Diagnostics.Stopwatch]::StartNew()
            $p = Start-Wolf "e-link-$i" @("https://lost$i.invalid/")
            $box = Wait-Until 60 { $p.HasExited -or [SmokeWindows]::Titles($p.Id) -contains "WolfLite can't start" }
            $secs = [int]$w.Elapsed.TotalSeconds
            [SmokeWindows]::Close($p.Id, "WolfLite can't start"); $null = $p.WaitForExit(10000)
            Check "E: link $i gets the message and exit code 1" ($box -and $p.ExitCode -eq 1 -and (Get-Printed $p) -match 'running already, but it does not answer') "$($p.ExitCode) $(Get-Printed $p)"
            Say "E link $i after $secs s: $(State)"
        }
        [SmokeWindows]::GoOn($t)
        Check 'E: the new one is still in place and is confirmed later' ((Wait-Until 60 { -not (Test-Path "$data\update-pending") }) -and (Get-FileHash $wolf).Hash -eq $new) (State)
        Check 'E: nothing opened late' (-not ((Get-Tabs $port).url -match 'lost')) "$((Get-Tabs $port).url)"
    }
    Part 'F the version from before does not end' {
        New-Probation 'oldstays'
        $before = Join-Path $work 'wolflite-before.exe'; Copy-Item $Old $before -Force
        $keep = $wolf; $script:wolf = $before; $one = Start-Wolf 'f-old'; $script:wolf = $keep
        $port = Wait-Runs $one 'F: the version from before'
        Start-Again 'F: the new one next to it' @('https://f-link.invalid/')
        Check 'F: its address is open in the old one' (Wait-Tab $port 'https://f-link.invalid/')
        Say "F: $(State)"
        $w = [Diagnostics.Stopwatch]::StartNew()
        $p = Start-Wolf 'f-new' @('--after-update')
        $box = Wait-Until 90 { $p.HasExited -or [SmokeWindows]::Titles($p.Id) -contains "WolfLite can't start" }
        Say "F after $([int]$w.Elapsed.TotalSeconds) s: ended $($p.HasExited) windows [$([SmokeWindows]::Titles($p.Id) -join '|')]; $(Get-Printed $p); $(State)"
        Check 'F: it says that the old one is still open' ((Get-Printed $p) -match 'from before the update') (Get-Printed $p)
        [SmokeWindows]::Close($p.Id, "WolfLite can't start"); $null = $p.WaitForExit(10000)
        Say "F exit code $($p.ExitCode)"
        $p = Start-Wolf 'f-new-2' @('--after-update'); Start-Sleep 5
        Check 'F: it waits' (-not $p.HasExited -and -not (Get-Listening $p.Id).Count)
        $null = Get-Api $port '/api/window/close'; $null = $one.WaitForExit(20000)
        $null = Wait-Runs $p 'F: once the old one has ended, the new one'
        Say "F: $(State)"
    }
    Part 'G a link while the last window closes' {
        Use-NewData 'closing'
        foreach ($d in 0, 30, 100, 200, 400, 800) {
            $one = Start-Wolf 'g-one'; $port = Wait-Runs $one "G $d ms: the first"
            $null = Wait-Until 30 { [SmokeWindows]::Titles($one.Id) -contains 'WolfLite' }
            [SmokeWindows]::Close($one.Id, 'WolfLite'); Start-Sleep -Milliseconds $d
            $w = [Diagnostics.Stopwatch]::StartNew()
            $two = Start-Wolf 'g-two' @("https://g$d.invalid/")
            $null = $one.WaitForExit(20000)
            $port = Wait-Runs $two "G $d ms: the second"
            Check "G $d ms: it has the address" (Wait-Tab $port "https://g$d.invalid/") "$((Get-Tabs $port).url)"
            Say "G $d ms: first ended $($one.ExitCode), second runs after $([int]$w.Elapsed.TotalSeconds) s"
            $null = Get-Api $port '/api/window/close'; $null = $two.WaitForExit(20000)
        }
    }
    Part 'H a window that is busy for a moment' {
        Use-NewData 'busy'
        $one = Start-Wolf 'h-one'; $port = Wait-Runs $one 'H: the first'
        $null = Wait-Until 30 { [SmokeWindows]::Titles($one.Id) -contains 'WolfLite' }
        $t = [SmokeWindows]::Hang($one.Id, 'WolfLite')
        $two = Start-Wolf 'h-two' @('https://h3.invalid/'); Start-Sleep 3
        Check 'H: nothing opens before it answers' (-not ((Get-Tabs $port).url -match 'h3'))
        [SmokeWindows]::GoOn($t); $null = $two.WaitForExit(15000)
        Check 'H: busy for 3 s: exit code 0 and the address opens' ($two.ExitCode -eq 0 -and (Wait-Tab $port 'https://h3.invalid/')) "$($two.ExitCode) $(Get-Printed $two)"
        $long = 'https://long.invalid/' + ('a' * 30000)
        Start-Again 'H: an address of 30000 characters' @($long)
        Check 'H: it is open' (Wait-Tab $port $long)
        $null = Get-Api $port '/api/window/private?tor=0'
        $null = Wait-Until 40 { (Get-Privates).Count -eq 1 }
        $pv = Get-Process -Id (Get-Privates)[0].ProcessId; $null = $pv.Handle; $pport = Wait-Runs $pv 'H: a private window'
        $null = [SmokeWindows]::NtSuspendProcess($one.Handle)
        $w = [Diagnostics.Stopwatch]::StartNew()
        $r = Get-Api $pport '/api/bookmarks/add?title=z&url=https%3A%2F%2Fz.invalid%2F' | ConvertTo-Json -Compress
        Say "H bookmark from a private window, the first hangs: $r after $([int]$w.Elapsed.TotalSeconds) s"
        $null = [SmokeWindows]::NtResumeProcess($one.Handle)
        $null = Get-Api $pport '/api/bookmarks/add?title=y&url=https%3A%2F%2Fy.invalid%2F'
        Check 'H: a bookmark reaches the first again' (Wait-Until 10 { (Get-Api $port '/api/bookmarks/check?url=https%3A%2F%2Fy.invalid%2F').bookmarked })
    }
    Part 'I six at once on probation' {
        New-Probation 'six'
        $all = 1..6 | ForEach-Object { Start-Wolf "i-$_" @("https://i$_.invalid/") }
        $null = Wait-Until 40 { @($all | Where-Object { $_.HasExited }).Count -ge 5 }
        $left = @($all | Where-Object { -not $_.HasExited })
        Check 'I: one stays' ($left.Count -eq 1) "$($left.Count); codes $($all.ExitCode -join ','); $(($all | ForEach-Object { Get-Printed $_ }) -join ' / ')"
        if ($left.Count) { $port = Wait-Runs $left[0] 'I: that one'; Check 'I: it has all six addresses' (Wait-Until 20 { @((Get-Tabs $port).url -match '//i\d').Count -eq 6 }) "$((Get-Tabs $port).url)" }
        Say "I: $(State)"
    }
} catch {
    Check 'the test runs to its end' $false $_.Exception.Message
} finally {
    Remove-Rest
    # The small files of the data folders, for a look at what went wrong
    foreach ($f in (Get-ChildItem "$work\data-*\*" -File -ErrorAction SilentlyContinue | Where-Object { $_.Length -lt 200KB })) {
        $to = New-Item -ItemType Directory -Force -Path (Join-Path $Out $f.Directory.Name)
        Copy-Item $f.FullName $to.FullName -ErrorAction SilentlyContinue
    }
    if ($lnkBefore) { [IO.File]::WriteAllBytes($lnk, $lnkBefore) } else { Remove-Item $lnk -Force -ErrorAction SilentlyContinue }
    $null = Wait-Until 15 { Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue; -not (Test-Path $work) }
}
if ($script:fails) { Write-Host "SMOKE FAILED ($script:fails failed, $script:passes ok)"; exit 1 }
Write-Host "SMOKE OK ($script:passes checks)"
exit 0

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
# -OtherUser also makes a second Windows user for a while, and needs an administrator.
#
# Nothing here waits for a fixed time: Wait-Until asks again until it is so, or gives up.
# Keep this file plain ASCII: Windows PowerShell may read it with the wrong encoding.
param([Parameter(Mandatory = $true)][string]$Exe, [string]$Out = 'out', [string]$Only, [string]$Exes)
$ErrorActionPreference = 'Stop'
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
    [StructLayout(LayoutKind.Sequential)] struct Box { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] struct Screen { public int Size; public Box All, Work; public uint Flags; }
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr w, out Box b);
    [DllImport("user32.dll")] static extern IntPtr MonitorFromWindow(IntPtr w, uint how);
    [DllImport("user32.dll")] static extern bool GetMonitorInfoW(IntPtr m, ref Screen s);
    // Left, top, right and bottom of the window with this title, and then of its screen without the taskbar
    public static int[] Where(int pid, string title) {
        foreach (var w in Of(pid)) if (w.Value == title) {
            Box b; var s = new Screen(); s.Size = Marshal.SizeOf(typeof(Screen));
            if (GetWindowRect(w.Key, out b) && GetMonitorInfoW(MonitorFromWindow(w.Key, 2), ref s))
                return new int[] { b.L, b.T, b.R, b.B, s.Work.L, s.Work.T, s.Work.R, s.Work.B };
        }
        throw new Exception("no window of that title");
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
foreach ($v in 'WOLFLITE_PORT', 'WOLFLITE_HIDDEN', 'WOLFLITE_DEVTOOLS_PORT', 'WOLFLITE_ENGINE_ARGS', 'WOLFLITE_SLOW_START', 'WEBVIEW2_BROWSER_EXECUTABLE_FOLDER', 'WOLFLITE_DATA_DIR') {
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
    foreach ($v in 'WOLFLITE_PORT', 'WOLFLITE_HIDDEN', 'WOLFLITE_DEVTOOLS_PORT', 'WOLFLITE_ENGINE_ARGS', 'WOLFLITE_SLOW_START', 'WEBVIEW2_BROWSER_EXECUTABLE_FOLDER') { Remove-Item "env:$v" -ErrorAction SilentlyContinue }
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

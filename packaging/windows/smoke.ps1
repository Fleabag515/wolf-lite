# Starts the real LiteWolf on Windows and checks what it does: its own pages, a page in a tab, a
# second start, private windows, ports that are taken, a LiteWolf that was killed, and that
# nothing stays behind. For CI (.github/workflows/shell-windows.yml), like smoke.sh,
# smoke-port.sh and smoke-channel.sh in packaging/linux.
#
#   pwsh -File packaging/windows/smoke.ps1 -Exe rust/target/release/wolf-shell.exe -Out out
#
# It works with a copy of the program and data folders of its own (in OUT\work, deleted at the
# end), but needs port 8090 and shows windows for some minutes: close your own LiteWolf first.
# OUT gets what the program printed, its small data files and a picture of the desktop.
#
# -OtherUser also makes a second Windows user for a while, and needs an administrator.
#
# Nothing here waits for a fixed time: Wait-Until asks again until it is so, or gives up.
# Keep this file plain ASCII: Windows PowerShell may read it with the wrong encoding.
param([Parameter(Mandatory = $true)][string]$Exe, [string]$Out = 'out', [switch]$OtherUser)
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
# (a copy, so that its processes can be told from any other LiteWolf)
$wolf = Join-Path $work 'litewolf-smoke.exe'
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
# The way launch.rs tells a LiteWolf from another program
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
# Its event loop has run: only then does a window that gives no answer count as one that hangs
# (before that, LiteWolf is still starting). A title arrives by way of that loop.
function Wait-Loop([int]$Port) {
    $site = New-Site '127.0.0.1' 0 $html
    $null = Get-Api $Port ('/api/tabs/new?url=' + [uri]::EscapeDataString("http://127.0.0.1:$($site.Port)/page?loop") + '&win=1')
    if (-not (Wait-Until 60 { (Get-Tabs $Port).title -contains 'Smoke page' })) { throw 'no page loads in it' }
}
# The name of the pipe of the LiteWolf with this data folder
function Get-PipeName {
    $hash = [Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes("\\?\$data`0"))
    'wolflite-' + (($hash[0..7] | ForEach-Object { $_.ToString('x2') }) -join '')
}
# A start that has to say that the one that runs does not answer, and to end with exit code 1
function Test-SaysItHangs([string]$What) {
    $p = Start-Wolf 'told-that-it-hangs' @('https://lost.invalid/')
    $said = Wait-Until 60 { $p.HasExited -or (Get-Listening $p.Id).Count -or [SmokeWindows]::Titles($p.Id) -contains "LiteWolf can't start" }
    Check "${What}: a second start says so" ($said -and -not $p.HasExited -and (Get-Printed $p) -match 'running already, but it does not answer') "$(if ($p.HasExited) { "exit code $($p.ExitCode)" }); it listens on: $((Get-Listening $p.Id).LocalPort); $(Get-Printed $p)"
    [SmokeWindows]::Close($p.Id, "LiteWolf can't start")
    $ended = $p.WaitForExit(10000)
    Check "${What}: and ends, exit code 1" ($ended -and $p.ExitCode -eq 1) $(if ($ended) { "exit code $($p.ExitCode)" } else { 'still there after 10 s' })
    if (-not $ended) { $p.Kill() }
}
function Get-Privates { @(Get-CimInstance Win32_Process -Filter "Name='litewolf-smoke.exe'" | Where-Object { $_.CommandLine -match '--private \d' }) }
# (a private window's folder is deleted by a process that tries for a minute)
function Test-NothingStays([string]$What) {
    $none = Wait-Until 75 { (Get-Rest).Count -eq 0 }
    Check "$What leaves no process behind" $none ((Get-Rest | ForEach-Object { "$($_.Name) $($_.ProcessId)" }) -join ', ')
}
function Remove-Rest-Of-It {
    $null = Wait-Until 20 {
        foreach ($r in (Get-Rest)) { Stop-Process -Id $r.ProcessId -Force -ErrorAction SilentlyContinue }
        (Get-Rest).Count -eq 0
    }
}
function Remove-Rest {
    foreach ($s in $script:sites) { $s.Stop() }
    $script:sites = @()
    Remove-Rest-Of-It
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
$lnk = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\LiteWolf.lnk'
$lnkBefore = if (Test-Path $lnk) { [IO.File]::ReadAllBytes($lnk) }

# The page asks LiteWolf something the way its page scripts do, and says how that went.
$html = @'
<!doctype html><meta charset="utf-8"><title>Smoke page</title><h1>Smoke page</h1><script>
if (/bridge/.test(location.search)) window.__wlApi("/api/report-title?tab_id=" + window.WL_TAB_ID + "&tok=" + encodeURIComponent(window.WL_TOKEN) + "&title=Said+over+the+bridge");
</script>
'@

# Something that only this own page says, and the end of its title in a tab
$own = [ordered]@{
    '/chrome'    = 'id="setbtn"', ''
    '/start'     = 'id="recents"', 'LiteWolf start'
    '/settings'  = '>Settings</h1>', 'settings'
    '/history'   = '>History</h1>', 'history'
    '/bookmarks' = '>Bookmarks</h1>', 'bookmarks'
    '/about'     = '>Principles</h2>', 'about'
    '/import'    = '>Import from another browser</h1>', 'import'
    '/addons'    = '>Add-ons</h1>', 'add-ons'
    '/passwords' = '>Passwords</h1>', 'passwords'
}

try {
    [SmokeWindows]::Follow()
    if (Get-NetTCPConnection -State Listen -LocalPort 8090 -ErrorAction SilentlyContinue) { throw 'port 8090 is taken: close the LiteWolf or the other program that has it' }

    Part 'started for the first time' {
        Use-NewData 'first'
        $site = New-Site '127.0.0.1' 0 $html
        $first = Start-Wolf 'first'
        $port = Wait-Runs $first 'the first LiteWolf'
        Check 'it is on 8090' ($port -eq 8090) "$port"
        Check 'its window is there' (Wait-Until 30 { [SmokeWindows]::Titles($first.Id) -contains 'LiteWolf' }) ([SmokeWindows]::Titles($first.Id) -join ' | ')
        $addresses = @((Get-Listening $first.Id).LocalAddress | Sort-Object -Unique)
        Check 'it listens on 127.0.0.1 only' ("$addresses" -eq '127.0.0.1') "$addresses"
        foreach ($path in $own.Keys) {
            $said = try { $r = Invoke-WebRequest "http://127.0.0.1:$port$path" -UseBasicParsing -TimeoutSec 10; "$($r.StatusCode) $($r.Headers['Content-Type']) $($r.Content.Length) $($r.Content -match '(?i)<!doctype html') $($r.Content.Contains($own[$path][0]))" } catch { "$($_.Exception.Message)" }
            Check "own page $path is served" ($said -match '^200 text/html.* \d{3,} True True$') "$said; it should have $($own[$path][0])"
        }
        $status = try { [int](Invoke-WebRequest "http://127.0.0.1:$port/api/history" -Headers @{ 'Sec-Fetch-Site' = 'cross-site'; Origin = 'https://evil.example' } -UseBasicParsing -TimeoutSec 10).StatusCode } catch { [int]$_.Exception.Response.StatusCode }
        Check 'a website can not read the history' ($status -eq 403) "$status"

        # A page in a tab: the web engine runs, and what it says arrives
        $url = "http://127.0.0.1:$($site.Port)/page"
        $tab = (Get-Api $port ('/api/tabs/new?url=' + [uri]::EscapeDataString($url))).tab_id
        $title = Wait-Until 60 { (Get-Tabs $port | Where-Object { $_.id -eq $tab }).title -eq 'Smoke page' }
        Check 'a web page loads in a tab and its title arrives' $title "the tabs: $(Get-Tabs $port | ConvertTo-Json -Compress); the page was asked for: $($site.Asked() -join ', ')"
        $tab = (Get-Api $port ('/api/tabs/new?url=' + [uri]::EscapeDataString("${url}?bridge"))).tab_id
        $title = Wait-Until 30 { (Get-Tabs $port | Where-Object { $_.id -eq $tab }).title -eq 'Said over the bridge' }
        Check 'page scripts are there and reach LiteWolf' $title "the tab: $(Get-Tabs $port | Where-Object { $_.id -eq $tab } | ConvertTo-Json -Compress)"
        Check 'the history knows the page' (Wait-Until 10 { (Get-Api $port '/api/history' | ConvertTo-Json -Depth 5) -match '/page\?bridge' }) (Get-Api $port '/api/history' | ConvertTo-Json -Depth 5 -Compress)
        Check 'its data is in its folder' (Wait-Until 15 { (Test-Path "$data\running.lock") -and (Test-Path "$data\webview\EBWebView") })

        # A second start
        Start-Again 'a second start with an address' @("$url`?second")
        Check 'its address is open in the first' (Wait-Tab $port "$url`?second")
        $all = 1..5 | ForEach-Object { Start-Wolf "five-$_" @("$url`?five=$_") }
        $well = @($all | Where-Object { $_.WaitForExit(30000) -and $_.ExitCode -eq 0 }).Count
        Check 'five starts at once all end well' ($well -eq 5) "$well did"
        $null = Wait-Until 10 { @((Get-Tabs $port).url -like '*five=*').Count -ge 5 }
        $five = @((Get-Tabs $port).url -like '*five=*')
        Check 'and each address is open once' ($five.Count -eq 5 -and @($five | Sort-Object -Unique).Count -eq 5) "$five"

        # A private window
        Start-Again 'a start with --private-window' @('--private-window', "$url`?private")
        Check 'a private window opens' (Wait-Until 40 { (Get-Privates).Count -eq 1 }) "$((Get-Privates).Count)"
        $private = Get-Process -Id (Get-Privates)[0].ProcessId
        $null = $private.Handle
        $pport = Wait-Runs $private 'the private window'
        Check 'it has a window that says so' (Wait-Until 30 { [SmokeWindows]::Titles($private.Id) -contains 'LiteWolf (private)' }) ([SmokeWindows]::Titles($private.Id) -join ' | ')
        $title = Wait-Until 60 { (Get-Tabs $pport | Where-Object { $_.url -eq "$url`?private" }).title -eq 'Smoke page' }
        Check 'the page loads in it' $title "$(Get-Tabs $pport | ConvertTo-Json -Compress)"
        Check 'and only in it' (-not ((Get-Tabs $port).url -like '*?private'))
        Check 'the history does not know' (-not ((Get-Api $port '/api/history' | ConvertTo-Json -Depth 5) -match '\?private'))
        $null = Get-Api $pport '/api/bookmarks/add?title=Kept&url=https%3A%2F%2Fkept.invalid%2F'
        Check 'a bookmark made in it is in the first' (Wait-Until 10 { (Get-Api $port '/api/bookmarks/check?url=https%3A%2F%2Fkept.invalid%2F').bookmarked })
        Save-Screen 'smoke-windows.png'
        $null = Get-Api $pport '/api/window/close'
        Test-Closes $private 'the private window closes'
        Check 'its folder is deleted' (Wait-Until 75 { -not (Test-Path "$data\private") }) ((Get-ChildItem "$data\private" -Recurse -Name -ErrorAction SilentlyContinue | Select-Object -First 8) -join ', ')
        Check 'the first is still there' (-not $first.HasExited -and (Test-IsWolf $port))
        Check 'its toolbar was there all the time' ((Get-Printed $first) -notmatch 'toolbar was gone') (Get-Printed $first)

        # Closed as with the X
        [SmokeWindows]::Close($first.Id, 'LiteWolf')
        Test-Closes $first 'closing its window ends it'
        Test-NothingStays 'closing it'
        Check 'no port was written down: 8090 is the usual one' (-not (Test-Path "$data\port.json"))
    }

    # All of the first window is on the screen, whatever size that has.
    Part 'where the first window is' {
        $env:WOLFLITE_PORT = Get-FreePort
        # Starts it, and returns where its window is (and closes it)
        function Get-Place([string]$What) {
            $p = Start-Wolf 'place'
            $port = Wait-Runs $p $What
            # (it is made ready before the first of its pages asks for anything)
            $null = Wait-Until 30 { (Get-Tabs $port).Count -and (Test-Path "$data\webview\EBWebView") -and [SmokeWindows]::Titles($p.Id) -contains 'LiteWolf' }
            $script:at = [SmokeWindows]::Where($p.Id, 'LiteWolf')
            $l, $t, $r, $b, $wl, $wt, $wr, $wb = $script:at
            $script:is = "the window: $l,$t to $r,$b; the work area: $wl,$wt to $wr,$wb"
            Note "${What}: $script:is"
            Check "${What}: all of its window is on the screen" ($l -ge $wl -and $t -ge $wt -and $r -le $wr -and $b -le $wb -and $r - $l -ge 400 -and $b - $t -ge 300) $script:is
            $null = Get-Api $port '/api/window/close'
            Test-Closes $p
        }
        Use-NewData 'place'
        Get-Place 'started for the first time'
        $before = "$at"
        Get-Place 'started again'
        Check 'it is where it was' ("$at" -eq $before) "$at, before: $before"
        # Where it was the last time, on a screen that was bigger
        $x, $y = $at[4], $at[5]
        [IO.File]::WriteAllText("$data\window.json", "{`"at`":[$($at[6] - 500),$($at[7] - 300)],`"size`":[700,500],`"maximized`":false}")
        Get-Place 'it was partly off the screen'
        Check 'it keeps its size' ($at[2] - $at[0] -eq 700 -and $at[3] - $at[1] -eq 500) $is
        [IO.File]::WriteAllText("$data\window.json", "{`"at`":[$($x + 30),$($y + 20)],`"size`":[9000,7000],`"maximized`":false}")
        Get-Place 'it was bigger than the screen'
        [IO.File]::WriteAllText("$data\window.json", "{`"at`":[$($x + 50),$($y + 40)],`"size`":[700,500],`"maximized`":false}")
        Get-Place 'it was on the screen'
        Check 'it is just there' ("$($at[0..3])" -eq "$($x + 50) $($y + 40) $($x + 750) $($y + 540)") $is
    }

    # The web engine isn't there. (This variable names the folder to take it from.)
    Part 'the window can not be made' {
        Use-NewData 'noengine'
        $env:WEBVIEW2_BROWSER_EXECUTABLE_FOLDER = (New-Item -ItemType Directory -Path "$work\noengine").FullName
        $one = Start-Wolf 'no-engine'
        Check 'without a web engine, it says so in a window' (Wait-Until 40 { [SmokeWindows]::Titles($one.Id) -contains "LiteWolf can't start" }) ($(if ($one.HasExited) { "it ended with $($one.ExitCode); $(Get-Printed $one)" } else { [SmokeWindows]::Titles($one.Id) -join ' | ' }))
        Check 'and prints it, not a panic' ((Get-Printed $one) -match 'could not open its window' -and (Get-Printed $one) -notmatch 'panicked') (Get-Printed $one)
        Save-Screen 'smoke-windows-no-engine.png'
        $two = Start-Wolf 'second-to-one-without-a-window' @('https://lost.invalid/')
        $said = Wait-Until 40 { $two.HasExited -or [SmokeWindows]::Titles($two.Id) -contains "LiteWolf can't start" }
        Check 'while that is up, a second start is not silent either' ($said -and -not $two.HasExited -and (Get-Printed $two) -match 'could not open its window') "$(if ($two.HasExited) { "exit code $($two.ExitCode)" }) $(Get-Printed $two)"
        if (-not $two.HasExited) { $two.Kill() }
        [SmokeWindows]::Close($one.Id, "LiteWolf can't start")
        $ended = $one.WaitForExit(10000)
        Check 'once that is closed it ends, exit code 1' ($ended -and $one.ExitCode -eq 1) $(if ($ended) { "exit code $($one.ExitCode)" } else { 'still there after 10 s' })
        $env:WOLFLITE_PORT = Get-FreePort
        $env:WOLFLITE_HIDDEN = '1'
        $two = Start-Wolf 'no-engine-hidden'
        $ended = $two.WaitForExit(40000)
        Check 'with WOLFLITE_HIDDEN it ends without a window, exit code 1' ($ended -and $two.ExitCode -eq 1) $(if ($ended) { "exit code $($two.ExitCode)" } else { "still there; windows: $([SmokeWindows]::Titles($two.Id) -join ' | ')" })
        Test-NothingStays 'that'
    }

    Part 'killed, and started again' {
        Use-NewData 'killed'
        $site = New-Site '127.0.0.1' 0 $html
        $url = "http://127.0.0.1:$($site.Port)/page"
        $one = Start-Wolf 'to-be-killed'
        $port = Wait-Runs $one 'one that will be killed'
        $null = Get-Api $port ('/api/tabs/new?url=' + [uri]::EscapeDataString($url))
        Check 'a page loads' (Wait-Until 60 { (Get-Tabs $port).title -contains 'Smoke page' })
        Stop-Hard $one
        $two = Start-Wolf 'after-the-kill' # (at once: its engine may still be there)
        $port = Wait-Runs $two 'after a kill, the next one'
        $null = Get-Api $port ('/api/tabs/new?url=' + [uri]::EscapeDataString($url))
        Check 'after a kill, a page loads' (Wait-Until 60 { (Get-Tabs $port).title -contains 'Smoke page' }) "$(Get-Tabs $port | ConvertTo-Json -Compress); $(Get-Printed $two)"
        Start-Again 'after a kill, a second start' @("$url`?again")
        Check 'after a kill, it finds the one that runs' (Wait-Tab $port "$url`?again")

        # Closed and started in the same moment: the new one waits, and runs
        $null = Get-Api $port '/api/window/close'
        $three = Start-Wolf 'while-it-closes'
        Test-Closes $two 'the old one ends'
        $port = Wait-Runs $three 'one that is started while the other closes'
        $null = Get-Api $port ('/api/tabs/new?url=' + [uri]::EscapeDataString($url))
        Check 'and a page loads in it' (Wait-Until 60 { (Get-Tabs $port).title -contains 'Smoke page' }) "$(Get-Tabs $port | ConvertTo-Json -Compress); $(Get-Printed $three)"
        Check 'split view' (Get-Api $port "/api/tabs/split?id=$((Get-Tabs $port)[0].id)").ok
        Check 'dimming pages' ((Get-Api $port '/api/dim/set?on=1&strength=20').level -eq 20)
        Check 'settings are in its folder' (Wait-Until 10 { Test-Path "$data\settings.json" })
        Check 'it looks for other browsers' ($null -ne (Get-Api $port '/api/import/scan'))
        $null = Get-Api $port '/api/window/close'
        Test-Closes $three
        Test-NothingStays 'closing it'
    }

    Part 'another program has port 8090' {
        Use-NewData 'taken'
        $other = New-Site '127.0.0.1' 8090 ''
        $one = Start-Wolf '8090-taken'
        $port = Wait-Runs $one 'with 8090 taken, LiteWolf'
        Check 'it took another port' ($port -ne 8090) "$port"
        $kept = [string](Get-Content "$data\port.json" -Raw -ErrorAction SilentlyContinue)
        Check 'and wrote it down' ($kept.Trim() -eq "$port") "port.json: '$kept'"
        Start-Again 'with 8090 taken, a second start' @('https://second.invalid/')
        Check 'with 8090 taken, it finds the first' (Wait-Tab $port 'https://second.invalid/')
        Check 'the other program was told nothing' (-not ($other.Asked() -match 'invalid|window')) ($other.Asked() -join ', ')
        Stop-Hard $one

        # What was written down is stale: now yet another program has that one
        $null = New-Site '127.0.0.1' $port ''
        $two = Start-Wolf 'both-taken'
        $new = Wait-Runs $two 'with that port taken as well, LiteWolf'
        Check 'it took a third port' ($new -ne 8090 -and $new -ne $port) "$new"
        Start-Again 'with both taken, a second start' @('https://third.invalid/')
        Check 'with both taken, it finds the first' (Wait-Tab $new 'https://third.invalid/')
        $null = Get-Api $new '/api/window/close'
        Test-Closes $two
        Test-NothingStays 'closing it'
    }

    foreach ($address in '0.0.0.0', '::') {
        Part "another program has port 8090 on all addresses ($address)" {
            Use-NewData ('all' + $address.Replace(':', 'v6').Replace('.', ''))
            $null = New-Site $address 8090 ''
            $one = Start-Wolf '8090-taken-everywhere'
            $port = Wait-Runs $one "with 8090 taken on $address, LiteWolf"
            $there = try { (Invoke-WebRequest 'http://127.0.0.1:8090/' -UseBasicParsing -TimeoutSec 10).StatusCode } catch { [int]$_.Exception.Response.StatusCode }
            Check "it leaves 127.0.0.1:8090 to the program on $address" ($port -ne 8090 -and $there -eq 404) "LiteWolf is on $port, 127.0.0.1:8090 answers $there"
            Stop-Hard $one
        }
    }

    Part 'WOLFLITE_PORT is taken' {
        Use-NewData 'asked'
        $busy = New-Site '127.0.0.1' 0 ''
        $env:WOLFLITE_PORT = $busy.Port
        $one = Start-Wolf 'asked-for-port-taken'
        Check 'it says so in a window' (Wait-Until 40 { [SmokeWindows]::Titles($one.Id) -contains "LiteWolf can't start" }) ($(if ($one.HasExited) { "it ended with $($one.ExitCode)" } else { [SmokeWindows]::Titles($one.Id) -join ' | ' }))
        Check 'and prints it' ((Get-Printed $one) -match "can't use port $($busy.Port)") (Get-Printed $one)
        [SmokeWindows]::Close($one.Id, "LiteWolf can't start")
        $ended = $one.WaitForExit(10000)
        Check 'once that is closed it ends, exit code 1' ($ended -and $one.ExitCode -eq 1) $(if ($ended) { "exit code $($one.ExitCode)" } else { 'still there after 10 s' })
        # (what automatic tests use)
        $env:WOLFLITE_HIDDEN = '1'
        $two = Start-Wolf 'asked-for-port-taken-hidden'
        $ended = $two.WaitForExit(40000)
        Check 'with WOLFLITE_HIDDEN it ends without a window, exit code 1' ($ended -and $two.ExitCode -eq 1) $(if ($ended) { "exit code $($two.ExitCode)" } else { "still there; windows: $([SmokeWindows]::Titles($two.Id) -join ' | ')" })
    }

    # What drops down from the toolbar lies over the page, which keeps its size
    Part 'drop-downs over the page' {
        Use-NewData 'drops'
        $site = New-Site '127.0.0.1' 0 $html
        $env:WOLFLITE_PORT = Get-FreePort
        $env:WOLFLITE_DEVTOOLS_PORT = $tools = Get-FreePort
        $one = Start-Wolf 'drops'
        $port = Wait-Runs $one 'a copy to open folders in'
        $folder = (Get-Api $port '/api/bookmarks/folder?title=Folder').id
        foreach ($n in 1..6) { $null = Get-Api $port "/api/bookmarks/add?title=Page$n&in=$folder&before=0&url=https%3A%2F%2Fpage$n.invalid%2F" }
        $page = "http://127.0.0.1:$($site.Port)/page?size"
        $null = Get-Api $port ('/api/tabs/new?url=' + [uri]::EscapeDataString($page))
        if (-not (Wait-Until 60 { (Get-Tabs $port).title -contains 'Smoke page' })) { throw 'the page does not load' }
        function Get-Value([scriptblock]$Is, [string]$Js) { (Get-Eval $tools $Is $Js | ConvertFrom-Json).result.result.value }
        $toolbar = { ([uri]$_.url).AbsolutePath -eq '/chrome' }
        $inPage = { $_.url -eq $page }
        if (-not (Wait-Until 20 { Get-Value $toolbar '!!document.querySelector(".mk[data-id]") && innerHeight === 118' })) { throw "no folder in the bar: $(Get-Eval $tools $toolbar 'innerHeight')" }
        $size = Get-Value $inPage 'window.changed = 0; onresize = () => changed++; innerWidth + "x" + innerHeight + " changed " + changed'
        Check 'the page has a size' ($size -match '^\d{3,}x\d{3,} changed 0$') "$size"
        foreach ($d in @('a folder', '.mk[data-id]', '#menu'), @('the dimming options', '#dimmore', '#dimshelf'), @('the add-ons', '#extbtn', '#shelf')) {
            $null = Get-Value $toolbar "document.querySelector('$($d[1])').click()"
            # (the toolbar's own page has to be tall enough to show all of it)
            $open = Wait-Until 10 { Get-Value $toolbar "(() => { const r = document.querySelector('$($d[2])').getBoundingClientRect(); return r.height > 30 && r.bottom <= innerHeight; })()" }
            Start-Sleep -Milliseconds 700
            Save-Screen "smoke-windows-over-$($d[2].Trim('#')).png"
            $now = Get-Value $inPage 'innerWidth + "x" + innerHeight + " changed " + changed'
            Check "$($d[0]): open over the page, which keeps its size" ($open -and $now -eq $size) "open: $open; $size, then $now"
            $null = Get-Value $toolbar 'for (const e of ["keydown", "keyup"]) document.dispatchEvent(new KeyboardEvent(e, { key: "Escape" }))'
            $shut = Wait-Until 10 { Get-Value $toolbar 'innerHeight === 118' }
            $now = Get-Value $inPage 'innerWidth + "x" + innerHeight + " changed " + changed'
            Check "$($d[0]): Escape closes it, and the page still has that size" ($shut -and $now -eq $size) "closed: $shut; $size, then $now"
        }
        $null = Get-Api $port '/api/window/close'
        Test-Closes $one
    }

    # The password vault: made, used for a login, and what a website gets of it. (All made up.)
    Part 'passwords' {
        Use-NewData 'passwords'
        $login = @'
<!doctype html><meta charset="utf-8"><title>Login page</title><form><input name=user autocomplete=username><input name=pass type=password autocomplete=current-password><button>Log in</button></form>
<form style="opacity:0"><input name=pass2 type=password></form><script>
window.before = []; window.answers = 0;
setInterval(() => { const v = document.querySelector('[name=pass]'); if (v && v.value && !before.length) before.push(v.value); }, 5);
chrome.webview.addEventListener('message', () => answers++); addEventListener('message', () => answers++);
document.forms[0].onsubmit = (e) => { e.preventDefault(); document.forms[0].remove(); document.title = 'You are in'; };
</script>
'@
        $bank = New-Site '127.0.0.1' 0 $login
        $other = New-Site '127.0.0.1' 0 $login
        $env:WOLFLITE_PORT = Get-FreePort
        $env:WOLFLITE_DEVTOOLS_PORT = $tools = Get-FreePort
        $one = Start-Wolf 'passwords'
        $port = Wait-Runs $one 'a copy for passwords'
        function Get-Value([scriptblock]$Is, [string]$Js) { (Get-Eval $tools $Is $Js | ConvertFrom-Json).result.result.value }
        # What the toolbar or a page asks the vault; an error is its kind
        function Ask-Vault([scriptblock]$Is, [string]$What, [string]$More = '{}') {
            Get-Value $Is "wlVault('$What', $More).then((r) => JSON.stringify(r), (e) => 'error ' + (e.kind || e.message))"
        }
        $toolbar = { ([uri]$_.url).AbsolutePath -eq '/chrome' }
        $mine = { $_.url -eq "http://127.0.0.1:$port/passwords" }
        $null = Get-Api $port ('/api/tabs/new?url=' + [uri]::EscapeDataString("http://127.0.0.1:$port/passwords"))
        $shown = Wait-Until 40 { (Get-Value $mine 'document.body.innerText') -match 'Create the vault' }
        Check 'the passwords page offers to make a vault' $shown "$(Get-Value $mine 'document.body.innerText')"
        $said = Ask-Vault $mine 'create' "{ master: 'four made up words' }"
        Check 'a vault is made, and gives its recovery key' ($said -match '"recovery":"[0-9A-Z-]{60,}"') ($said -replace '[0-9A-Z]{4}-', '****-')
        $state = Ask-Vault $mine 'state'
        Check 'it is kept for this Windows user' ($state -match '"protection":"in_process"' -and $state -match '"device_key":"dpapi"' -and (Test-Path "$data\vault\vault")) $state
        $id = (Ask-Vault $mine 'add' "{ title: 'Bank', urls: ['http://localhost:$($bank.Port)/'], username: 'anna', password: 'Made-Up-One' }" | ConvertFrom-Json).id
        Check 'a login is saved' ((Ask-Vault $mine 'list' "{ filter: 'bank' }") -match '"username":"anna"') "$id"

        $there = { $_.url -eq "http://localhost:$($bank.Port)/page" }
        $null = Get-Api $port ('/api/tabs/new?url=' + [uri]::EscapeDataString("http://localhost:$($bank.Port)/page"))
        if (-not (Wait-Until 30 { (Get-Value $there 'document.title') -eq 'Login page' })) { throw 'the login page does not load' }
        Start-Sleep 1
        Check 'nothing is filled by itself' ((Get-Value $there 'JSON.stringify(before)') -eq '[]')
        $null = Get-Value $toolbar 'openPasswords()'
        $panel = Wait-Until 10 { (Get-Value $toolbar 'document.getElementById("menu").innerText') -match 'anna' }
        Start-Sleep 1
        Save-Screen 'smoke-windows-passwords.png'
        Check 'the toolbar has the login for this site' $panel "$(Get-Value $toolbar 'document.getElementById("menu").innerText')"
        $null = Get-Value $toolbar 'document.querySelector("#menu .pw-who").click()'
        $values = 'JSON.stringify([...document.querySelectorAll("input")].map((e) => e.value))'
        $filled = Wait-Until 10 { (Get-Value $there $values) -eq '["anna","Made-Up-One",""]' }
        Check 'a click there fills it in, and not the field that can not be seen' $filled "$(Get-Value $there $values) $(Get-Value $toolbar 'document.getElementById("menu").innerText')"
        $world = Get-Value $there '[typeof wlLogin, typeof wlSaid, "wlWatches" in window, "wlVault" in window].join()'
        Check 'the page sees nothing of what filled it' ($world -eq 'undefined,undefined,false,false') "$world"
        $said = Get-Value $there 'chrome.webview.postMessage("wlvault" + JSON.stringify({ c: "list", filter: "", i: 1 })); new Promise((r) => setTimeout(() => r(answers), 2000))'
        Check 'nor does the vault answer it' ("$said" -eq '0') "$said"

        # Logging in with another password: it is offered, and saved after the click only
        $null = Get-Value $there 'document.querySelector("[name=user]").value = "ben"; document.querySelector("[name=pass]").value = "Made-Up-Two"; document.forms[0].requestSubmit()'
        $offer = Wait-Until 15 { (Get-Value $toolbar 'document.getElementById("passoffer").hidden ? "" : document.getElementById("passoffer").innerText') -match 'Save this password' }
        Check 'after a login, saving is offered' $offer "$(Get-Value $there 'document.title')"
        Check 'and nothing is saved yet' ((Ask-Vault $mine 'list' "{ filter: 'ben' }") -eq '{"logins":[]}')
        $null = Get-Value $toolbar 'document.querySelector("#passoffer form").requestSubmit()'
        Check 'with a click it is' (Wait-Until 10 { (Ask-Vault $mine 'list' "{ filter: 'ben' }") -match '"username":"ben"' })

        $far = { $_.url -eq "http://localhost:$($other.Port)/page" }
        $null = Get-Api $port ('/api/tabs/new?url=' + [uri]::EscapeDataString("http://localhost:$($other.Port)/page"))
        if (-not (Wait-Until 30 { (Get-Value $far 'document.title') -eq 'Login page' })) { throw 'the other login page does not load' }
        $said = Ask-Vault $toolbar 'fill' "{ id: '$id', other_host: true, other_target: true }"
        Start-Sleep 1
        Check 'another origin gets nothing' ($said -eq 'error wrong_site' -and (Get-Value $far $values) -eq '["","",""]') "$said $(Get-Value $far $values)"
        $null = Get-Api $port '/api/window/close'
        Test-Closes $one

        $two = Start-Wolf 'passwords-again'
        $port = Wait-Runs $two 'the same copy again'
        $null = Get-Api $port ('/api/tabs/new?url=' + [uri]::EscapeDataString("http://127.0.0.1:$port/passwords"))
        $locked = Wait-Until 40 { (Get-Value $mine 'document.body.innerText') -match 'Your passwords are locked' }
        Check 'started again, it is locked' ($locked -and (Ask-Vault $mine 'list' "{ filter: '' }") -eq 'error locked')
        $said = Ask-Vault $mine 'unlock' "{ master: 'four made up words' }"
        Check 'the master password opens it' ($said -match '"ok":true' -and (Ask-Vault $mine 'show' "{ id: '$id' }") -eq '{"password":"Made-Up-One"}') "$said"
        $null = Get-Api $port '/api/window/close'
        Test-Closes $two
        $leak = @(Get-ChildItem $data -File | Select-String -SimpleMatch 'Made-Up-' -List)
        Check 'no password is in its small files or in what it printed' (-not $leak.Count -and "$(Get-Printed $one)$(Get-Printed $two)" -notmatch 'Made-Up-') "$($leak.Path)"
    }

    # Websites are https, and on the internet: the engine has more rules for those than for a page
    # from this computer. Looked at with developer tools, as the page isn't ours.
    Part 'page scripts on a website' {
        Use-NewData 'website'
        # And an add-on that changes every page of this computer. It may not get at LiteWolf's own ones: the engine
        # leaves 127.0.0.1 alone, whatever the port (see engine() in main.rs).
        $site = New-Site '127.0.0.1' 0 $html
        $addon = (New-Item -ItemType Directory -Path "$work\addon").FullName
        [IO.File]::WriteAllText("$addon\manifest.json", '{"manifest_version":3,"name":"smoke","version":"1","content_scripts":[{"matches":["http://localhost/*","http://127.0.0.1/*"],"js":["c.js"],"run_at":"document_end"}]}')
        [IO.File]::WriteAllText("$addon\c.js", 'document.title = "Changed by an add-on"')
        $env:WOLFLITE_ENGINE_ARGS = "--load-extension=$addon"
        $env:WOLFLITE_PORT = Get-FreePort
        $env:WOLFLITE_DEVTOOLS_PORT = $tools = Get-FreePort
        $one = Start-Wolf 'website'
        $port = Wait-Runs $one 'a copy with a port of its own'
        # LiteWolf's own pages in the engine: each shows its text, and the toolbar its buttons
        $shows = '[document.title, document.body.innerText.trim().length > 20, document.body.getBoundingClientRect().height > 100].join("|")'
        foreach ($path in @($own.Keys) -ne '/chrome') {
            $null = Get-Api $port ('/api/tabs/new?url=' + [uri]::EscapeDataString("http://127.0.0.1:$port$path"))
            $want = [regex]::Escape($own[$path][1]) + '|true|true"'
            $want = $want.Replace('|', '\|')
            $shown = Wait-Until 30 { ($script:said = Get-Eval $tools { ([uri]$_.url).AbsolutePath -eq $path } $shows) -match $want }
            Check "own page $path shows in a tab" $shown $script:said
        }
        $shown = Wait-Until 30 { ($script:said = Get-Eval $tools { ([uri]$_.url).AbsolutePath -eq '/chrome' } '"" + (document.getElementById("setbtn").getBoundingClientRect().width > 10)') -match '"true"' }
        Check 'the toolbar shows its buttons' $shown $script:said
        $tab = (Get-Api $port '/api/tabs/new?url=https%3A%2F%2Fexample.com%2F').tab_id
        if (-not (Wait-Until 45 { (Get-Tabs $port | Where-Object { $_.id -eq $tab }).title -eq 'Example Domain' })) {
            Note 'example.com did not load, so page scripts on a website were not looked at'
            Write-Host '::warning::smoke.ps1: example.com did not load, so page scripts on a website were not looked at'
        } else {
            $js = 'window.__wlApi("/api/report-title?tab_id=" + WL_TAB_ID + "&tok=" + encodeURIComponent(WL_TOKEN) + "&title=Said+by+a+website").then(JSON.stringify)'
            $said = Get-Eval $tools { $_.url -eq 'https://example.com/' } $js
            Check 'page scripts reach LiteWolf from an https website' (Wait-Until 5 { (Get-Tabs $port | Where-Object { $_.id -eq $tab }).title -eq 'Said by a website' }) $said
            Save-Screen 'smoke-windows-website.png'
        }
        $other = (Get-Api $port ('/api/tabs/new?url=' + [uri]::EscapeDataString("http://localhost:$($site.Port)/page"))).tab_id
        # (if the engine doesn't take the test add-on any more, this needs another way to give it one)
        $taken = Wait-Until 30 { (Get-Tabs $port | Where-Object { $_.id -eq $other }).title -eq 'Changed by an add-on' }
        Check 'the engine takes the test add-on' $taken "$(Get-Tabs $port | Where-Object { $_.id -eq $other } | ConvertTo-Json -Compress)"
        if ($taken) {
            $mine = (Get-Api $port ('/api/tabs/new?url=' + [uri]::EscapeDataString("http://127.0.0.1:$($site.Port)/page"))).tab_id
            $title = Wait-Until 20 { (Get-Tabs $port | Where-Object { $_.id -eq $mine }).title -eq 'Smoke page' }
            Check 'an add-on can not change what is on 127.0.0.1' ($title -and -not (Wait-Until 2 { (Get-Tabs $port | Where-Object { $_.id -eq $mine }).title -ne 'Smoke page' })) "$(Get-Tabs $port | Where-Object { $_.id -eq $mine } | ConvertTo-Json -Compress)"
        }
        $null = Get-Api $port '/api/window/close'
        Test-Closes $one
        Test-NothingStays 'closing it'
    }

    # Private windows share one folder for the web engine, which wants to be started the same way
    # by all of them.
    Part 'more than one private window' {
        Use-NewData 'privates'
        $site = New-Site '127.0.0.1' 0 $html
        $url = "http://127.0.0.1:$($site.Port)/page"
        $first = Start-Wolf 'privates'
        $port = Wait-Runs $first 'the one they are opened from'
        $ports = @{}
        foreach ($n in 1, 2) {
            $null = Get-Api $port ('/api/window/private?url=' + [uri]::EscapeDataString("${url}?private=$n"))
            $null = Wait-Until 40 { ($script:newest = Get-Privates | Where-Object { -not $ports.ContainsKey([int]$_.ProcessId) } | Select-Object -First 1) }
            if (-not $script:newest) { throw "private window $n did not start: $(Get-Printed $first)" }
            $new = Get-Process -Id $script:newest.ProcessId
            $null = $new.Handle
            $pport = Wait-Runs $new "private window $n"
            Check "a page loads in private window $n" (Wait-Until 60 { (Get-Tabs $pport).title -contains 'Smoke page' }) "$(if ($new.HasExited) { "it ended with exit code $($new.ExitCode)" }) $(Get-Printed $first)"
            $ports[[int]$new.Id] = $pport
        }
        Check 'both are there' ((Get-Privates).Count -eq 2) "$((Get-Privates).Count)"
        Save-Screen 'smoke-windows-privates.png'
        # One takes the place of another (what "Hide my address" does)
        $old = Get-Privates | Select-Object -First 1
        $null = Get-Api $ports[[int]$old.ProcessId] '/api/window/private?instead=1&tor=0'
        Check 'one is replaced by another' (Wait-Until 60 { $now = Get-Privates; $now.Count -eq 2 -and $now.ProcessId -notcontains $old.ProcessId }) "$((Get-Privates).Count) are there; $(Get-Printed $first)"
        foreach ($p in Get-Privates) {
            $listens = @(Get-Listening $p.ProcessId)
            if ($listens.Count) { $null = Get-Api $listens[0].LocalPort '/api/window/close' }
        }
        Check 'they close' (Wait-Until 30 { (Get-Privates).Count -eq 0 })
        Check 'their folder is deleted' (Wait-Until 75 { -not (Test-Path "$data\private") })
        $null = Get-Api $port '/api/window/close'
        Test-Closes $first 'the one they were opened from closes'
        Test-NothingStays 'closing it'
    }

    # One that runs and does not answer: no second one in the same data folder, and no silence
    # either. All of it hangs, or (more likely) only its window.
    foreach ($how in 'all of it', 'only its window', 'all of it, with WOLFLITE_PORT') {
        Part "one that hangs: $how" {
            Use-NewData ('hangs-' + $how.Length)
            if ($how -match 'PORT') { $env:WOLFLITE_PORT = Get-FreePort }
            $one = Start-Wolf 'hangs'
            $port = Wait-Runs $one 'one that will hang'
            $thread = $null
            if ($how -eq 'only its window') {
                if (-not (Wait-Until 30 { [SmokeWindows]::Titles($one.Id) -contains 'LiteWolf' })) { throw 'it has no window' }
                Wait-Loop $port
                $thread = [SmokeWindows]::Hang($one.Id, 'LiteWolf')
                Check 'the rest of it still answers' (Test-IsWolf $port)
            } else { $null = [SmokeWindows]::NtSuspendProcess($one.Handle) }
            $two = Start-Wolf 'second-to-one-that-hangs' @('https://lost.invalid/')
            $said = Wait-Until 60 { $two.HasExited -or [SmokeWindows]::Titles($two.Id) -contains "LiteWolf can't start" }
            $what = if ($two.HasExited) { "it ended with exit code $($two.ExitCode)" } else { "its windows: $([SmokeWindows]::Titles($two.Id) -join ' | ')" }
            Check 'a second start says so in a window' ($said -and -not $two.HasExited) "$what; it printed: $(Get-Printed $two)"
            Check 'and prints it' ((Get-Printed $two) -match 'running already, but it does not answer') (Get-Printed $two)
            Save-Screen "smoke-windows-hangs-$($how.Length).png"
            [SmokeWindows]::Close($two.Id, "LiteWolf can't start")
            $ended = $two.WaitForExit(10000)
            Check 'once that is closed it ends, exit code 1' ($ended -and $two.ExitCode -eq 1) $(if ($ended) { "exit code $($two.ExitCode)" } else { 'still there after 10 s' })
            if ($thread) { [SmokeWindows]::GoOn($thread) } else { $null = [SmokeWindows]::NtResumeProcess($one.Handle) }
            Check 'the first goes on' (Wait-Until 20 { Test-IsWolf $port })
            Start-Again 'and a start after that' @('https://found.invalid/')
            Check 'opens its address in it' (Wait-Tab $port 'https://found.invalid/')
            Check 'what was said to have failed did not open later' (-not ((Get-Tabs $port).url -contains 'https://lost.invalid/'))
            $null = Get-Api $port '/api/window/close'
            Test-Closes $one 'and closes'
            Test-NothingStays 'closing it'
        }
    }
    # It is started once more while the first is still on its way to its first window, which takes
    # longer than anybody waits for an answer. That is not one that hangs.
    Part 'a start that takes long' {
        Use-NewData 'slow'
        $site = New-Site '127.0.0.1' 0 $html
        $url = "http://127.0.0.1:$($site.Port)/page"
        $env:WOLFLITE_PORT = Get-FreePort
        $env:WOLFLITE_SLOW_START = '25'
        $since = [DateTime]::UtcNow
        $one = Start-Wolf 'slow-start'
        $port = Wait-Runs $one 'one that takes long to start'
        Remove-Item env:WOLFLITE_SLOW_START
        Start-Again 'a second start meanwhile, with an address' @("$url`?early")
        Start-Again 'a second start meanwhile, without one' @()
        $said = Get-Api $port ('/api/window/start?private=0&url=' + [uri]::EscapeDataString("$url`?port"))
        Check 'over the port it takes an address as well' ($said.wolflite -is [string]) "$($said | ConvertTo-Json -Compress)"
        $titles = [SmokeWindows]::Titles($one.Id)
        Check 'all that while it had no window yet' (-not $one.HasExited -and $titles -notcontains 'LiteWolf') "after $([int]([DateTime]::UtcNow - $since).TotalSeconds) s: $($titles -join ' | ')"
        Check 'then both windows are there' (Wait-Until 60 { @([SmokeWindows]::Titles($one.Id) -eq 'LiteWolf').Count -eq 2 }) ([SmokeWindows]::Titles($one.Id) -join ' | ')
        # (the first address went to the first window, the other to the one that came then)
        foreach ($what in @('early', 1), @('port', 2)) {
            $shown = Wait-Until 60 { @((Get-Api $port "/api/state?win=$($what[1])").tabs | Where-Object { $_.url -eq "$url`?$($what[0])" -and $_.title -eq 'Smoke page' }).Count -eq 1 }
            Check "and the page that was asked for ($($what[0])) is open in window $($what[1]), once" $shown "$((Get-Api $port "/api/state?win=$($what[1])").tabs | ConvertTo-Json -Compress)"
        }
        # From now on silence does mean that it hangs
        $thread = [SmokeWindows]::Hang($one.Id, 'LiteWolf')
        $two = Start-Wolf 'second-to-one-that-started-slowly' @('https://lost.invalid/')
        $said = Wait-Until 60 { $two.HasExited -or [SmokeWindows]::Titles($two.Id) -contains "LiteWolf can't start" }
        Check 'if it hangs after that, a second start says so' ($said -and -not $two.HasExited -and (Get-Printed $two) -match 'running already, but it does not answer') "$(if ($two.HasExited) { "exit code $($two.ExitCode)" }) $(Get-Printed $two)"
        if (-not $two.HasExited) { $two.Kill() }
        [SmokeWindows]::GoOn($thread)
        Stop-Hard $one
    }

    # Closed while it still starts, and started again at once. What that one was started for must
    # not go down with the first, whichever of the two runs in the end.
    Part 'closed while it starts, and started again' {
        $site = New-Site '127.0.0.1' 0 $html
        $url = "http://127.0.0.1:$($site.Port)/page"
        # The LiteWolf that runs now, but not the private windows: @(process, port)
        function Get-Running {
            foreach ($p in @(Get-CimInstance Win32_Process -Filter "Name='litewolf-smoke.exe'" | Where-Object { $_.CommandLine -notmatch '--private \d' })) {
                foreach ($c in (Get-Listening $p.ProcessId)) { if (Test-IsWolf $c.LocalPort) { return [int]$p.ProcessId, [int]$c.LocalPort } }
            }
        }
        foreach ($n in 1..4) {
            Use-NewData "closed-early-$n"
            $one = Start-Wolf 'closed-early'
            $until = [DateTime]::UtcNow.AddSeconds(60)
            while ([SmokeWindows]::Titles($one.Id) -notcontains 'LiteWolf' -and [DateTime]::UtcNow -lt $until) { Start-Sleep -Milliseconds 5 }
            [SmokeWindows]::Close($one.Id, 'LiteWolf')
            $two = Start-Wolf 'after-an-early-close' @("$url`?again=$n")
            $open = Wait-Until 60 { $id, $script:port = Get-Running; @(Get-Tabs $script:port | Where-Object { $_.url -eq "$url`?again=$n" -and $_.title -eq 'Smoke page' }).Count -eq 1 }
            Check "closed as soon as it has a window ($n): the address of the next start is open" $open "the first: $(if ($one.HasExited) { "exit code $($one.ExitCode)" } else { 'runs' }), the second: $(if ($two.HasExited) { "exit code $($two.ExitCode)" } else { 'runs' }); $(Get-Printed $one) $(Get-Printed $two)"
            Remove-Rest-Of-It
        }
        # The same, and surely before its event loop runs
        foreach ($how in 'an address', 'nothing', 'nothing and then an address', 'a private window') {
            Use-NewData ('closed-earlier-' + $how.Length)
            $env:WOLFLITE_PORT = Get-FreePort
            $env:WOLFLITE_SLOW_START = '12'
            $one = Start-Wolf 'closed-before-its-window'
            $port = Wait-Runs $one "one that is closed early, and started again with $how,"
            Remove-Item env:WOLFLITE_SLOW_START
            $null = Get-Api $port '/api/window/close'
            if ($how -match 'and then') { Start-Again 'the start with nothing' @() }
            Start-Again "the start with $how" @(switch -Regex ($how) { 'an address$' { "$url`?early" } 'a private window' { '--private-window'; "$url`?early" } })
            Check 'the first had no window until then' ([SmokeWindows]::Titles($one.Id) -notcontains 'LiteWolf')
            if ($how -eq 'a private window') {
                Check 'the private window opens' (Wait-Until 60 { (Get-Privates).Count -eq 1 })
                Test-Closes $one 'and the first closes'
                Check 'the private window stays' ((Get-Privates).Count -eq 1)
            } else {
                Check 'there is a window' (Wait-Until 60 { [SmokeWindows]::Titles($one.Id) -contains 'LiteWolf' })
                if ($how -match 'an address$') {
                    Check 'with that address, once' (Wait-Until 60 { @(Get-Tabs $port | Where-Object { $_.url -eq "$url`?early" -and $_.title -eq 'Smoke page' }).Count -eq 1 }) "$(if ($one.HasExited) { "exit code $($one.ExitCode)" }) $(Get-Printed $one)"
                } else { Wait-Loop $port }
                Check 'and only one' (@([SmokeWindows]::Titles($one.Id) -eq 'LiteWolf').Count -eq 1) ([SmokeWindows]::Titles($one.Id) -join ' | ')
                $null = Get-Api $port '/api/window/close'
                Test-Closes $one 'closed once more, it ends'
            }
            Remove-Rest-Of-It
        }
    }

    # It never gets as far as its first window. For a minute that is a slow start, and then it hangs.
    Part 'a start that takes too long' {
        Use-NewData 'stuck'
        $env:WOLFLITE_PORT = Get-FreePort
        $env:WOLFLITE_SLOW_START = '85'
        $since = [DateTime]::UtcNow
        $one = Start-Wolf 'stuck'
        $port = Wait-Runs $one 'one that gets stuck while it starts'
        Remove-Item env:WOLFLITE_SLOW_START
        Start-Again 'a start in the first minute' @('https://early.invalid/')
        $null = Wait-Until 70 { ([DateTime]::UtcNow - $since).TotalSeconds -gt 62 }
        Test-SaysItHangs 'after a minute without a window'
        Check 'all that while it had no window' ([SmokeWindows]::Titles($one.Id) -notcontains 'LiteWolf') "$([int]([DateTime]::UtcNow - $since).TotalSeconds) s"
        Check 'if there is one after all, what was accepted opens' ((Wait-Until 60 { [SmokeWindows]::Titles($one.Id) -contains 'LiteWolf' }) -and (Wait-Tab $port 'https://early.invalid/'))
        Wait-Loop $port
        Check 'and what was refused does not' (-not ((Get-Tabs $port).url -contains 'https://lost.invalid/')) "$((Get-Tabs $port).url)"
        Start-Again 'a start after that' @('https://found.invalid/')
        Check 'opens its address' (Wait-Tab $port 'https://found.invalid/')
        Stop-Hard $one
    }

    # Whether one runs is known by a lock on a file. If that can't be opened, it is still no
    # reason to run two in one folder.
    Part 'the lock can not be opened' {
        Use-NewData 'nolock'
        $null = New-Item -ItemType Directory "$data\running.lock"
        $one = Start-Wolf 'no-lock'
        $port = Wait-Runs $one 'one without a lock'
        Wait-Loop $port
        Start-Again 'without a lock, a second start' @('https://second.invalid/')
        Check 'it finds the first by its port' (Wait-Tab $port 'https://second.invalid/')
        $thread = [SmokeWindows]::Hang($one.Id, 'LiteWolf')
        Test-SaysItHangs 'without a lock, its window hangs'
        [SmokeWindows]::GoOn($thread)
        $null = [SmokeWindows]::NtSuspendProcess($one.Handle)
        Test-SaysItHangs 'without a lock, all of it hangs'
        $null = [SmokeWindows]::NtResumeProcess($one.Handle)
        Stop-Hard $one
        Remove-Rest-Of-It

        # A program that says nothing, while no LiteWolf runs with that folder, can't be told from
        # one that hangs. One that answers can.
        $other = New-Site '127.0.0.1' 8090 ''
        $one = Start-Wolf 'no-lock-and-8090-taken'
        $port = Wait-Runs $one 'without a lock and with 8090 taken by another program, LiteWolf'
        Check 'it took another port' ($port -ne 8090) "$port"
        Stop-Hard $one
        $other.Stop()
        Remove-Rest-Of-It

        # Another program has the file for itself, for a moment, and then for longer
        Use-NewData 'lock-held'
        $file = [IO.File]::Open("$data\running.lock", 'OpenOrCreate', 'ReadWrite', 'None')
        try {
            $one = Start-Wolf 'lock-held'
            $port = Wait-Runs $one 'one whose lock another program holds'
            Check 'it says so' ((Get-Printed $one) -match 'is one running already') (Get-Printed $one)
            Wait-Loop $port
            Check 'it has no pipe' (-not ([IO.Directory]::GetFiles('\\.\pipe\') -like "*$(Get-PipeName)"))
        } finally { $file.Dispose() }
        Check 'once the lock is free, it has one' (Wait-Until 20 { [IO.Directory]::GetFiles('\\.\pipe\') -like "*$(Get-PipeName)" })
        Start-Again 'a second start then' @('https://second.invalid/')
        Check 'finds the first' (Wait-Tab $port 'https://second.invalid/')
        $null = [SmokeWindows]::NtSuspendProcess($one.Handle)
        Test-SaysItHangs 'its lock was held for a while, and it hangs'
        $null = [SmokeWindows]::NtResumeProcess($one.Handle)
        $null = Get-Api $port '/api/window/close'
        Test-Closes $one
    }

    # Its pipe can't be made (here: another program has one of that name). The next start finds it
    # by its port, and if that doesn't answer either, it is still no reason to run a second one.
    Part 'one without a pipe' {
        Use-NewData 'nopipe'
        $pipe = New-Object IO.Pipes.NamedPipeServerStream (Get-PipeName), 'InOut', 1
        try {
            $one = Start-Wolf 'no-pipe'
            $port = Wait-Runs $one 'one without a pipe'
            Check 'it says that it has none' ((Get-Printed $one) -match 'no channel for other windows') (Get-Printed $one)
            Check 'its window is there' (Wait-Until 30 { [SmokeWindows]::Titles($one.Id) -contains 'LiteWolf' })
            Start-Again 'without a pipe, a second start' @('https://second.invalid/')
            Check 'without a pipe, it finds the first by its port' (Wait-Tab $port 'https://second.invalid/')
            $null = [SmokeWindows]::NtSuspendProcess($one.Handle)
            $two = Start-Wolf 'second-to-one-without-a-pipe-that-hangs' @('https://lost.invalid/')
            $said = Wait-Until 60 { $two.HasExited -or (Get-Listening $two.Id).Count -or [SmokeWindows]::Titles($two.Id) -contains "LiteWolf can't start" }
            Check 'if that hangs, no second one runs in its folder' ($said -and -not $two.HasExited -and -not (Get-Listening $two.Id).Count) "it listens on: $((Get-Listening $two.Id).LocalPort); $(Get-Printed $two)"
            Check 'and it is said' ((Get-Printed $two) -match 'running already, but it does not answer') (Get-Printed $two)
            [SmokeWindows]::Close($two.Id, "LiteWolf can't start")
            $ended = $two.WaitForExit(10000)
            Check 'once that is closed it ends, exit code 1' ($ended -and $two.ExitCode -eq 1) $(if ($ended) { "exit code $($two.ExitCode)" } else { 'still there after 10 s' })
            $null = [SmokeWindows]::NtResumeProcess($one.Handle)
        } finally { $pipe.Dispose() }
    }

    # All who are signed in to a computer share its ports. What you open is not for the LiteWolf of
    # somebody else.
    if ($OtherUser) { Part 'another user runs LiteWolf' {
        $name = 'litewolf-smoke'
        $word = 'Aa1!' + [guid]::NewGuid().ToString('N').Substring(0, 10)
        $null = net.exe user $name $word /add
        if ($LASTEXITCODE) { throw 'the second user can not be made' }
        try {
            $null = icacls.exe $work /grant "${name}:(OI)(CI)M" /T /Q
            $who = New-Object Management.Automation.PSCredential $name, (ConvertTo-SecureString $word -AsPlainText -Force)
            # Starts it as that user, with a data folder of their own, and returns its process
            function Start-Theirs([string]$Data, [string]$Log, [string]$Address) {
                $before = @(Get-Rest | ForEach-Object { [int]$_.ProcessId })
                $line = "/d /s /c `"set `"WOLFLITE_DATA_DIR=$work\$Data`"&& `"$wolf`" $Address > `"$work\$Log.txt`" 2>&1`""
                $null = Start-Process cmd.exe -ArgumentList $line -Credential $who -WorkingDirectory $work -WindowStyle Hidden -PassThru
                $null = Wait-Until 30 { ($script:theirs = Get-Rest | Where-Object { $_.ExecutablePath -eq $wolf -and $before -notcontains [int]$_.ProcessId } | Select-Object -First 1) }
                if (-not $script:theirs) { throw "that user's LiteWolf did not start: $(Get-Content "$work\$Log.txt" -Raw -ErrorAction SilentlyContinue)" }
                $owner = (Invoke-CimMethod $script:theirs -MethodName GetOwner).User
                Check "it runs as the other user ($Log)" ($owner -eq $name) "$owner"
                $p = Get-Process -Id $script:theirs.ProcessId
                $null = $p.Handle
                $p | Add-Member -NotePropertyName Log -NotePropertyValue "$work\$Log.txt" -PassThru
            }
            foreach ($d in 'theirs-1', 'theirs-2') {
                $null = New-Item -ItemType Directory -Force "$work\$d"
                $null = icacls.exe "$work\$d" /grant "${name}:(OI)(CI)F" /Q
            }

            $first = Start-Theirs 'theirs-1' 'other-user-first' ''
            $port1 = Wait-Runs $first "the other user's LiteWolf"
            Check 'theirs is on 8090' ($port1 -eq 8090) "$port1"
            Use-NewData 'mine-1'
            $mine = Start-Wolf 'mine-next-to-theirs' @('https://mine.invalid/')
            $port = Wait-Runs $mine 'ours, next to it,'
            Check 'it took another port' ($port -ne $port1) "$port"
            Check 'our address is open in ours' (Wait-Tab $port 'https://mine.invalid/') "$(Get-Tabs $port | ConvertTo-Json -Compress)"
            Check 'and not in theirs' (-not ((Get-Tabs $port1).url -contains 'https://mine.invalid/')) "$((Get-Tabs $port1).url)"
            Start-Again 'our second start' @('https://mine-again.invalid/')
            Check 'it finds ours' (Wait-Tab $port 'https://mine-again.invalid/')
            Stop-Hard $mine; Stop-Hard $first
            Remove-Rest

            # The other way round. (That user is no administrator, and may not see who we are.)
            Use-NewData 'mine-2'
            $mine = Start-Wolf 'mine-first'
            $port = Wait-Runs $mine 'ours, started first,'
            Check 'ours is on 8090' ($port -eq 8090) "$port"
            $second = Start-Theirs 'theirs-2' 'other-user-second' 'https://theirs.invalid/'
            $port2 = Wait-Runs $second "the other user's, next to ours,"
            Check 'theirs took another port' ($port2 -ne $port) "$port2"
            Check 'their address is open in theirs' (Wait-Tab $port2 'https://theirs.invalid/')
            Check 'and not in ours' (-not ((Get-Tabs $port).url -contains 'https://theirs.invalid/')) "$((Get-Tabs $port).url)"
        } finally {
            Remove-Rest
            Get-ChildItem "$work\other-user-*.txt" -ErrorAction SilentlyContinue | Copy-Item -Destination $Out -ErrorAction SilentlyContinue
            $null = net.exe user $name /delete
        }
    } }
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
# (all of them are some 271, or 251 without a second user: raise this along with them)
if ($script:passes -lt $(if ($OtherUser) { 266 } else { 246 })) { Write-Host "SMOKE FAILED (only $script:passes checks ran)"; exit 1 }
Write-Host "SMOKE OK ($script:passes checks)"
exit 0

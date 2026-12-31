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
param([Parameter(Mandatory = $true)][string]$Exe, [string]$Out = 'out')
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
# All processes of this program and of the web engine with one of these data folders
function Get-Rest([string]$Folder = $work) {
    @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe' OR Name='wolflite-smoke.exe'" | Where-Object {
        $_.ExecutablePath -eq $wolf -or ($_.CommandLine -and $_.CommandLine.IndexOf("$Folder\", [StringComparison]::OrdinalIgnoreCase) -ge 0) })
}
function Get-Privates { @(Get-CimInstance Win32_Process -Filter "Name='wolflite-smoke.exe'" | Where-Object { $_.CommandLine -match '--private \d' }) }
function Test-NothingStays([string]$What) {
    $none = Wait-Until 30 { (Get-Rest).Count -eq 0 }
    Check "$What leaves no process of WolfLite or the web engine behind" $none ((Get-Rest | ForEach-Object { "$($_.Name) $($_.ProcessId)" }) -join ', ')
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

# It makes the Start menu entry point to itself: put back what was there.
$lnk = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\WolfLite.lnk'
$lnkBefore = if (Test-Path $lnk) { [IO.File]::ReadAllBytes($lnk) }

# The page asks WolfLite something the way its page scripts do, and says how that went.
$html = @'
<!doctype html><meta charset="utf-8"><title>Smoke page</title><h1>Smoke page</h1><script>
if (/bridge/.test(location.search)) window.__wlApi("/api/report-title?tab_id=" + window.WL_TAB_ID + "&tok=" + encodeURIComponent(window.WL_TOKEN) + "&title=Said+over+the+bridge");
</script>
'@
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public static class Th {
  [DllImport("kernel32.dll")] public static extern IntPtr OpenThread(uint a, bool i, uint id);
  [DllImport("kernel32.dll")] public static extern uint SuspendThread(IntPtr h);
  [DllImport("kernel32.dll")] public static extern uint ResumeThread(IntPtr h);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr w, out int pid);
}
'@
foreach ($i in 1..3) {
    Part "only the window hangs, $i" {
        Use-NewData "ui$i"
        $one = Start-Wolf 'ui'
        $port = Wait-Runs $one 'one whose window will hang'
        $null = Wait-Until 30 { [SmokeWindows]::Titles($one.Id) -contains 'WolfLite' }
        Start-Sleep 3
        $w = [Th]::FindWindowW([NullString]::Value, 'WolfLite'); $p = 0; $tid = [Th]::GetWindowThreadProcessId($w, [ref]$p)
        $h = [Th]::OpenThread(2, $false, $tid)
        Write-Host "PROBE window of process $p (WolfLite is $($one.Id)), thread $tid, suspend said $([Th]::SuspendThread($h))"
        $t = [Diagnostics.Stopwatch]::StartNew()
        $two = Start-Wolf 'ui-second' @('https://lost.invalid/')
        $null = Wait-Until 60 { $two.HasExited -or [SmokeWindows]::Titles($two.Id) -contains "WolfLite can't start" }
        Write-Host "PROBE only the window hangs: after $([int]$t.Elapsed.TotalSeconds) s: ended=$($two.HasExited) code=$(if ($two.HasExited) { $two.ExitCode }) windows=$([SmokeWindows]::Titles($two.Id) -join ' | ') printed=[$(Get-Printed $two)]"
        $null = [Th]::ResumeThread($h)
        Start-Sleep 3
        Write-Host "PROBE after it goes on, the address is open: $((Get-Tabs $port).url -contains 'https://lost.invalid/')"
    }
}
exit 0

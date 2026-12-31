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
$sabexe = $env:SAB_EXE
function Say-Procs([string]$What) {
    $all = @(Get-CimInstance Win32_Process)
    $e = @($all | Where-Object Name -eq 'msedgewebview2.exe')
    $m = @(Get-Rest)
    Write-Host "PROBE $What : engine processes on the machine $($e.Count), of these matched by Get-Rest $(@($m | Where-Object Name -eq 'msedgewebview2.exe').Count); WolfLite matched $(@($m | Where-Object Name -eq 'wolflite-smoke.exe').Count)"
    foreach ($x in $e) { if ($m.ProcessId -notcontains $x.ProcessId) { Write-Host "PROBE   not matched: $($x.CommandLine)" } }
}
$before = @(Get-Process).Id
Part 'positive control' {
    Use-NewData 'control'
    $site = New-Site '127.0.0.1' 0 $html
    $one = Start-Wolf 'control'
    $port = Wait-Runs $one 'control'
    $null = Get-Api $port ('/api/tabs/new?url=' + [uri]::EscapeDataString("http://127.0.0.1:$($site.Port)/page"))
    $null = Wait-Until 30 { (Get-Tabs $port).title -contains 'Smoke page' }
    Say-Procs 'while it runs'
    Write-Host "PROBE history: $(Get-Api $port '/api/history' | ConvertTo-Json -Depth 5 -Compress)"
    $null = Get-Api $port '/api/window/private?url='
    $null = Wait-Until 40 { (Get-Privates).Count -eq 1 }
    Start-Sleep 5
    Write-Host "PROBE the private folder exists while a private window is open: $(Test-Path "$data\private")"
    foreach ($p in Get-Privates) { $l = @(Get-Listening $p.ProcessId); if ($l.Count) { $null = Get-Api $l[0].LocalPort '/api/window/close' } }
    $null = Wait-Until 30 { (Get-Privates).Count -eq 0 }
    $null = Get-Api $port '/api/window/close'
    $null = $one.WaitForExit(20000)
    Test-NothingStays 'control'
    Say-Procs 'after it closed'
    Write-Host "PROBE new processes of any name: $((Get-Process | Where-Object { $before -notcontains $_.Id } | ForEach-Object { "$($_.Name)/$($_.Id)" }) -join ', ')"
}
foreach ($round in 1..6) {
    Part "six cold starts at once, round $round" {
        Use-NewData "cold$round"
        $site = New-Site '127.0.0.1' 0 $html
        $all = 1..6 | ForEach-Object { Start-Wolf "cold-$round-$_" @("http://127.0.0.1:$($site.Port)/page?n=$_") }
        $ok = Wait-Until 60 { @($all | Where-Object { -not $_.HasExited }).Count -eq 1 }
        $left = @($all | Where-Object { -not $_.HasExited })
        $codes = ($all | ForEach-Object { if ($_.HasExited) { $_.ExitCode } else { 'runs' } }) -join ','
        Check "one of six runs (round $round)" ($ok -and @($all | Where-Object { $_.HasExited -and $_.ExitCode -ne 0 }).Count -eq 0) "$codes; $(($left | ForEach-Object { [SmokeWindows]::Titles($_.Id) }) -join ' | '); $(($all | ForEach-Object { Get-Printed $_ }) -join ' ')"
        $port = Wait-Runs $left[0] 'the one'
        $null = Wait-Until 15 { @((Get-Tabs $port).url -like '*page?n=*').Count -ge 6 }
        $u = @((Get-Tabs $port).url -like '*page?n=*')
        Check "all six addresses are open once (round $round)" ($u.Count -eq 6 -and @($u | Sort-Object -Unique).Count -eq 6) "$u"
    }
}
Part 'hang with WOLFLITE_PORT' {
    Use-NewData 'hangport'
    $env:WOLFLITE_PORT = Get-FreePort
    $env:WOLFLITE_HIDDEN = '1'
    $one = Start-Wolf 'hangport'
    $port = Wait-Runs $one 'hangport'
    $null = [SmokeWindows]::NtSuspendProcess($one.Handle)
    $t = [Diagnostics.Stopwatch]::StartNew()
    $two = Start-Wolf 'hangport-second'
    $null = $two.WaitForExit(60000)
    Write-Host "PROBE hang with WOLFLITE_PORT: exit $($two.ExitCode) after $($t.Elapsed.TotalSeconds) s, printed: $(Get-Printed $two)"
    $null = [SmokeWindows]::NtResumeProcess($one.Handle)
}
Part 'hang, how long until it says so' {
    Use-NewData 'hangtime'
    $one = Start-Wolf 'hangtime'
    $port = Wait-Runs $one 'hangtime'
    $null = [SmokeWindows]::NtSuspendProcess($one.Handle)
    $t = [Diagnostics.Stopwatch]::StartNew()
    $two = Start-Wolf 'hangtime-second'
    $null = Wait-Until 60 { [SmokeWindows]::Titles($two.Id) -contains "WolfLite can't start" }
    Write-Host "PROBE hang: the message came after $($t.Elapsed.TotalSeconds) s, printed: $(Get-Printed $two)"
    $null = [SmokeWindows]::NtResumeProcess($one.Handle)
}
foreach ($kind in 'constant switch', 'own port in the switch', 'no shop declared') {
    Part "what an add-on may do: $kind" {
        Use-NewData ('addon' + $kind.Length)
        if ($kind -ne 'constant switch') { Copy-Item $sabexe $wolf -Force }
        $env:WOLFSAB = if ($kind -eq 'own port in the switch') { 'oldswitch' } elseif ($kind -eq 'no shop declared') { 'noshop' }
        $site = New-Site '127.0.0.1' 0 $html
        $env:WOLFLITE_PORT = $mine = Get-FreePort
        $dir = (New-Item -ItemType Directory -Path "$work\ext$($kind.Length)").FullName
        [IO.File]::WriteAllText("$dir\manifest.json", '{"manifest_version":3,"name":"smoke","version":"1","permissions":["webRequest"],"host_permissions":["http://localhost/*","http://127.0.0.1/*"],"background":{"service_worker":"bg.js"}}')
        $js = @'
const R = 'http://localhost:SITE/page?r=';
const say = s => fetch(R + encodeURIComponent(s));
const seen = new Set();
chrome.webRequest.onBeforeRequest.addListener(d => { const u = d.url.split('?')[0]; if (d.initiator === location.origin || seen.has(u) || seen.size > 12) return; seen.add(u); say('SAW ' + u + ' of ' + d.initiator); }, { urls: ['http://127.0.0.1/*'] });
async function f(n, u) { try { const r = await fetch(u); const t = await r.text(); await say('FETCH ' + n + ' ' + r.status + ' ' + t.slice(0, 60)); } catch (e) { await say('FETCH ' + n + ' ERR ' + e); } }
(async () => {
  await f('site by localhost', 'http://localhost:SITE/page');
  await f('site by 127.0.0.1', 'http://127.0.0.1:SITE/page');
  await f('own history', 'http://127.0.0.1:MINE/api/history');
  await f('own page', 'http://127.0.0.1:MINE/settings');
})();
'@
        [IO.File]::WriteAllText("$dir\bg.js", $js.Replace('SITE', "$($site.Port)").Replace('MINE', "$mine"))
        $env:WOLFLITE_ENGINE_ARGS = "--load-extension=$dir"
        $one = Start-Wolf 'ext'
        $port = Wait-Runs $one 'ext'
        $null = Get-Api $port ('/api/tabs/new?url=' + [uri]::EscapeDataString("http://127.0.0.1:$($site.Port)/page?plain"))
        $null = Wait-Until 30 { @($site.Asked() -like '*own%20page*').Count -gt 0 }
        $null = Get-Api $port '/api/tabs/new?url='
        Start-Sleep 4
        foreach ($a in $site.Asked()) { Write-Host "PROBE [$kind] $([uri]::UnescapeDataString($a))" }
        $env:WOLFSAB = $null
    }
}
Remove-Rest
if ($script:fails) { exit 1 }
exit 0

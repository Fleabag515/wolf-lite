# Publishes a WolfLite release. Everyone who has WolfLite then gets the Update button.
#
#   powershell -ExecutionPolicy Bypass -File packaging\publish-update.ps1 0.2.0 "What changed, in a sentence or two"
#
# First push the tag v0.2.0 and wait until CI (release-shell.yml) has made the draft
# release. This downloads the draft's files, checks them, signs them with the private key
# on this computer, and asks before it makes the release public (one that is public already
# is only offered as an update). With -Try it stops just before that question and changes
# nothing.
param(
    [Parameter(Mandatory = $true)][string]$Version,
    [Parameter(Mandatory = $true)][string]$Notes,
    [string]$Key = "$env:USERPROFILE\.wolflite\update-signing.key",
    [switch]$Try
)
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"   # Windows PowerShell's progress bar slows downloads down a lot
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$repo = "Fleabag515/wolf-lite"
$api = "https://api.github.com/repos/$repo"
$tag = "v$Version"
if (-not $Try -and $Version -notmatch '^\d+\.\d+\.\d+$') { throw "The version should look like 0.2.0." }
if (-not (Test-Path $Key)) { throw "The private key is not at $Key." }

# The GitHub login that git already uses. It is only sent to GitHub, and never shown.
function Get-GitHubLogin {
    # Asked for from a file: text sent to a program directly can start with an invisible
    # mark (depending on the terminal), and git refuses that.
    $question = [IO.Path]::GetTempFileName()
    [IO.File]::WriteAllText($question, "protocol=https`nhost=github.com`n`n")
    $answer = cmd /c "git credential fill < `"$question`""
    Remove-Item $question
    $line = @($answer) -like "password=*" | Select-Object -First 1
    if (-not $line) { throw "git has no GitHub login on this computer." }
    $line.Substring("password=".Length)
}
$login = "Bearer $(Get-GitHubLogin)"
$asJson = @{ Authorization = $login; Accept = "application/vnd.github+json" }
$asFile = @{ Authorization = $login; Accept = "application/octet-stream" }

$release = (Invoke-RestMethod "$api/releases?per_page=50" -Headers $asJson) | Where-Object { $_.tag_name -eq $tag } | Select-Object -First 1
if (-not $release) { throw "There is no release $tag yet. Push the tag and wait for the release-shell workflow to finish." }

$dir = Join-Path ([IO.Path]::GetTempPath()) "wolflite-$tag"
if (Test-Path $dir) { Remove-Item $dir -Recurse -Force }
New-Item -ItemType Directory $dir | Out-Null
function Save-Asset([string]$name) {
    $asset = $release.assets | Where-Object { $_.name -eq $name }
    if (-not $asset) { throw "The release has no file named $name." }
    $file = Join-Path $dir $name
    Invoke-WebRequest $asset.url -Headers $asFile -OutFile $file -UseBasicParsing
    $file
}

# What the app downloads when it updates itself: the bare program for each system, and the
# .deb for a WolfLite that was installed from one.
$sums = Get-Content (Save-Asset "SHA256SUMS")
$files = @()
$signed = @()
foreach ($choice in @("windows|WolfLite.exe", "windows|wolf-shell-windows-x86_64.exe", "linux|wolf-shell-linux-x86_64", "linux-deb|wolflite-linux-x86_64.deb")) {
    $os, $name = $choice.Split("|")
    if ($signed -contains $os -or @($release.assets | ForEach-Object { $_.name }) -notcontains $name) { continue }
    $file = Save-Asset $name
    $hash = (Get-FileHash $file -Algorithm SHA256).Hash.ToLower()
    if ($sums -notcontains "$hash  $name") { throw "$name is not the file that CI built (its checksum is not in SHA256SUMS)." }
    $files += @("--os", $os, "--arch", "x86_64", "--url", "https://github.com/$repo/releases/download/$tag/$name", "--file", $file)
    $signed += $os
    Write-Host "Checked $name"
}
if ($signed -notcontains "windows") { throw "The release has no program for Windows." }

$text = Join-Path $dir "notes.txt"
$manifest = Join-Path $dir "latest.json"
[IO.File]::WriteAllText($text, $Notes)
& cargo run -q --manifest-path "$PSScriptRoot\..\rust\Cargo.toml" -p wl-update --example sign -- --key $Key --out $manifest --version $Version --notes-file $text @files
if ($LASTEXITCODE -ne 0) { throw "Signing did not work. Nothing was published." }
Write-Host "Signed WolfLite $Version for $($signed -join ' and '): $Notes"

if ($Try) { Write-Host "Nothing was published (-Try). The signed file: $manifest"; exit 0 }
Write-Host ""
$question = if ($release.draft) { "Make WolfLite $Version public and offer it to everyone who has WolfLite?" } else { "Offer WolfLite $Version to everyone who has WolfLite?" }
if ((Read-Host "$question Type yes") -ne "yes") { Write-Host "Nothing was published."; exit 1 }
$release.assets | Where-Object { $_.name -eq "latest.json" } | ForEach-Object { Invoke-RestMethod $_.url -Method Delete -Headers $asJson | Out-Null }
Invoke-RestMethod "https://uploads.github.com/repos/$repo/releases/$($release.id)/assets?name=latest.json" -Method Post -Headers $asJson -ContentType "application/json" -InFile $manifest | Out-Null
Invoke-RestMethod "$api/releases/$($release.id)" -Method Patch -Headers $asJson -ContentType "application/json" -Body "{`"tag_name`":`"$tag`",`"draft`":false,`"prerelease`":false,`"make_latest`":`"true`"}" | Out-Null

# Look at it the way WolfLite does.
$seen = (Invoke-WebRequest "https://github.com/$repo/releases/latest/download/latest.json" -UseBasicParsing).Content
if ($seen -is [byte[]]) { $seen = [Text.Encoding]::UTF8.GetString($seen) }
if ((ConvertFrom-Json $seen).version -ne $Version) { throw "It is public, but GitHub does not serve it as the latest release yet. Check the release page." }
Remove-Item $dir -Recurse -Force
Write-Host "WolfLite $Version is out. Each WolfLite offers it within a day, or 20 seconds after its next start."

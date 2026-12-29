# What -Uninstall -Purge removes from a data folder. Runs the functions of install.ps1 on files made here.
# For Windows PowerShell 5.1 and PowerShell 7, on any system:  pwsh -NoProfile -File tests/purge.ps1
param([string]$Real = "")  # A folder with databases that Lyot made, to check those as well. It is copied.
$ErrorActionPreference = "Stop"
$source = Join-Path (Join-Path (Split-Path $PSScriptRoot) "install") "install.ps1"
$tokens = $errors = $null
$tree = [System.Management.Automation.Language.Parser]::ParseFile($source, [ref]$tokens, [ref]$errors)
if ($errors) { throw "install.ps1 does not parse: $errors" }
foreach ($name in "Test-Link", "Test-Database", "Remove-Files", "Remove-Databases", "Remove-Data") {
  $found = $tree.Find({ param($n) $n -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name }, $true)
  if (-not $found) { throw "install.ps1 has no $name" }
  . ([scriptblock]::Create($found.Extent.Text))
}

function Set-Bytes([string]$Path, [byte[]]$Bytes) { [System.IO.File]::WriteAllBytes($Path, $Bytes) }
function New-Header([string]$Magic, [string]$Id, [int]$Length) {
  $bytes = New-Object byte[] 4096
  [void][System.Text.Encoding]::ASCII.GetBytes($Magic, 0, $Magic.Length, $bytes, 0)
  [void][System.Text.Encoding]::ASCII.GetBytes($Id, 0, $Id.Length, $bytes, 68)
  return , [byte[]]($bytes[0..($Length - 1)])
}
function Assert-Left([string]$Folder, [string[]]$Expected, [string]$What) {
  $left = @(Get-ChildItem -Force -LiteralPath $Folder | ForEach-Object { $_.Name } | Sort-Object)
  if (($left -join " ") -cne (($Expected | Sort-Object) -join " ")) { throw "FAILED: $What. Left: $left" }
  Write-Output "PASS $What"
}

$root = Join-Path ([System.IO.Path]::GetTempPath()) ("lyot-purge-" + [guid]::NewGuid().ToString("N"))
try {
  $lyotHome = Join-Path $root "home"
  $data = Join-Path $root "data"
  $teams = Join-Path $data "teams"
  [void][System.IO.Directory]::CreateDirectory($teams)
  $magic = "SQLite format 3"
  $ours = New-Header $magic "FK01" 4096
  $ends = "", "-wal", "-shm", "-journal"
  $foreign = @{
    "customers.sqlite3" = New-Header $magic "" 4096    # A database without a mark.
    "other.sqlite3"     = New-Header $magic "GPKG" 4096
    "case.sqlite3"      = New-Header $magic "fk01" 4096
    "name.sqlite3"      = New-Header "SQLite format 4" "FK01" 4096
    "short.sqlite3"     = New-Header $magic "FK01" 71
    "fake.sqlite3"      = [System.Text.Encoding]::ASCII.GetBytes("not a database")
    "empty.sqlite3"     = [byte[]]@()
  }
  $kept = @()
  foreach ($folder in $data, $teams) {
    foreach ($end in $ends) { Set-Bytes (Join-Path $folder "default.sqlite3$end") $ours }
    Set-Bytes (Join-Path $folder "just [enough].sqlite3") (New-Header $magic "FK01" 72)
    Set-Bytes (Join-Path $folder "setup.lock") ([byte[]]@())
    foreach ($name in $foreign.Keys) { Set-Bytes (Join-Path $folder $name) $foreign[$name] }
    foreach ($end in $ends[1..3]) {
      # Beside a foreign database, and beside none at all.
      Set-Bytes (Join-Path $folder "customers.sqlite3$end") $ours
      Set-Bytes (Join-Path $folder "orphan.sqlite3$end") $ours
    }
    # The mark alone does not make another name ours.
    Set-Bytes (Join-Path $folder "copy.sqlite3.bak") $ours
  }
  # What team servers in the background left, and a file of the person.
  $run = Join-Path $data "run"
  [void][System.IO.Directory]::CreateDirectory($run)
  foreach ($name in "team-a.log", "team-a.json", "team-a.lock", "team-a.new", "team-a.stop", "setup.lock", "notes.log", "team-a.log.bak") {
    Set-Bytes (Join-Path $run $name) $ours
  }
  $kept = @($foreign.Keys) + @($ends[1..3] | ForEach-Object { "customers.sqlite3$_"; "orphan.sqlite3$_" }) + "copy.sqlite3.bak"
  Remove-Data @($data)
  Assert-Left $teams $kept "foreign databases in the teams folder stay, and Lyot's own go"
  Assert-Left $run @("notes.log", "team-a.log.bak") "records and logs of team servers go, and other files stay"
  Assert-Left $data ($kept + "teams" + "run") "foreign databases in the data folder stay, and Lyot's own go"
  foreach ($folder in $data, $teams) {
    foreach ($name in $foreign.Keys) {
      $now = [System.IO.File]::ReadAllBytes((Join-Path $folder $name))
      if ([System.Convert]::ToBase64String($now) -cne [System.Convert]::ToBase64String($foreign[$name])) { throw "FAILED: $name changed" }
    }
  }
  Write-Output "PASS what stays is unchanged"

  if ($Real) {
    $copy = Join-Path $root "real"
    Copy-Item -Recurse -LiteralPath $Real -Destination $copy
    if (-not (Get-ChildItem -Recurse -Path $copy -Filter "*.sqlite3")) { throw "no databases in $Real" }
    Remove-Data @($copy)
    if (Test-Path -LiteralPath $copy) { throw "FAILED: left $(Get-ChildItem -Recurse -Name -LiteralPath $copy)" }
    Write-Output "PASS databases that Lyot made are gone"
  }
} finally {
  Remove-Item -Recurse -Force -LiteralPath $root -ErrorAction SilentlyContinue
}

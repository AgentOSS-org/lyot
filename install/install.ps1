# Installs signed Lyot programs on 64-bit Windows, with Windows PowerShell 5.1 or PowerShell 7.
#
#   irm https://get.lyot.dev/install.ps1 | iex
#   & ([scriptblock]::Create((irm https://get.lyot.dev/install.ps1))) -Uninstall
#
# -BinDir DIR       where to put lyot.exe (default: %LOCALAPPDATA%\lyot\bin)
# -Version VERSION  latest or a listed vX.Y.Z tag (default: latest)
# -PrintLatest      print the newest signed version without installing it
# -NoRunDemo        plain text only, skip interactive setup
# -Uninstall        remove only unchanged managed programs
# -Purge            with -Uninstall: also remove saved filters, history and
#                   the agent guides that you did not edit
#
# Keep this file ASCII and under 32000 characters: `lyot update` passes it on in a variable.
param(
  [string]$BinDir = "",
  [string]$Version = "latest",
  [switch]$PrintLatest,
  [switch]$NoRunDemo,
  [switch]$Uninstall,
  [switch]$Purge
)

# A scope of its own, so that `irm ... | iex` leaves nothing behind in the window.
& {
Set-StrictMode -Off
$ErrorActionPreference = "Stop"
# Windows PowerShell draws its progress bar for every small piece, which takes longer than the download.
$ProgressPreference = "SilentlyContinue"
# Public release keys maintained by AgentOSS sync-signers.sh.
$AllowedSigners = @'
release@agentoss.org namespaces="agentoss-release" ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBMrdSYLBZWaQgO4WOl00abt04bTMEe2we2Z8uOQH/rYv/XVSTiK42z2TlhLn3ZYpcekBecAFqTJuVkOJ5JvOvLU=
release@agentoss.org namespaces="agentoss-release" ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBPgbvJxlLB1rXyDaTJ2s2CBWQrOzMBv7tqCkdUP9Eo9whoEuFv6HIR+iTS2xruaj7oGCwD0fZz81Mxs/HSFnjiM=
'@
$HostUrl = "https://get.lyot.dev"
$Archive = "lyot-x86_64-pc-windows-msvc.zip"
$Bins = @("lyot.exe", "lyot-server.exe")
$ReceiptName = ".lyot-install.json"
$Utf8 = New-Object System.Text.UTF8Encoding $false
$checkVersion = $false
$interactive = -not $NoRunDemo -and -not $env:CI -and -not $env:NO_COLOR -and
  $env:TERM -ne "dumb" -and -not [Console]::IsInputRedirected -and -not [Console]::IsOutputRedirected

function Show-Step([string]$Label, [string]$Detail) {
  if ($interactive) { Write-Host ("  " + [char]0x2713 + " " + $Label.PadRight(12) + $Detail) }
}

function Stop-Install([string]$Message) { throw "error: $Message" }

function Get-Digest([string]$Path) {
  $sha = [System.Security.Cryptography.SHA256]::Create()
  $file = [System.IO.File]::Open($Path, "Open", "Read", "ReadWrite, Delete")
  try {
    return [System.BitConverter]::ToString($sha.ComputeHash($file)).Replace("-", "").ToLowerInvariant()
  } finally {
    $file.Dispose()
    $sha.Dispose()
  }
}

# As a person has to type it in PowerShell.
function Get-Quoted([string]$Text) {
  if ($Text -match '^[A-Za-z0-9:\\/._-]+$') { return $Text }
  return "'" + ($Text -replace "(['\u2018-\u201B])", '$1$1') + "'"
}

function Save-File([string]$Name) {
  $path = Join-Path $work ($Name -split "/")[-1]
  try {
    Invoke-WebRequest -UseBasicParsing -MaximumRedirection 0 -TimeoutSec 60 -Uri "$HostUrl/$Name" -OutFile $path
  } catch {
    Stop-Install ("cannot download $Name from $($HostUrl -replace '^https?://', ''). Nothing changed. " +
      "Check your connection, then try again. ($($_.Exception.Message))")
  }
  return $path
}

function Find-SshKeygen {
  $found = Get-Command ssh-keygen -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($found) { return $found.Source }
  $builtin = "$env:SystemRoot\System32\OpenSSH\ssh-keygen.exe"
  if (Test-Path -LiteralPath $builtin) { return $builtin }
  Stop-Install ("needs ssh-keygen to check the release signature. In Settings, open Optional features, " +
    "add OpenSSH Client, then run this again.")
}

function Get-Verified([string]$Name) {
  $data = Save-File $Name
  $sig = Save-File "$Name.sig"
  # A pipe from PowerShell can change the signed bytes, so ssh-keygen reads the file itself.
  $options = @{
    FilePath = $keygen
    ArgumentList = "-Y verify -f `"$signers`" -I release@agentoss.org -n agentoss-release -s `"$sig`""
    RedirectStandardInput = $data
    RedirectStandardOutput = "$sig.out"
    RedirectStandardError = "$sig.err"
  }
  $done = Start-Process @options -NoNewWindow -Wait -PassThru
  if ($done.ExitCode -ne 0) {
    if ([System.IO.File]::ReadAllText("$sig.err") -match "(unknown|illegal|invalid) option") {
      Stop-Install "$keygen is too old to check the release signature. Run Windows Update, then try again."
    }
    Stop-Install ("the signature on $Name is not valid. Nothing changed. Try again later. " +
      "If it keeps happening, report it to security@lyot.dev.")
  }
  return [System.IO.File]::ReadAllText($data)
}

function Assert-Tag([string]$Tag) {
  if ($Tag -cnotmatch '^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?\z') { Stop-Install "invalid release tag" }
}

# Whether release $One comes before release $Two. A trial such as v1.2.0-rc.1 comes before v1.2.0.
function Test-Older([string]$One, [string]$Two) {
  $form = '^v([0-9]+)\.([0-9]+)\.([0-9]+)(-[0-9A-Za-z.-]+)?\z'
  $a = [regex]::Match($One, $form)
  $b = [regex]::Match($Two, $form)
  if (-not ($a.Success -and $b.Success)) { return $false }
  foreach ($part in 1, 2, 3) {
    # Compared as text, so that a number of any length is read right.
    $x = $a.Groups[$part].Value.TrimStart("0")
    $y = $b.Groups[$part].Value.TrimStart("0")
    if ($x.Length -ne $y.Length) { return $x.Length -lt $y.Length }
    $order = [string]::CompareOrdinal($x, $y)
    if ($order -ne 0) { return $order -lt 0 }
  }
  return $a.Groups[4].Success -and -not $b.Groups[4].Success
}

function Get-Index {
  $index = Get-Verified "releases.json" | ConvertFrom-Json
  if ($index.schema -ne 1 -or $index.slug -cne "lyot" -or $index.domain -cne "lyot.dev" -or
      $index.download_host -cne "get.lyot.dev") { Stop-Install "wrong release index" }
  Assert-Tag $index.latest
  return $index
}

function Save-Archive($Index, [string]$Tag) {
  $release = @($Index.releases | Where-Object { $_.version -ceq $Tag })
  if ($release.Count -ne 1) { Stop-Install "there is no Lyot $Tag in the release list. Nothing changed." }
  $artifact = @($release[0].artifacts | Where-Object { $_.name -ceq $Archive })
  if ($artifact.Count -ne 1) { Stop-Install "Lyot $Tag has no $Archive. Nothing changed." }
  if ($artifact[0].path -cne "$Tag/$Archive") { Stop-Install "wrong archive path" }
  $sums = Get-Verified "$Tag/SHA256SUMS"
  $path = Save-File "$Tag/$Archive"
  Show-Step "downloaded" "lyot $($Tag.Substring(1))"
  Show-Step "signature" "signed by release@agentoss.org"
  $listed = @([regex]::Matches($sums, "(?m)^([a-f0-9]{64}) [ *]" + [regex]::Escape($Archive) + "\r?$"))
  if ($listed.Count -ne 1 -or $listed[0].Groups[1].Value -cne $artifact[0].sha256) {
    Stop-Install "signed digests disagree"
  }
  if ((Get-Digest $path) -cne $artifact[0].sha256 -or
      (New-Object System.IO.FileInfo $path).Length -ne $artifact[0].bytes) {
    Stop-Install "archive SHA-256 or size mismatch"
  }
  Show-Step "checksum" "matches the signed list"
  return $path
}

# Never uses archive-controlled paths on disk.
function Expand-Bins([string]$Path, [string]$Stage, [string]$Tag) {
  Add-Type -AssemblyName System.IO.Compression
  $want = if (Test-Older $Tag "v0.2.0") { $Bins } else { @($Bins[0]) }
  $file = [System.IO.File]::OpenRead($Path)
  try {
    $zip = New-Object System.IO.Compression.ZipArchive $file
    $seen = @()
    foreach ($entry in $zip.Entries) {
      $name = $entry.FullName -replace '^\./', ''
      if ($name -match '[\\/:]' -or $name -in @("", ".", "..")) { Stop-Install "unsafe archive member" }
      if ($want -notcontains $name) { continue }
      if ($seen -contains $name -or $entry.Length -eq 0) { Stop-Install "duplicate or invalid binary" }
      $seen += $name
      $from = $entry.Open()
      $to = [System.IO.File]::Open((Join-Path $Stage $name), "CreateNew", "Write", "None")
      try { $from.CopyTo($to) } finally { $to.Dispose(); $from.Dispose() }
    }
    if ($seen -notcontains "lyot.exe") { Stop-Install "archive must contain lyot.exe" }
  } finally {
    $file.Dispose()
  }
}

function Test-Link($Item) { return [bool]($Item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) }

function Assert-SafeDirectory {
  $item = Get-Item -Force -LiteralPath $dir
  if (-not $item.PSIsContainer -or (Test-Link $item)) { Stop-Install "$dir must be a directory you own, not a link" }
  # The current account, SYSTEM, Administrators, TrustedInstaller, and whoever creates or owns a file.
  $trusted = @([System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value, "S-1-5-18", "S-1-5-32-544",
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464", "S-1-3-0", "S-1-3-4")
  $sid = [System.Security.Principal.SecurityIdentifier]
  # Get-Acl cannot load when another program starts Windows PowerShell from inside PowerShell 7.
  $acl = New-Object System.Security.AccessControl.DirectorySecurity $dir, "Access, Owner"
  if ($trusted -notcontains $acl.GetOwner($sid).Value) { Stop-Install "$dir must be a directory you own, not a link" }
  # Create, append, delete, change attributes, permissions or owner, and the generic forms of those.
  $write = 0x2 -bor 0x4 -bor 0x10 -bor 0x40 -bor 0x100 -bor 0x10000 -bor 0x40000 -bor 0x80000 -bor 0x10000000 -bor 0x40000000
  foreach ($rule in $acl.GetAccessRules($true, $true, $sid)) {
    if ($rule.AccessControlType -ne "Allow" -or $trusted -contains $rule.IdentityReference.Value) { continue }
    if (([int]$rule.FileSystemRights -band $write) -eq 0) { continue }
    $who = $rule.IdentityReference.Value
    try { $who = $rule.IdentityReference.Translate([System.Security.Principal.NTAccount]).Value } catch { $who = "$who" }
    Stop-Install ("other accounts can write to $dir ($who). Use a folder in your own profile, " +
      "or leave -BinDir out.")
  }
}

# Waits for another run in the same folder. Windows removes the file with this process.
function Enter-Lock {
  $path = Join-Path $dir ".lyot-install.lock"
  # Windows PowerShell cannot choose between two forms of this call when it gets plain text.
  $access = [System.IO.FileAccess]::ReadWrite
  $ends = [System.IO.FileOptions]::DeleteOnClose
  for ($try = 0; ; $try++) {
    try {
      return New-Object System.IO.FileStream $path, "OpenOrCreate", $access, "None", 1, $ends
    } catch {
      $why = $_.Exception.GetBaseException()
      # A folder without write access says the same as a lock file that is just going away.
      if ($why -isnot [System.IO.IOException] -and $try -ge 10) { Stop-Install "cannot write to $dir. ($($why.Message))" }
      if ($try -ge 240) { Stop-Install "another installation in $dir is still running. ($($why.Message))" }
      Start-Sleep -Milliseconds 500
    }
  }
}

# A virus scanner can hold a new file for a moment.
function Move-File([string]$From, [string]$To) {
  for ($try = 0; ; $try++) {
    try {
      [System.IO.File]::Move($From, $To)
      return
    } catch {
      if ($try -ge 20) { Stop-Install "cannot move $From to $To. ($($_.Exception.GetBaseException().Message))" }
      Start-Sleep -Milliseconds 250
    }
  }
}

# Undone from the last to the first when a later step fails.
function Undo-Swaps {
  foreach ($name in $changed) {
    $dest = Join-Path $dir $name
    $old = Join-Path $stage "old-$name"
    if (Test-Path -LiteralPath $dest) { Move-File $dest (Join-Path $stage ("undone-" + [guid]::NewGuid().ToString("N"))) }
    if (Test-Path -LiteralPath $old) { Move-File $old $dest }
  }
}

function Write-Receipt([string]$Path, [string]$Tag, $Hashes, [bool]$PathAdded, $Replacing) {
  $names = { param($Table) ($Bins | Where-Object { $Table[$_] } | ForEach-Object { "`"$_`": `"$($Table[$_])`"" }) -join ", " }
  $text = "{`"version`": `"$Tag`", `"hashes`": {$(& $names $Hashes)}"
  if ($PathAdded) { $text += ", `"path_added`": true" }
  if ($null -ne $Replacing) { $text += ", `"replacing`": {$(& $names $Replacing)}" }
  [System.IO.File]::WriteAllText($Path, "$text}", $Utf8)
}

# Programs of this folder that still run, also when their file was moved aside.
function Get-Running {
  $prefix = $dir.TrimEnd("\") + "\"
  return @(Get-Process -Name "lyot", "lyot-server" -ErrorAction SilentlyContinue | Where-Object {
    $_.Path -and $_.Path.StartsWith($prefix, [System.StringComparison]::OrdinalIgnoreCase)
  } | ForEach-Object { $_.Id } | Sort-Object)
}

# Read and written as it is stored. The ordinary calls would replace %USERPROFILE% and the like for good.
function Get-UserPath {
  $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("Environment")
  if (-not $key) { return "" }
  try { return [string]$key.GetValue("Path", "", "DoNotExpandEnvironmentNames") } finally { $key.Dispose() }
}

function Set-UserPath([string]$Value) {
  $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey("Environment")
  try {
    $kind = "ExpandString"
    if ($key.GetValueNames() -contains "Path") { $kind = $key.GetValueKind("Path") }
    if ($Value) { $key.SetValue("Path", $Value, $kind) } else { $key.DeleteValue("Path", $false) }
  } finally { $key.Dispose() }
  # This call tells open programs that the variables changed. Writing the registry alone does not.
  [Environment]::SetEnvironmentVariable("LYOT_INSTALL_NOTICE", "1", "User")
  [Environment]::SetEnvironmentVariable("LYOT_INSTALL_NOTICE", [NullString]::Value, "User")
}

function Test-SamePath([string]$One, [string]$Two) {
  return [Environment]::ExpandEnvironmentVariables($One).TrimEnd("\") -eq [Environment]::ExpandEnvironmentVariables($Two).TrimEnd("\")
}

function Test-OnPath([string]$List) {
  return [bool]@($List -split ";" | Where-Object { $_ -and (Test-SamePath $_ $dir) }).Count
}

function Update-Lyot([string]$Tag, [string]$ArchivePath) {
  if (-not (Test-Path -LiteralPath $dir)) {
    if (-not $Tag) { return }
    [void][System.IO.Directory]::CreateDirectory($dir)
  }
  Assert-SafeDirectory
  $lock = Enter-Lock
  try {
    foreach ($name in $Bins + $ReceiptName) {
      $dest = Join-Path $dir $name
      if (-not (Test-Path -LiteralPath $dest)) { continue }
      $item = Get-Item -Force -LiteralPath $dest
      if ($item.PSIsContainer -or (Test-Link $item)) { Stop-Install "unsafe destination $dest" }
    }
    $receiptPath = Join-Path $dir $ReceiptName
    $owned = $null
    if (Test-Path -LiteralPath $receiptPath) {
      try { $owned = [System.IO.File]::ReadAllText($receiptPath) | ConvertFrom-Json } catch { $owned = $null }
    }
    # An old release list can be served again long after it was signed. Only a version that
    # was asked for by name may replace a newer one.
    if ($Tag -and $Version -eq "latest" -and $owned -and (Test-Older $Tag "$($owned.version)")) {
      Stop-Install ("the release list names Lyot $Tag as the newest, but Lyot $($owned.version) is installed in $dir. " +
        "Nothing changed. Try again later, or add -Version $($Tag.Substring(1)) to go back to that one.")
    }
    $present = @{}
    foreach ($name in $Bins) {
      $dest = Join-Path $dir $name
      if (-not (Test-Path -LiteralPath $dest)) { continue }
      $present[$name] = Get-Digest $dest
      if (-not $owned -or @($owned.hashes.$name, $owned.replacing.$name) -cnotcontains $present[$name]) {
        Stop-Install "refusing to replace or remove unmanaged or modified $dest"
      }
    }
    if (-not $present.Count) { $state.First = $true }
    $pathAdded = [bool]($owned -and $owned.path_added)
    # Only a program that is ours, as checked above.
    if ($Purge -and $present[$Bins[0]]) { Remove-Guides (Join-Path $dir $Bins[0]) }
    $state.Running = Get-Running
    # Left by a run that was stopped, or by one that replaced a program while it ran.
    foreach ($old in @(Get-ChildItem -Force -Directory -LiteralPath $dir -Filter ".lyot-stage-*")) {
      if (-not (Test-Link $old)) { Remove-Item -Recurse -Force -LiteralPath $old.FullName -ErrorAction SilentlyContinue }
    }
    $stage = Join-Path $dir (".lyot-stage-" + [guid]::NewGuid().ToString("N"))
    $state.Stage = $stage
    [void][System.IO.Directory]::CreateDirectory($stage)
    $changed = @()
    try {
      if ($Tag) {
        Expand-Bins $ArchivePath $stage $Tag
        # Its signature was checked. Whether it runs here is known only now, and the
        # programs that work are still in place. Windows may also refuse to start it at all.
        $options = @{
          FilePath = Join-Path $stage $Bins[0]
          ArgumentList = "--version"
          RedirectStandardOutput = Join-Path $work "starts.out"
          RedirectStandardError = Join-Path $work "starts.err"
        }
        $started = $null
        try { $started = Start-Process @options -NoNewWindow -Wait -PassThru } catch { }
        if (-not $started -or $started.ExitCode -ne 0) {
          Stop-Install "Lyot $Tag does not start on this computer. Nothing changed."
        }
        if ($checkVersion -and ([IO.File]::ReadAllText($options.RedirectStandardOutput)).Trim() -cne "lyot $($Tag.Substring(1))") {
          Stop-Install "Lyot $Tag reported the wrong version. Nothing changed."
        }
        $hashes = @{}
        foreach ($name in $Bins) {
          $staged = Join-Path $stage $name
          if (Test-Path -LiteralPath $staged) { $hashes[$name] = Get-Digest $staged }
        }
        # A new copy goes on the PATH. An update respects what the person did with it since.
        # A first installation that was stopped replaced nothing, and may not have come to the PATH.
        $new = -not $owned -or ($owned.replacing -and -not @($owned.replacing.PSObject.Properties).Count)
        $addPath = $new -and -not (Test-OnPath (Get-UserPath))
        $pathAdded = $pathAdded -or $addPath
        # This receipt goes first and lists the old files too, so whatever a power
        # cut leaves behind still counts as ours and can be installed over.
        Write-Receipt (Join-Path $stage "first") $Tag $hashes $pathAdded $present
        Write-Receipt (Join-Path $stage "final") $Tag $hashes $pathAdded $null
      }
      # A program that runs can be moved aside, but not replaced or deleted.
      $steps = @()
      if ($Tag) { $steps += , @($ReceiptName, "first") }
      foreach ($name in $Bins) { $steps += , @($name, $name) }
      $steps += , @($ReceiptName, "final")
      foreach ($step in $steps) {
        $name, $from = $step
        $dest = Join-Path $dir $name
        $aside = Join-Path $stage "old-$name"
        if ($changed -contains $name) { $aside = Join-Path $stage "first-$name" }
        if (Test-Path -LiteralPath $dest) { Move-File $dest $aside }
        if ($changed -notcontains $name) { $changed = @($name) + $changed }
        if ($Tag) {
          $src = Join-Path $stage $from
          if (Test-Path -LiteralPath $src) { Move-File $src $dest }
        }
      }
      if ($Tag -and $addPath) {
        $list = (Get-UserPath).TrimEnd(";")
        Set-UserPath $(if ($list) { "$list;$dir" } else { $dir })
      } elseif (-not $Tag -and $pathAdded) {
        $list = @((Get-UserPath) -split ";" | Where-Object { $_ -and -not (Test-SamePath $_ $dir) })
        Set-UserPath ($list -join ";")
      }
      $changed = @()
    } finally {
      if ($changed) { Undo-Swaps }
      Remove-Item -Recurse -Force -LiteralPath $stage -ErrorAction SilentlyContinue
    }
  } finally {
    $lock.Dispose()
  }
}

# It keeps every guide if one was edited.
function Remove-Guides([string]$Program) {
  # Windows PowerShell would take a line on stderr for an error of this script.
  $ErrorActionPreference = "Continue"
  try { & $Program skill uninstall *> $null } catch { }
  $global:LASTEXITCODE = 0
}

# The folders with saved filters and history. Stops at one that is not safe to empty,
# before anything has changed.
function Find-Data {
  $ends = [char[]]"\/"
  $mark = [string][System.IO.Path]::DirectorySeparatorChar
  foreach ($path in (Join-Path $lyotHome "data"), $env:LYOT_HOME) {
    if (-not $path) { continue }
    # A path such as \\?\C:\Users would not look like the home folder below.
    if ($path -match '^[\\/]{2}[.?][\\/]' -or $path -match '(^|[\\/])\.\.?([\\/]|$)' -or $path -match '^[A-Za-z]:([^\\/]|$)' -or
        -not [System.IO.Path]::IsPathRooted($path)) {
      Stop-Install "the data folder $path must be a full path without . or .. in it. Nothing changed."
    }
    $full = [System.IO.Path]::GetFullPath($path).TrimEnd($ends)
    # A drive, the home folder, or a folder that holds it, such as C:\Users.
    if ($full -eq [System.IO.Path]::GetPathRoot($path).TrimEnd($ends) -or
        ($env:USERPROFILE.TrimEnd($ends) + $mark).StartsWith($full + $mark, [System.StringComparison]::OrdinalIgnoreCase)) {
      Stop-Install "refusing to purge $path. Nothing changed."
    }
    # Lyot itself never uses a path through a link.
    for ($at = $full; $at; $at = [System.IO.Path]::GetDirectoryName($at)) {
      $item = Get-Item -Force -LiteralPath $at -ErrorAction SilentlyContinue
      if ($item -and (Test-Link $item)) {
        Stop-Install "$at in the path to the data folder is a link, so -Purge leaves it alone. Nothing changed."
      }
    }
    if ([System.IO.File]::Exists($full)) { Stop-Install "the data folder $full is a file. Nothing changed." }
    if ([System.IO.Directory]::Exists($full)) { $full }
  }
}

# Removes the files with these names, and the folder if it is empty then. Never goes through a link.
function Remove-Files([string]$Folder, [string]$Names) {
  $item = Get-Item -Force -LiteralPath $Folder -ErrorAction SilentlyContinue
  if (-not $item -or -not $item.PSIsContainer -or (Test-Link $item)) { return }
  foreach ($file in @(Get-ChildItem -Force -File -LiteralPath $Folder -ErrorAction SilentlyContinue)) {
    if ($file.Name -notmatch $Names -or (Test-Link $file)) { continue }
    try { [System.IO.File]::Delete($file.FullName) } catch { }
  }
  try { [System.IO.Directory]::Delete($Folder) } catch { }
}

# Whether Lyot made this database. SQLite starts each one with its own name, and Lyot marks its own
# with an application_id, FK01, at byte 68.
function Test-Database([string]$Path) {
  $head = New-Object byte[] 72
  $have = 0
  try {
    $file = New-Object System.IO.FileStream $Path, "Open", "Read", "ReadWrite, Delete"
    try {
      while ($have -lt 72 -and ($more = $file.Read($head, $have, 72 - $have)) -gt 0) { $have += $more }
    } finally { $file.Dispose() }
  } catch { return $false }
  $text = [System.Text.Encoding]::ASCII
  return $have -eq 72 -and [System.BitConverter]::ToString($head, 0, 16) -ceq [System.BitConverter]::ToString($text.GetBytes("SQLite format 3`0")) -and
    [System.BitConverter]::ToString($head, 68, 4) -ceq [System.BitConverter]::ToString($text.GetBytes("FK01"))
}

# Removes the databases that Lyot made, each with the files that SQLite keeps beside it.
function Remove-Databases([string]$Folder) {
  $item = Get-Item -Force -LiteralPath $Folder -ErrorAction SilentlyContinue
  if (-not $item -or -not $item.PSIsContainer -or (Test-Link $item)) { return }
  foreach ($file in @(Get-ChildItem -Force -File -LiteralPath $Folder -ErrorAction SilentlyContinue)) {
    if ($file.Name -notmatch '^.+\.sqlite3\z' -or (Test-Link $file) -or -not (Test-Database $file.FullName)) { continue }
    # The database goes first. If a program still uses it, the files beside it stay too.
    try { [System.IO.File]::Delete($file.FullName) } catch { continue }
    foreach ($end in "-wal", "-shm", "-journal") {
      $beside = Get-Item -Force -LiteralPath ($file.FullName + $end) -ErrorAction SilentlyContinue
      if (-not $beside -or $beside.PSIsContainer -or (Test-Link $beside)) { continue }
      try { [System.IO.File]::Delete($beside.FullName) } catch { }
    }
  }
}

function Remove-Data($Folders) {
  # The person may keep other files there, databases too.
  foreach ($folder in $Folders) {
    # The records and logs of team servers in the background.
    Remove-Files (Join-Path $folder "run") '^(team-.+\.(log|json|lock|new|stop)|setup\.lock)\z'
    foreach ($place in (Join-Path $folder "teams"), $folder) {
      Remove-Databases $place
      Remove-Files $place '^setup\.lock\z'
    }
    if ([System.IO.Directory]::Exists($folder)) {
      Write-Host "Files that Lyot did not make, or that a running Lyot still uses, are still in $folder"
    } else {
      Write-Host "Removed saved filters and history: $folder"
    }
  }
  if (-not $Folders) { Write-Host "There were no saved filters or history to remove." }
  $item = Get-Item -Force -LiteralPath $lyotHome -ErrorAction SilentlyContinue
  if (-not $item -or (Test-Link $item)) { return }
  # The Claude Code hook remembers there where it gave its hint.
  Remove-Files (Join-Path $lyotHome "claude-code") '^[0-9a-f]{32}\z'
  try { [System.IO.Directory]::Delete($lyotHome) } catch { }
}

function Write-NextSteps {
  if (-not (Test-OnPath $env:Path)) {
    $env:Path = $env:Path.TrimEnd(";") + ";$dir"
    if (Test-OnPath (Get-UserPath)) {
      Write-Host "It is on your PATH now. If a window can't find lyot yet, open a new one."
    } else {
      Write-Host "It is not on your PATH, so new windows can't find lyot. To change that, open Settings, search for"
      Write-Host "environment variables, and add this folder to Path: $dir"
    }
  }
  $found = Get-Command lyot -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
  $call = "lyot"
  if ($found -and $found.Source -ne (Join-Path $dir "lyot.exe")) {
    Write-Host "Another lyot comes first on your PATH: $($found.Source)"
    $call = "& " + (Get-Quoted (Join-Path $dir "lyot.exe"))
  }
  if (Test-Older $tag "v0.2.0") {
    Write-Host "  $call --help"
  } elseif ($state.First) {
    Write-Host "  $call setup"
  } else {
    Write-Host "  $call stats"
  }
}

# What uninstalling does not touch, but someone may expect to be gone.
function Write-LeftBehind {
  if ($state.Running) {
    Write-Host "Lyot is still running. To stop it: Stop-Process -Id $($state.Running -join ', ')"
  }
  if ($state.Stage -and (Test-Path -LiteralPath $state.Stage)) {
    Write-Host "Windows keeps a program until it stops. To remove it after that: Remove-Item -Recurse -Force $(Get-Quoted $state.Stage)"
  }
  $guides = @(".claude\skills\lyot", ".agents\skills\lyot", ".gemini\config\skills\lyot" | ForEach-Object {
    Join-Path $env:USERPROFILE $_ } | Where-Object { Test-Path -LiteralPath $_ -PathType Container } | ForEach-Object { Get-Quoted $_ })
  if ($guides) {
    Write-Host "Agents still have the Lyot guide and will try to use it. To remove it: Remove-Item -Recurse $($guides -join ', ')"
  }
}

try {
  if ($env:OS -ne "Windows_NT") { Stop-Install "on Linux and macOS, run: curl -fsSL $HostUrl/install.sh | sh" }
  if ($Purge -and -not $Uninstall) { Stop-Install "-Purge works only together with -Uninstall" }
  if (-not [Environment]::Is64BitOperatingSystem) { Stop-Install "requires 64-bit Windows" }
  $lyotHome = Join-Path $env:LOCALAPPDATA "lyot"
  $dir = Join-Path $lyotHome "bin"
  if ($BinDir) { $dir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($BinDir) }
  $dir = $dir.TrimEnd("\")
  $state = @{ Stage = $null; Running = @(); First = $false }

  if ($Uninstall) {
    $folders = @(if ($Purge) { Find-Data })
    Update-Lyot "" ""
    if (-not $BinDir) {
      # Only when empty. The data folder beside it stays.
      foreach ($folder in $dir, $lyotHome) {
        try { [System.IO.Directory]::Delete($folder) } catch { break }
      }
    }
    if ($Purge) {
      Write-Host "Lyot uninstalled."
      Remove-Data $folders
    } else {
      Write-Host "Lyot uninstalled. Saved filters and history stay in $lyotHome\data, or in LYOT_HOME if you set it."
    }
    Write-LeftBehind
    return
  }

  # BEGIN INSTALLER DOWNLOAD
  # Windows PowerShell on an old Windows starts with older protocols that the download host refuses.
  $protocols = [System.Net.ServicePointManager]::SecurityProtocol
  if ([int]$protocols -ne 0 -and -not ($protocols -band [System.Net.SecurityProtocolType]::Tls12)) {
    [System.Net.ServicePointManager]::SecurityProtocol = $protocols -bor [System.Net.SecurityProtocolType]::Tls12
  }
  $keygen = Find-SshKeygen
  $work = Join-Path ([System.IO.Path]::GetTempPath()) ("lyot-" + [guid]::NewGuid().ToString("N"))
  [void][System.IO.Directory]::CreateDirectory($work)
  try {
    $signers = Join-Path $work "signers"
    [System.IO.File]::WriteAllText($signers, ($AllowedSigners -replace "`r", "") + "`n", $Utf8)
    $index = Get-Index
    if ($PrintLatest) {
      Write-Output $index.latest
      return
    }
    $tag = $Version
    if ($tag -eq "latest") { $tag = $index.latest } elseif ($tag -cnotlike "v*") { $tag = "v$tag" }
    Assert-Tag $tag
    $path = Save-Archive $index $tag
    Update-Lyot $tag $path
    if ($interactive) {
      $number = $tag.Substring(1)
      if (-not $state.First) {
        Show-Step "updated" "lyot $number in $dir"
        return
      }
      Show-Step "installed" "lyot $number in $dir"
      if (-not (Test-Older $tag "v0.3.0")) {
        $arguments = @("setup", "--installed-version", $number)
        if (-not (Test-OnPath $env:Path)) {
          $env:Path = "$dir;$env:Path"
          $arguments += @("--path-hint", $dir)
        }
        & (Join-Path $dir $Bins[0]) @arguments
        return
      }
    } else {
      Write-Host "Installed verified Lyot $tag in $dir"
    }
    Write-NextSteps
  } finally {
    Remove-Item -Recurse -Force -LiteralPath $work -ErrorAction SilentlyContinue
  }
  # END INSTALLER DOWNLOAD
} catch {
  $message = "$($_.Exception.Message)" -replace "^(error: )?", "error: "
  # `exit` gives a script or a command its exit code, but would close a window that a person is typing in.
  $call = [Environment]::GetCommandLineArgs()
  $single = $call -match "^[-/](c|co|com[a-z]*|cwa|f|fi[a-z]*|e|ec|en[a-z]*)$" -and -not ($call -match "^[-/]noe")
  if ($single) { [Console]::Error.WriteLine($message) } else { Write-Host $message -ForegroundColor Red }
  if ($single -or $PSCommandPath) { exit 1 }
  $global:LASTEXITCODE = 1
}
}

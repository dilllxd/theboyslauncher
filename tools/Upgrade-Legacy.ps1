# A guarded v4-to-native upgrade. No legacy uninstaller is ever executed.
# Default invocation is read-only. -Apply performs the displayed plan.
[CmdletBinding(SupportsShouldProcess=$true, ConfirmImpact='High')]
param(
    [Parameter(Mandatory=$true)][string]$SetupPath,
    [switch]$Apply,
    [string]$BackupParent = (Join-Path $env:USERPROFILE 'TBL-upgrade-backups')
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\TheBoysLauncher'
$regPath = 'HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\TheBoysLauncher'
$app = Join-Path $env:LOCALAPPDATA 'TheBoysLauncher'
$setup = (Resolve-Path -LiteralPath $SetupPath).Path
if ([IO.Path]::GetExtension($setup) -ne '.exe') { throw 'Select the downloaded native Setup.exe.' }
if ($setup.StartsWith($app + '\', [StringComparison]::OrdinalIgnoreCase)) { throw 'Setup must be outside the old installation.' }
$entry = Get-ItemProperty -LiteralPath $key -ErrorAction SilentlyContinue
if (-not $entry -or [string]$entry.DisplayVersion -notmatch '^4\.') {
    if ($Apply) { throw 'No verified v4 registration. Use the native Setup.exe directly; this tool only migrates v4.' }
    Write-Output 'No v4 registration. No migration or cleanup is needed; native Setup may be run directly.'
    return
}
$uninstaller = Join-Path $app 'uninstall.exe'
$legacyExe = Join-Path $app 'theboyslauncher.exe'
if (-not (Test-Path -LiteralPath $uninstaller -PathType Leaf) -or -not (Test-Path -LiteralPath $legacyExe -PathType Leaf)) {
    throw 'Not the expected v4 NSIS layout. Refusing to touch this installation.'
}
$info = (Get-Item -LiteralPath $uninstaller).VersionInfo
if ([string]$info.FileVersion -notmatch '^4\.' -or [string]$info.ProductVersion -notmatch '^4\.' -or $info.FileDescription -ne 'TheBoysLauncher') {
    throw 'Uninstaller version/product identity is not the expected v4. Refusing cleanup.'
}
if ([string]$entry.UninstallString -notmatch ('^"?' + [regex]::Escape($uninstaller) + '"?(\s|$)')) {
    throw 'Uninstall registry command does not match the verified v4 app.'
}
if (Test-Path -LiteralPath (Join-Path $app 'Update.exe')) { throw 'Mixed Velopack/legacy layout. Inspect manually.' }
$roots = [ordered]@{
    'Roaming_theboys' = (Join-Path $env:APPDATA 'theboys')
    'Local_theboys' = (Join-Path $env:LOCALAPPDATA 'theboys')
    'Roaming_com.theboys.launcher' = (Join-Path $env:APPDATA 'com.theboys.launcher')
    'Local_com.theboys.launcher' = (Join-Path $env:LOCALAPPDATA 'com.theboys.launcher')
    'Roaming_TheBoysLauncher' = (Join-Path $env:APPDATA 'TheBoysLauncher')
}
# Refuse custom data under the old application root. In particular, v3 can keep
# instances alongside its executable and its Inno uninstaller deletes everything.
foreach ($name in @('instances', 'profiles', 'saves', 'data', 'config', 'settings.json', 'minecraft-accounts.json')) {
    if (Test-Path -LiteralPath (Join-Path $app $name)) { throw "User data inside legacy app root ($name). Back up and inspect manually." }
}
foreach ($root in @($app) + @($roots.Values)) {
    if (Test-Path -LiteralPath $root) {
        $items = @((Get-Item -LiteralPath $root -Force)) + @(Get-ChildItem -LiteralPath $root -Recurse -Force)
        foreach ($item in $items) {
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Reparse point requires manual backup: $($item.FullName)" }
        }
    }
}
if (@(Get-Process -Name theboyslauncher,tbl-desktop -ErrorAction SilentlyContinue).Count) {
    throw 'Close both legacy and native launcher before upgrading. No process will be terminated.'
}
Write-Output "Verified legacy $($entry.DisplayVersion) at $app"
Write-Output 'Plan: verified backup of data, move old app out of install path, remove only its registration and matching shortcuts, then run native Setup. All data stays at its existing paths.'
Write-Output 'v4 accounts, settings, profiles and cache use the SAME launcher-core directories in v5. No translation or credential copy is needed.'
if (-not $Apply) { Write-Output 'Read-only inspection finished. Use -Apply to request the confirmed upgrade.'; return }
if (-not $PSCmdlet.ShouldProcess($app, 'Back up and replace the verified legacy v4 application')) { return }
$backup = Join-Path $BackupParent ((Get-Date -Format 'yyyyMMdd-HHmmss') + '-' + [guid]::NewGuid().ToString('N').Substring(0,8))
# Backup path must not be inside a source tree or the installer tree.
foreach ($root in @($app) + @($roots.Values)) {
    $fullRoot = [IO.Path]::GetFullPath($root).TrimEnd('\')
    $fullBackup = [IO.Path]::GetFullPath($backup).TrimEnd('\')
    if ($fullBackup.StartsWith($fullRoot + '\', [StringComparison]::OrdinalIgnoreCase) -or $fullBackup -eq $fullRoot) {
        throw 'Backup location overlaps legacy app or data.'
    }
}
New-Item -ItemType Directory -Path $backup | Out-Null
$inventory = @()
foreach ($name in $roots.Keys) {
    $source = $roots[$name]
    if (-not (Test-Path -LiteralPath $source)) { continue }
    $target = Join-Path $backup $name
    & robocopy.exe $source $target /E /COPY:DAT /DCOPY:DAT /XJ /R:1 /W:1 /NP /NFL /NDL | Out-Null
    if ($LASTEXITCODE -ge 8) { throw "Backup failed for $name. No cleanup performed." }
    foreach ($file in Get-ChildItem -LiteralPath $source -File -Recurse -Force) {
        $relative = $file.FullName.Substring($source.Length).TrimStart('\')
        $copy = Join-Path $target $relative
        $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
        if (-not (Test-Path -LiteralPath $copy) -or (Get-FileHash -LiteralPath $copy -Algorithm SHA256).Hash -ne $hash) {
            throw "Backup verification failed in $name. No cleanup performed."
        }
        $inventory += [pscustomobject]@{Root=$name; Path=$relative; SHA256=$hash; Bytes=$file.Length}
    }
}
$inventory | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $backup 'inventory.json') -Encoding UTF8
& reg.exe export $regPath (Join-Path $backup 'uninstall-key.reg') /y | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'Could not back up registry. No cleanup performed.' }
# Only exact legacy shortcut targets are removed. Never remove another version's
# shortcut just because its display name happens to match.
$shell = New-Object -ComObject WScript.Shell
$shortcutRoots = @([Environment]::GetFolderPath('Desktop'), (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'))
$shortcuts = @()
foreach ($root in $shortcutRoots) {
    if (-not (Test-Path -LiteralPath $root)) { continue }
    foreach ($link in Get-ChildItem -LiteralPath $root -Filter '*.lnk' -Recurse -File) {
        $target = $shell.CreateShortcut($link.FullName).TargetPath
        if ($target -ieq $legacyExe -or $target -ieq $uninstaller) {
            $stored = Join-Path $backup ("shortcut-" + $shortcuts.Count + '.lnk')
            Copy-Item -LiteralPath $link.FullName -Destination $stored
            $shortcuts += [pscustomobject]@{Original=$link.FullName; Saved=$stored}
        }
    }
}
$shortcuts | ConvertTo-Json -Depth 3 | Set-Content -LiteralPath (Join-Path $backup 'shortcuts.json') -Encoding UTF8
# Move instead of executing NSIS/Inno or deleting files. The app remains recoverable.
if (@(Get-Process -Name theboyslauncher,tbl-desktop -ErrorAction SilentlyContinue).Count) {
    throw "A launcher opened during backup. Nothing has been removed; close it and retry."
}
$current = Get-ItemProperty -LiteralPath $key
if ($current.DisplayVersion -ne $entry.DisplayVersion -or $current.UninstallString -ne $entry.UninstallString) {
    throw "Legacy registration changed during backup. Refusing cleanup."
}
Move-Item -LiteralPath $app -Destination (Join-Path $backup 'LegacyApp')
Remove-Item -LiteralPath $key
foreach ($link in $shortcuts) { Remove-Item -LiteralPath $link.Original }
Write-Output "Legacy application quarantined. Data was not moved or deleted. Recovery backup: $backup"
$process = Start-Process -FilePath $setup -PassThru -Wait
if ($process.ExitCode -ne 0) { throw "Setup failed with exit code $($process.ExitCode). Backup and original data are intact at $backup. Follow docs/LEGACY-UPGRADE.md to restore." }
Write-Output 'Setup finished. Check accounts, settings and every world before considering any legacy-data cleanup. This tool never deletes the backup or legacy data.'

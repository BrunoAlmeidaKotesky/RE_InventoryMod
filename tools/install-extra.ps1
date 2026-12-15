# install-extra.ps1 - Puts another mod's zip into the game folder for a test,
# recorded in the same manifest install.ps1 writes, so uninstall.ps1 takes it
# out again.
#
# For testing this mod next to another one a player reported using. Run
# install.ps1 first: it rewrites the manifest, and an extra installed before it
# would be forgotten.
#
# A file the zip would overwrite is moved to backups\install\replaced first and
# recorded as renamed; a file that already holds exactly the zip's bytes is left
# alone and not recorded at all, since there is nothing to undo.

param(
    [Parameter(Mandatory)][string]$Zip,
    [string]$GameDir = 'D:\SteamLibrary\steamapps\common\Resident Evil 0'
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$manifestPath = Join-Path $repo 'backups\install\manifest.json'
if (-not (Test-Path $manifestPath)) { throw 'No install manifest: run tools\install.ps1 first.' }
if (Get-Process re0hd -ErrorAction SilentlyContinue) { throw 'The game is running; close it first.' }

$manifest = Get-Content $manifestPath -Raw | ConvertFrom-Json
$created = @($manifest.Created)
$renamed = @($manifest.Renamed)

$replacedRoot = Join-Path $repo 'backups\install\replaced'
Add-Type -AssemblyName System.IO.Compression.FileSystem
$archive = [IO.Compression.ZipFile]::OpenRead((Resolve-Path $Zip))
$sha = [Security.Cryptography.SHA256]::Create()

try {
    foreach ($entry in $archive.Entries) {
        if ($entry.FullName.EndsWith('/')) { continue }

        $relative = $entry.FullName -replace '/', '\'
        if ($relative -match '(^|\\)\.\.(\\|$)' -or [IO.Path]::IsPathRooted($relative)) {
            throw "Refusing a path outside the game folder: $($entry.FullName)"
        }
        $target = Join-Path $GameDir $relative

        $buffer = New-Object IO.MemoryStream
        $stream = $entry.Open()
        $stream.CopyTo($buffer)
        $stream.Close()
        $bytes = $buffer.ToArray()

        if (Test-Path $target) {
            $same = [BitConverter]::ToString($sha.ComputeHash($bytes)) -eq
                    [BitConverter]::ToString($sha.ComputeHash([IO.File]::ReadAllBytes($target)))
            if ($same) {
                Write-Host "Already there, unchanged: $relative" -ForegroundColor DarkGray
                continue
            }

            $backup = Join-Path $replacedRoot $relative
            New-Item -ItemType Directory -Force -Path (Split-Path $backup) | Out-Null
            Move-Item $target $backup -Force
            $renamed += [pscustomobject]@{ From = $target; To = $backup }
            Write-Host "Moved aside: $relative" -ForegroundColor Yellow
        }

        New-Item -ItemType Directory -Force -Path (Split-Path $target) | Out-Null
        [IO.File]::WriteAllBytes($target, $bytes)
        $created += $target
        Write-Host "Installed: $relative" -ForegroundColor Green
    }
} finally {
    $archive.Dispose()
}

$manifest.Created = $created
$manifest.Renamed = $renamed
$manifest | ConvertTo-Json -Depth 5 | Set-Content $manifestPath -Encoding utf8
Write-Host "Manifest updated: $manifestPath" -ForegroundColor DarkGray

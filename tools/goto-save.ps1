# goto-save.ps1 - Starts the game and drives the menus into a save slot.
#
#   powershell -ExecutionPolicy Bypass -File tools\goto-save.ps1 -Slot 1
#
# Measured on 2026-12-15, Steam build of Jan 2025, keyboard only:
#   title "Start Game"        ENTER
#   notice about the save icon ENTER   (then a black screen while it reads)
#   "Load successful."        ENTER   (then black again)
#   main menu, "Load Game"    ENTER   ("Loading content", then the list)
#   list of slots             DOWN x (Slot-1), ENTER
#   "Continue / Restart"      ENTER   (then the room loads)
#
# The keys go to whatever has the focus, so game.ps1 brings the game forward
# for each batch and hands the focus back. Do not type while this runs.
#
# The waits are generous on purpose. A step that arrives early is lost, and
# the title screen falls into its demo reel if left alone for long; when in
# doubt, take a shot (game.ps1 shot) and look.

param(
    [Parameter(Mandatory)][ValidateRange(1, 20)][int]$Slot,
    [string]$Shot
)

$ErrorActionPreference = 'Stop'
$game = Join-Path $PSScriptRoot 'game.ps1'

function Send([string]$keys) {
    & powershell -ExecutionPolicy Bypass -File $game keys -Keys $keys | Out-Null
}

& powershell -ExecutionPolicy Bypass -File $game start
Start-Sleep -Seconds 12

Send 'ENTER wait:3000'
Send 'ENTER wait:8000'
Send 'ENTER wait:8000'
Send 'ENTER wait:8000'

$down = ('DOWN wait:350 ' * ($Slot - 1)).Trim()
if ($down) { Send $down }
Send 'wait:500 ENTER wait:10000'
Send 'ENTER wait:16000'

if ($Shot) {
    & powershell -ExecutionPolicy Bypass -File $game shot -Out $Shot | Out-Null
    Write-Host "Shot: $Shot"
}
Write-Host "Slot $Slot should be loaded; check the shot or re0inv.log for 'Loading slot $($Slot - 1)'."

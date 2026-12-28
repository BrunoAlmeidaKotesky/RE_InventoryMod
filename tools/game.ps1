# game.ps1 - Runs the game for a test without taking over the machine.
#
# Built for driving the game from a script: the window stays off the primary
# monitor, the game is muted in the Windows mixer, a picture of its window can
# be taken while something else covers it, and keys can be sent to it.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File tools\game.ps1 start
#   powershell -ExecutionPolicy Bypass -File tools\game.ps1 shot -Out C:\path\shot.png
#   powershell -ExecutionPolicy Bypass -File tools\game.ps1 keys -Keys "F ENTER DOWN:600 wait:500 ESC"
#   powershell -ExecutionPolicy Bypass -File tools\game.ps1 status
#   powershell -ExecutionPolicy Bypass -File tools\game.ps1 unmute
#   powershell -ExecutionPolicy Bypass -File tools\game.ps1 stop
#
# Keys: a name alone is a 90 ms tap, NAME:ms holds it, wait:ms pauses, and
# A+B presses both together. +NAME keeps a key down until -NAME, or the end of
# the sequence: "+SHIFT wait:800 SPACE wait:400 -SHIFT" aims and fires. Names
# are letters, digits, ENTER ESC SPACE SHIFT TAB UP DOWN LEFT RIGHT HOME END
# PGUP PGDN F1..F12.
#
# -Deliver focus (default) brings the window forward, sends real key events
# and gives the focus back. This is the one the game answers to; while keys
# are going out, anything typed elsewhere lands in the game.
# -Deliver post sends window messages without touching focus. Measured on the
# title menu: the game ignores them. Kept for anything that does listen.
#
# Timing a menu blind does not work: the title falls into the demo reel within
# seconds. `wait` holds until a region of the window looks like a saved
# picture of it, and `crop` saves that picture:
#   tools\game.ps1 crop -Region 540,575,220,90 -Out tools\screens\title.png
#   tools\game.ps1 wait -Template tools\screens\title.png -Region 540,575,220,90 -Timeout 60
# `wait` exits 0 when the region matched and 1 when the time ran out; with
# -Press it taps that key between looks, to skip whatever is playing.
#
# The mute is the Windows mixer's per-application switch and Windows remembers
# it. `unmute` (or `stop -Unmute`) puts it back before the last run ends.

param(
    [Parameter(Position = 0)]
    [ValidateSet('start', 'shot', 'crop', 'wait', 'keys', 'status', 'mute', 'unmute', 'stop')]
    [string]$Action = 'status',

    [string]$Out,
    [string]$Keys,

    # x,y,width,height inside the window picture, for `crop` and `wait`.
    [string]$Region,
    [string]$Template,
    # Mean difference per colour channel, 0-255, still counted as the same.
    [int]$Tolerance = 14,
    # A key `wait` taps between looks.
    [string]$Press,
    # Scales `shot` down, to keep pictures small.
    [double]$Scale = 1.0,

    [ValidateSet('focus', 'post')]
    [string]$Deliver = 'focus',

    # How long `start` waits for the window, in seconds.
    [int]$Timeout = 90,

    # Where the window goes if it comes up on the primary monitor.
    [string]$Monitor,

    [switch]$Unmute,
    [switch]$KeepFocus,

    [int]$AppId = 339340,
    [string]$ProcessName = 're0hd'
)

$ErrorActionPreference = 'Stop'

Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms

if (-not ('Re0.Native' -as [type])) {
    Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Threading;

namespace Re0 {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }

    [StructLayout(LayoutKind.Sequential)]
    public struct KEYBDINPUT {
        public ushort wVk; public ushort wScan; public uint dwFlags; public uint time; public IntPtr dwExtraInfo;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct MOUSEINPUT {
        public int dx, dy; public uint mouseData, dwFlags, time; public IntPtr dwExtraInfo;
    }

    [StructLayout(LayoutKind.Explicit)]
    public struct INPUT {
        [FieldOffset(0)] public uint type;
        [FieldOffset(8)] public KEYBDINPUT ki;
        [FieldOffset(8)] public MOUSEINPUT mi;
    }

    public static class Native {
        [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
        [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hWnd, out RECT rect);
        [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
        [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hWnd, IntPtr hdc, uint flags);
        [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
        [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
        [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hWnd);
        [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int cmd);
        [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
        [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint from, uint to, bool attach);
        [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
        [DllImport("user32.dll")] public static extern uint MapVirtualKey(uint code, uint mapType);
        [DllImport("user32.dll", SetLastError = true)] public static extern uint SendInput(uint count, INPUT[] inputs, int size);
        [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);

        const uint KEYEVENTF_EXTENDEDKEY = 0x1, KEYEVENTF_KEYUP = 0x2, KEYEVENTF_SCANCODE = 0x8;

        public static bool IsExtended(uint vk) {
            // Arrows, the navigation block, and the right-hand modifiers.
            return (vk >= 0x21 && vk <= 0x28) || vk == 0x2D || vk == 0x2E;
        }

        public static void Key(uint vk, bool down) {
            uint scan = MapVirtualKey(vk, 0);
            uint flags = KEYEVENTF_SCANCODE;
            if (IsExtended(vk)) flags |= KEYEVENTF_EXTENDEDKEY;
            if (!down) flags |= KEYEVENTF_KEYUP;

            var input = new INPUT[1];
            input[0].type = 1;
            input[0].ki.wVk = 0;
            input[0].ki.wScan = (ushort)scan;
            input[0].ki.dwFlags = flags;
            SendInput(1, input, Marshal.SizeOf(typeof(INPUT)));
        }

        public static void Post(IntPtr hWnd, uint vk, bool down) {
            uint scan = MapVirtualKey(vk, 0);
            long l = 1 | ((long)scan << 16);
            if (IsExtended(vk)) l |= 1L << 24;
            if (!down) l |= (1L << 30) | (1L << 31);
            PostMessage(hWnd, down ? 0x100u : 0x101u, (IntPtr)vk, (IntPtr)l);
        }

        // Windows refuses to hand the foreground to a process that does not
        // already have it. Sharing input state with the thread that does is
        // the documented way round that.
        public static bool Focus(IntPtr hWnd) {
            if (GetForegroundWindow() == hWnd) return true;
            if (IsIconic(hWnd)) ShowWindow(hWnd, 9);

            uint ignored;
            uint target = GetWindowThreadProcessId(hWnd, out ignored);
            uint current = GetWindowThreadProcessId(GetForegroundWindow(), out ignored);
            uint self = GetCurrentThreadId();

            AttachThreadInput(self, current, true);
            AttachThreadInput(self, target, true);
            bool ok = SetForegroundWindow(hWnd);
            AttachThreadInput(self, target, false);
            AttachThreadInput(self, current, false);

            for (int i = 0; i < 20 && GetForegroundWindow() != hWnd; i++) Thread.Sleep(25);
            return ok && GetForegroundWindow() == hWnd;
        }

        public static Bitmap Capture(IntPtr hWnd) {
            RECT r;
            GetWindowRect(hWnd, out r);
            int w = r.Right - r.Left, h = r.Bottom - r.Top;
            if (w <= 0 || h <= 0) return null;

            var bitmap = new Bitmap(w, h);
            using (var g = Graphics.FromImage(bitmap)) {
                IntPtr hdc = g.GetHdc();
                // 2 = PW_RENDERFULLCONTENT: what the compositor has for the
                // window, so it works while covered and for Direct3D content.
                bool ok = PrintWindow(hWnd, hdc, 2);
                g.ReleaseHdc(hdc);
                if (!ok) {
                    g.CopyFromScreen(r.Left, r.Top, 0, 0, new Size(w, h));
                }
            }
            return bitmap;
        }

        // Mean absolute difference per colour channel between a region of
        // `shot` and the whole of `template`. Sampled every other pixel.
        public static double Difference(Bitmap shot, Bitmap template, int x, int y) {
            long total = 0; long samples = 0;
            for (int ty = 0; ty < template.Height; ty += 2) {
                for (int tx = 0; tx < template.Width; tx += 2) {
                    int sx = x + tx, sy = y + ty;
                    if (sx >= shot.Width || sy >= shot.Height) continue;
                    Color a = shot.GetPixel(sx, sy), b = template.GetPixel(tx, ty);
                    total += Math.Abs(a.R - b.R) + Math.Abs(a.G - b.G) + Math.Abs(a.B - b.B);
                    samples += 3;
                }
            }
            return samples == 0 ? 255.0 : (double)total / samples;
        }
    }

    // --- The mixer's per-application volume ---

    [ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")]
    class MMDeviceEnumerator { }

    [Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IMMDeviceEnumerator {
        [PreserveSig] int EnumAudioEndpoints(int dataFlow, int stateMask, out IMMDeviceCollection devices);
    }

    [Guid("0BD7A1BE-7A1A-44DB-8397-CC5392387B5E"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IMMDeviceCollection {
        [PreserveSig] int GetCount(out uint count);
        [PreserveSig] int Item(uint index, out IMMDevice device);
    }

    [Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IMMDevice {
        [PreserveSig] int Activate(ref Guid iid, int clsCtx, IntPtr activationParams, [MarshalAs(UnmanagedType.IUnknown)] out object instance);
    }

    [Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAudioSessionManager2 {
        int Unused1();
        int Unused2();
        [PreserveSig] int GetSessionEnumerator(out IAudioSessionEnumerator sessions);
    }

    [Guid("E2F5BB11-0570-40CA-ACDD-3AA01277DEE8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAudioSessionEnumerator {
        [PreserveSig] int GetCount(out int count);
        [PreserveSig] int GetSession(int index, out IAudioSessionControl2 session);
    }

    [Guid("BFB7FF88-7239-4FC9-8FA2-07C950BE9C6D"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAudioSessionControl2 {
        int Unused0(); int Unused1(); int Unused2(); int Unused3(); int Unused4();
        int Unused5(); int Unused6(); int Unused7(); int Unused8();
        int Unused9(); int Unused10();
        [PreserveSig] int GetProcessId(out uint pid);
    }

    [Guid("87CE5498-68D6-44E5-9215-6DA47EF883D8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface ISimpleAudioVolume {
        [PreserveSig] int SetMasterVolume(float level, ref Guid context);
        [PreserveSig] int GetMasterVolume(out float level);
        [PreserveSig] int SetMute(bool mute, ref Guid context);
        [PreserveSig] int GetMute(out bool mute);
    }

    public static class Mixer {
        // Sets the mute of every audio session the process owns, on every
        // active playback device. Returns how many sessions were found.
        public static int SetMute(uint pid, bool mute) {
            int found = 0;
            var enumerator = (IMMDeviceEnumerator)(new MMDeviceEnumerator());

            IMMDeviceCollection devices;
            if (enumerator.EnumAudioEndpoints(0, 1, out devices) != 0) return 0;

            uint count;
            devices.GetCount(out count);

            for (uint d = 0; d < count; d++) {
                IMMDevice device;
                if (devices.Item(d, out device) != 0) continue;

                Guid iid = typeof(IAudioSessionManager2).GUID;
                object instance;
                if (device.Activate(ref iid, 23, IntPtr.Zero, out instance) != 0) continue;

                IAudioSessionEnumerator sessions;
                if (((IAudioSessionManager2)instance).GetSessionEnumerator(out sessions) != 0) continue;

                int total;
                sessions.GetCount(out total);

                for (int s = 0; s < total; s++) {
                    IAudioSessionControl2 session;
                    if (sessions.GetSession(s, out session) != 0) continue;

                    uint owner;
                    if (session.GetProcessId(out owner) != 0 || owner != pid) continue;

                    Guid context = Guid.Empty;
                    ((ISimpleAudioVolume)session).SetMute(mute, ref context);
                    found++;
                }
            }

            return found;
        }
    }
}
'@
}

function Get-Game {
    Get-Process $ProcessName -ErrorAction SilentlyContinue | Select-Object -First 1
}

function Get-GameWindow {
    $game = Get-Game
    if (-not $game) { throw "The game is not running." }
    $game.Refresh()
    if ($game.MainWindowHandle -eq [IntPtr]::Zero) { throw "The game has no window yet." }
    $game.MainWindowHandle
}

function Get-WindowRect([IntPtr]$window) {
    $rect = New-Object Re0.RECT
    [void][Re0.Native]::GetWindowRect($window, [ref]$rect)
    $rect
}

# The monitor a window is mostly on.
function Get-WindowScreen([IntPtr]$window) {
    $r = Get-WindowRect $window
    $bounds = New-Object System.Drawing.Rectangle $r.Left, $r.Top, ($r.Right - $r.Left), ($r.Bottom - $r.Top)
    [System.Windows.Forms.Screen]::FromRectangle($bounds)
}

# Moves the window off the primary monitor if that is where it came up.
function Move-OffPrimary([IntPtr]$window) {
    $screen = Get-WindowScreen $window
    if (-not $screen.Primary) { return $screen.DeviceName }

    $others = [System.Windows.Forms.Screen]::AllScreens | Where-Object { -not $_.Primary }
    if ($Monitor) { $others = $others | Where-Object { $_.DeviceName -like "*$Monitor*" } }
    $target = $others | Select-Object -First 1

    if (-not $target) {
        Write-Host 'No other monitor to move the window to; it stays on the primary.' -ForegroundColor Yellow
        return $screen.DeviceName
    }

    $area = $target.WorkingArea
    # 0x15 = no resize, no z-order change, no activation.
    [void][Re0.Native]::SetWindowPos($window, [IntPtr]::Zero, $area.Left + 40, $area.Top + 40, 0, 0, 0x15)
    $target.DeviceName
}

function Set-GameMute([bool]$mute, [int]$seconds = 0) {
    $deadline = (Get-Date).AddSeconds($seconds)
    do {
        $game = Get-Game
        if (-not $game) { return 0 }
        $found = [Re0.Mixer]::SetMute([uint32]$game.Id, $mute)
        if ($found -gt 0) { return $found }
        Start-Sleep -Milliseconds 150
    } while ((Get-Date) -lt $deadline)
    0
}

$VirtualKeys = @{
    ENTER = 0x0D; ESC = 0x1B; SPACE = 0x20; SHIFT = 0xA0; TAB = 0x09; BACK = 0x08
    UP = 0x26; DOWN = 0x28; LEFT = 0x25; RIGHT = 0x27
    HOME = 0x24; END = 0x23; PGUP = 0x21; PGDN = 0x22
}
1..12 | ForEach-Object { $VirtualKeys["F$_"] = 0x6F + $_ }

function Resolve-Key([string]$name) {
    $name = $name.ToUpperInvariant()
    if ($VirtualKeys.ContainsKey($name)) { return [uint32]$VirtualKeys[$name] }
    if ($name.Length -eq 1 -and $name -match '[A-Z0-9]') { return [uint32][char]$name }
    throw "Unknown key '$name'."
}

function Send-Keys([IntPtr]$window, [string]$sequence) {
    $press = {
        param([uint32]$vk, [bool]$down)
        if ($Deliver -eq 'post') { [Re0.Native]::Post($window, $vk, $down) }
        else { [Re0.Native]::Key($vk, $down) }
    }

    $kept = @()

    try {
        foreach ($step in ($sequence -split '\s+' | Where-Object { $_ })) {
            $name, $ms = $step -split ':', 2
            $hold = if ($ms) { [int]$ms } else { 90 }

            if ($name -ieq 'wait') {
                Start-Sleep -Milliseconds $hold
                continue
            }

            if ($name -match '^([+-])(.+)$') {
                $vk = Resolve-Key $Matches[2]
                $down = $Matches[1] -eq '+'
                & $press $vk $down
                $kept = @($kept | Where-Object { $_ -ne $vk })
                if ($down) { $kept += $vk }
                Start-Sleep -Milliseconds 70
                continue
            }

            $codes = @($name -split '\+' | ForEach-Object { Resolve-Key $_ })

            foreach ($vk in $codes) { & $press $vk $true }
            Start-Sleep -Milliseconds $hold
            [array]::Reverse($codes)
            foreach ($vk in $codes) { & $press $vk $false }

            # Long enough for the game to see the key released before the next.
            Start-Sleep -Milliseconds 70
        }
    } finally {
        # A key left down would stay down for the whole desktop.
        foreach ($vk in $kept) { & $press $vk $false }
    }
}

switch ($Action) {
    'start' {
        # The game takes the foreground when its window opens. Whatever had
        # it before gets it back, so nobody ends up typing into the game.
        $previous = [Re0.Native]::GetForegroundWindow()

        if (Get-Game) {
            Write-Host 'The game is already running.' -ForegroundColor Yellow
        } else {
            Start-Process "steam://rungameid/$AppId"
        }

        $deadline = (Get-Date).AddSeconds($Timeout)
        $window = [IntPtr]::Zero

        while ((Get-Date) -lt $deadline) {
            $game = Get-Game
            if ($game) {
                # The mute goes on as soon as the process has an audio session,
                # which is before its window is up.
                [void](Set-GameMute $true)
                $game.Refresh()
                if ($game.MainWindowHandle -ne [IntPtr]::Zero) {
                    $window = $game.MainWindowHandle
                    break
                }
            }
            Start-Sleep -Milliseconds 200
        }

        if ($window -eq [IntPtr]::Zero) { throw "No game window after $Timeout seconds." }

        $screen = Move-OffPrimary $window
        $muted = Set-GameMute $true 20

        # Another mod can put the window back after the move: Fusion Fix's
        # borderless mode recentres it on the primary once its device is up.
        # Watched for a few seconds and moved again if it came back.
        $watchUntil = (Get-Date).AddSeconds(10)
        while ((Get-Date) -lt $watchUntil) {
            Start-Sleep -Milliseconds 500
            if ((Get-WindowScreen $window).Primary) { $screen = Move-OffPrimary $window }
        }

        if (-not $KeepFocus -and $previous -ne [IntPtr]::Zero -and $previous -ne $window) {
            Start-Sleep -Milliseconds 500
            [void][Re0.Native]::Focus($previous)
        }
        $r = Get-WindowRect $window

        Write-Host ("Game pid {0}, window at {1},{2} {3}x{4} on {5}; {6} audio session(s) muted." -f `
            (Get-Game).Id, $r.Left, $r.Top, ($r.Right - $r.Left), ($r.Bottom - $r.Top), $screen, $muted)
    }

    'status' {
        $game = Get-Game
        if (-not $game) { Write-Host 'The game is not running.'; break }

        $window = Get-GameWindow
        $r = Get-WindowRect $window
        $screen = Get-WindowScreen $window
        Write-Host ("pid {0}, responding {1}, window at {2},{3} {4}x{5} on {6}{7}, focused {8}" -f `
            $game.Id, $game.Responding, $r.Left, $r.Top, ($r.Right - $r.Left), ($r.Bottom - $r.Top),
            $screen.DeviceName, $(if ($screen.Primary) { ' (PRIMARY)' } else { '' }),
            ([Re0.Native]::GetForegroundWindow() -eq $window))
    }

    'shot' {
        if (-not $Out) { throw 'Give the picture a path with -Out.' }
        $window = Get-GameWindow
        $bitmap = [Re0.Native]::Capture($window)
        if (-not $bitmap) { throw 'The window has no size to capture.' }

        if ($Scale -ne 1.0) {
            $w = [int]($bitmap.Width * $Scale); $h = [int]($bitmap.Height * $Scale)
            $small = New-Object System.Drawing.Bitmap $w, $h
            $g = [System.Drawing.Graphics]::FromImage($small)
            $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
            $g.DrawImage($bitmap, 0, 0, $w, $h)
            $g.Dispose(); $bitmap.Dispose()
            $bitmap = $small
        }

        $bitmap.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
        Write-Host ("Saved {0} ({1}x{2})" -f $Out, $bitmap.Width, $bitmap.Height)
        $bitmap.Dispose()
    }

    'crop' {
        if (-not $Out -or -not $Region) { throw 'Give -Region x,y,w,h and -Out.' }
        $x, $y, $w, $h = $Region -split ',' | ForEach-Object { [int]$_ }
        $window = Get-GameWindow
        $bitmap = [Re0.Native]::Capture($window)
        $part = $bitmap.Clone((New-Object System.Drawing.Rectangle $x, $y, $w, $h), $bitmap.PixelFormat)
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Out) | Out-Null
        $part.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
        Write-Host ("Saved {0} ({1}x{2})" -f $Out, $w, $h)
        $part.Dispose(); $bitmap.Dispose()
    }

    'wait' {
        if (-not $Template -or -not $Region) { throw 'Give -Template and -Region x,y,w,h.' }
        $x, $y, $w, $h = $Region -split ',' | ForEach-Object { [int]$_ }
        $picture = [System.Drawing.Bitmap]::FromFile((Resolve-Path $Template))
        $window = Get-GameWindow
        $deadline = (Get-Date).AddSeconds($Timeout)
        $best = 255.0
        $matched = $false

        while ((Get-Date) -lt $deadline) {
            $bitmap = [Re0.Native]::Capture($window)
            $difference = [Re0.Native]::Difference($bitmap, $picture, $x, $y)
            $bitmap.Dispose()
            if ($difference -lt $best) { $best = $difference }

            if ($difference -le $Tolerance) { $matched = $true; break }

            if ($Press) {
                $before = [Re0.Native]::GetForegroundWindow()
                if ([Re0.Native]::Focus($window)) {
                    Start-Sleep -Milliseconds 80
                    Send-Keys $window $Press
                    if (-not $KeepFocus -and $before -ne [IntPtr]::Zero -and $before -ne $window) {
                        [void][Re0.Native]::Focus($before)
                    }
                }
                Start-Sleep -Milliseconds 900
            } else {
                Start-Sleep -Milliseconds 250
            }
        }

        $picture.Dispose()
        Write-Host ("{0}: closest look differed by {1:N1} (tolerance {2})." -f `
            $(if ($matched) { 'Matched' } else { 'No match' }), $best, $Tolerance)
        if (-not $matched) { exit 1 }
    }

    'keys' {
        if (-not $Keys) { throw 'Give the keys with -Keys.' }
        $window = Get-GameWindow

        if ($Deliver -eq 'post') {
            Send-Keys $window $Keys
            break
        }

        $before = [Re0.Native]::GetForegroundWindow()
        if (-not [Re0.Native]::Focus($window)) { throw 'Could not bring the game window forward.' }
        Start-Sleep -Milliseconds 150

        try {
            Send-Keys $window $Keys
        } finally {
            if (-not $KeepFocus -and $before -ne [IntPtr]::Zero -and $before -ne $window) {
                [void][Re0.Native]::Focus($before)
            }
        }
    }

    'mute'   { Write-Host ("{0} audio session(s) muted." -f (Set-GameMute $true 5)) }
    'unmute' { Write-Host ("{0} audio session(s) unmuted." -f (Set-GameMute $false 5)) }

    'stop' {
        $game = Get-Game
        if (-not $game) { Write-Host 'The game is not running.'; break }

        if ($Unmute) { Write-Host ("{0} audio session(s) unmuted." -f (Set-GameMute $false 2)) }

        [void]$game.CloseMainWindow()
        if (-not $game.WaitForExit(8000)) {
            Write-Host 'The window did not close on its own; ending the process.' -ForegroundColor Yellow
            Stop-Process -Id $game.Id -Confirm:$false
            [void]$game.WaitForExit(5000)
        }
        Write-Host 'Game closed.'
    }
}

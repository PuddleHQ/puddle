# SPDX-License-Identifier: AGPL-3.0-or-later
# Resizes or maximizes one top-level window of puddle-app.exe as a user dragging it would (a real window size change, not the page's), found by a title regex.
#   powershell -File window-bounds.ps1 -Title '^probe - ' -Width 800 -Height 600     (outer size in pixels)
#   powershell -File window-bounds.ps1 -Title '^probe - ' -Maximize
# Prints "set <title>" (exit 0) or "no window" (exit 1).
# Windows PowerShell 5.1, ASCII only. No process is started, no WMI.
param([Parameter(Mandatory = $true)][string]$Title, [int]$Width = 0, [int]$Height = 0, [switch]$Maximize)
Add-Type @"
using System; using System.Text; using System.Collections.Generic; using System.Runtime.InteropServices;
public class PuddleWin {
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  public static List<object[]> Of(int[] pids) {
    var r = new List<object[]>();
    EnumWindows((h, l) => {
      uint pid; GetWindowThreadProcessId(h, out pid);
      if (Array.IndexOf(pids, (int)pid) >= 0 && IsWindowVisible(h)) { var sb = new StringBuilder(256); GetWindowText(h, sb, 256); r.Add(new object[] { h, sb.ToString() }); }
      return true;
    }, IntPtr.Zero);
    return r;
  }
}
"@
$pids = [int[]]@(Get-Process puddle-app -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
foreach ($w in [PuddleWin]::Of($pids)) {
    if ($w[1] -match $Title) {
        $h = [IntPtr]$w[0]
        if ($Maximize) { [void][PuddleWin]::ShowWindow($h, 3) }
        else {
            [void][PuddleWin]::ShowWindow($h, 9)
            # SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE
            [void][PuddleWin]::SetWindowPos($h, [IntPtr]::Zero, 0, 0, $Width, $Height, 0x0016)
        }
        Write-Output "set $($w[1])"; exit 0
    }
}
Write-Output 'no window'; exit 1

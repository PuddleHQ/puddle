# SPDX-License-Identifier: AGPL-3.0-or-later
# The Windows shell around the installed app, for usable.mjs: what a person sees and does outside the
# page. One action per call, one JSON line (or one word) out:
#   desktop.ps1 toasts <AppUserModelID>              the app's notifications in the Action Center: [{title, body}]
#   desktop.ps1 toasts-clear <AppUserModelID>        removes them from the Action Center
#   desktop.ps1 window <pid> <titleRegex> <op>       a top-level window of the process, hidden ones too; op is
#                                                    state, front, minimize or close (the title bar's buttons send
#                                                    the same WM_SYSCOMMAND); prints {found, visible, minimized, foreground}
#   desktop.ps1 clipboard-set <text>                 puts text on the clipboard
#   desktop.ps1 clipboard-get                        the clipboard's text, as a JSON string
#   desktop.ps1 clipboard-owner                      who owns the clipboard, who has it open, and which window is in front, one line: title, class and process of each
#   desktop.ps1 processes <name>...                  the running processes of those names: [{name, id}]
#   desktop.ps1 suspend <name>...                    freezes the running processes of those names (their sockets stay open, nothing answers)
#   desktop.ps1 resume <name>...                     lets them run again
#   desktop.ps1 tray-quit                            the tray icon's "Quit Puddle": prints "quit chosen", or "no tray icon" (exit 1)
#   desktop.ps1 tray-entry <title> <entry> <n> <i> <j> [hold]  an entry of a workspace's submenu in the tray menu (<n> workspaces listed, this one the <i>th, the entry the <j>th, from 0): prints "entry chosen" (exit 1 otherwise); with [hold] (a path prefix) the menu stays open until the file <hold>.go exists, and <hold>.open says it is open; on stderr, what the open popups list before the hold and when the entry is chosen
# Windows PowerShell 5.1, ASCII only. No process is started, no WMI.
param([Parameter(Mandatory = $true)][string]$Action, [Parameter(ValueFromRemainingArguments = $true)][string[]]$Rest)
$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class Shell {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
  [DllImport("ntdll.dll")] public static extern int NtSuspendProcess(IntPtr h);
  [DllImport("ntdll.dll")] public static extern int NtResumeProcess(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, uint d, int e);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern IntPtr SendMessageTimeout(IntPtr h, uint msg, IntPtr w, IntPtr l, uint flags, uint ms, out IntPtr result);
  [DllImport("user32.dll")] static extern int GetMenuItemCount(IntPtr m);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetMenuString(IntPtr m, uint item, StringBuilder s, int n, uint flags);
  [DllImport("user32.dll")] static extern uint GetMenuState(IntPtr m, uint item, uint flags);
  // The entries of every open popup menu (class #32768), each popup in brackets: a * marks the highlighted entry,
  // a > one that opens a submenu, --- a separator. Read through the menu handle (MN_GETHMENU), which works across
  // processes where Automation lists nothing.
  public static string Popups() {
    var all = new List<string>();
    EnumWindows((h, l) => {
      var c = new StringBuilder(64); GetClassName(h, c, 64);
      if (c.ToString() != "#32768" || !IsWindowVisible(h)) return true;
      IntPtr m;
      if (SendMessageTimeout(h, 0x01E1, IntPtr.Zero, IntPtr.Zero, 2, 1000, out m) == IntPtr.Zero || m == IntPtr.Zero) { all.Add("[no menu handle]"); return true; }
      var items = new List<string>();
      for (uint i = 0; i < (uint)Math.Max(0, GetMenuItemCount(m)); i++) {
        uint state = GetMenuState(m, i, 0x400);
        var t = new StringBuilder(256); GetMenuString(m, i, t, 256, 0x400);
        if ((state & 0x800) != 0) { items.Add("---"); continue; }
        items.Add(((state & 0x80) != 0 ? "*" : "") + t.ToString() + ((state & 0x10) != 0 ? " >" : ""));
      }
      all.Add("[" + string.Join(" | ", items) + "]");
      return true;
    }, IntPtr.Zero);
    return all.Count == 0 ? "none open" : string.Join(" ", all);
  }
  [DllImport("user32.dll")] static extern IntPtr GetClipboardOwner();
  [DllImport("user32.dll")] static extern IntPtr GetOpenClipboardWindow();
  // A window as `"title" (class, process name pid)`.
  static string Who(IntPtr h) {
    if (h == IntPtr.Zero) return "none";
    var t = new StringBuilder(256); GetWindowText(h, t, 256);
    var c = new StringBuilder(128); GetClassName(h, c, 128);
    uint pid; GetWindowThreadProcessId(h, out pid);
    string name;
    try { name = System.Diagnostics.Process.GetProcessById((int)pid).ProcessName; } catch { name = "gone"; }
    return "\"" + t + "\" (" + c + ", " + name + " " + pid + ")";
  }
  // What a refused clipboard write is told by: the window that owns the clipboard, the one that has it open (a
  // clipboard that stays open blocks every other writer), and the window in front (a page writes only when its
  // document is focused).
  public static string ClipboardState() {
    return "owner " + Who(GetClipboardOwner()) + "; open by " + Who(GetOpenClipboardWindow()) + "; in front " + Who(GetForegroundWindow());
  }
  // The process's top-level windows whose title matches, visible ones first.
  public static List<IntPtr> Find(uint pid, string pattern) {
    var shown = new List<IntPtr>(); var hidden = new List<IntPtr>();
    var re = new System.Text.RegularExpressions.Regex(pattern);
    EnumWindows((h, l) => {
      uint owner; GetWindowThreadProcessId(h, out owner);
      if (owner != pid) return true;
      var t = new StringBuilder(512); GetWindowText(h, t, 512);
      if (t.Length == 0 || !re.IsMatch(t.ToString())) return true;
      (IsWindowVisible(h) ? shown : hidden).Add(h);
      return true;
    }, IntPtr.Zero);
    shown.AddRange(hidden);
    return shown;
  }
}
'@

# With a hold prefix: says the tray menu is open (<hold>.open) and waits up to 90 s for <hold>.go, so the caller can
# change the workspace under the open menu; the menu then shows a state that is no longer true. It looks every 20 ms:
# the caller's change is one the menu learns of at its next re-read, and the entry must be chosen before that.
# The open popups' entries go to stderr before the hold and once it ends.
function Hold-Menu([string]$hold) {
  if (-not $hold) { return }
  [Console]::Error.WriteLine("popups before the hold: $([Shell]::Popups())")
  Set-Content -Path "$hold.open" -Value 'open'
  for ($i = 0; $i -lt 4500 -and -not (Test-Path "$hold.go"); $i++) { Start-Sleep -Milliseconds 20 }
  [Console]::Error.WriteLine("popups when the entry is chosen: $([Shell]::Popups())")
}

function Window-State([IntPtr]$h) {
  return [ordered]@{
    found = $true
    visible = [Shell]::IsWindowVisible($h)
    minimized = [Shell]::IsIconic($h)
    foreground = ([Shell]::GetForegroundWindow() -eq $h)
  }
}

# The tray icon's popup menu, opened with a real right click (Automation may list a native menu only once it is
# open) and waited on for up to 10 s; $null when it did not open. Sets $A and $root for the caller.
function Open-TrayMenu {
  Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Windows.Forms
  [void][Shell]::SetProcessDPIAware()
  $script:A = [System.Windows.Automation.AutomationElement]
  $script:root = $A::RootElement
  $buttons = New-Object System.Windows.Automation.PropertyCondition($A::ControlTypeProperty, [System.Windows.Automation.ControlType]::Button)
  function Find-Icon {
    foreach ($e in $root.FindAll('Descendants', $buttons)) {
      if ($e.Current.Name -match '^Puddle' -and $e.Current.ClassName -eq 'SystemTray.NormalButton') { return $e }
    }
    return $null
  }
  $icon = Find-Icon
  if (-not $icon) {
    $tb = $root.FindFirst('Children', (New-Object System.Windows.Automation.PropertyCondition($A::ClassNameProperty, 'Shell_TrayWnd')))
    $more = $tb.FindAll('Descendants', (New-Object System.Windows.Automation.PropertyCondition($A::NameProperty, 'Show Hidden Icons'))) | Select-Object -First 1
    if ($more) { $more.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke(); Start-Sleep -Seconds 2 }
    $icon = Find-Icon
  }
  if (-not $icon) { 'no tray icon'; exit 1 }
  $r = $icon.Current.BoundingRectangle
  [void][Shell]::SetCursorPos([int]($r.X + $r.Width / 2), [int]($r.Y + $r.Height / 2))
  Start-Sleep -Milliseconds 400
  [Shell]::mouse_event(8, 0, 0, 0, 0); [Shell]::mouse_event(16, 0, 0, 0, 0)
  $popup = New-Object System.Windows.Automation.PropertyCondition($A::ClassNameProperty, '#32768')
  $menu = $null
  for ($i = 0; $i -lt 40 -and -not $menu; $i++) {
    $menu = $root.FindFirst('Children', $popup)
    if (-not $menu) { Start-Sleep -Milliseconds 250 }
  }
  return $menu
}

switch ($Action) {
  'toasts' {
    $null = [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime]
    $items = @()
    foreach ($t in [Windows.UI.Notifications.ToastNotificationManager]::History.GetHistory($Rest[0])) {
      $texts = @()
      foreach ($node in $t.Content.GetElementsByTagName('text')) { $texts += [string]$node.InnerText }
      $items += [ordered]@{ title = $(if ($texts.Count -gt 0) { $texts[0] } else { '' }); body = (@($texts | Select-Object -Skip 1 | Where-Object { $_ }) -join "`n") }
    }
    ConvertTo-Json -InputObject @($items) -Compress -Depth 4
  }
  'toasts-clear' {
    $null = [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime]
    [Windows.UI.Notifications.ToastNotificationManager]::History.Clear($Rest[0])
    'cleared'
  }
  'window' {
    $found = [Shell]::Find([uint32]$Rest[0], $Rest[1])
    if ($found.Count -eq 0) { ConvertTo-Json -InputObject @{ found = $false } -Compress; break }
    $h = $found[0]
    $WM_SYSCOMMAND = 0x0112
    switch ($Rest[2]) {
      'state' {}
      'close' { [void][Shell]::PostMessage($h, $WM_SYSCOMMAND, [IntPtr]0xF060, [IntPtr]::Zero) }
      'minimize' { [void][Shell]::PostMessage($h, $WM_SYSCOMMAND, [IntPtr]0xF020, [IntPtr]::Zero) }
      'front' {
        if ([Shell]::IsIconic($h)) { [void][Shell]::ShowWindow($h, 9) }
        # A process may take the foreground only after input of its own; an Alt press is that input. A window that is
        # in front already needs none, and the Alt press would reach its page: WebView2 then stops answering UI Automation
        # (every FindAll times out) once the page has no focused control.
        if ([Shell]::GetForegroundWindow() -ne $h) {
          [Shell]::keybd_event(0x12, 0, 0, [UIntPtr]::Zero)
          [Shell]::keybd_event(0x12, 0, 2, [UIntPtr]::Zero)
          [void][Shell]::SetForegroundWindow($h)
        }
      }
      default { throw "unknown window operation $($Rest[2])" }
    }
    Start-Sleep -Milliseconds 500
    ConvertTo-Json -InputObject (Window-State $h) -Compress
  }
  'clipboard-set' { Set-Clipboard -Value $Rest[0]; 'set' }
  'clipboard-get' { ConvertTo-Json -InputObject ([string](Get-Clipboard -Raw)) -Compress }
  'clipboard-owner' { [Shell]::ClipboardState() }
  'processes' {
    $items = @(Get-Process -Name $Rest -ErrorAction SilentlyContinue | ForEach-Object { [ordered]@{ name = $_.Name; id = $_.Id } })
    ConvertTo-Json -InputObject @($items) -Compress
  }
  'suspend' {
    $names = @(Get-Process -Name $Rest -ErrorAction SilentlyContinue | ForEach-Object { [void][Shell]::NtSuspendProcess($_.Handle); $_.Id })
    "suspended $($names -join ',')"
  }
  'resume' {
    $names = @(Get-Process -Name $Rest -ErrorAction SilentlyContinue | ForEach-Object { [void][Shell]::NtResumeProcess($_.Handle); $_.Id })
    "resumed $($names -join ',')"
  }
  'tray-quit' {
    # The tray icon's menu: a disabled count line, the workspaces, Open Puddle, Quit Puddle.
    $menu = Open-TrayMenu
    if (-not $menu) { 'tray menu did not open'; exit 1 }
    $item = $menu.FindFirst('Descendants', (New-Object System.Windows.Automation.PropertyCondition($A::NameProperty, 'Quit Puddle')))
    if ($item) {
      $item.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    } else {
      # CI 2026-11-25: the popup was found and its entries were not. Quit Puddle is the menu's last entry,
      # and Up from nothing selected lands on it.
      [System.Windows.Forms.SendKeys]::SendWait('{UP}')
      Start-Sleep -Milliseconds 300
      [System.Windows.Forms.SendKeys]::SendWait('{ENTER}')
    }
    'quit chosen'
  }
  'tray-entry' {
    # A workspace's submenu in the tray menu, then one of its entries:
    #   desktop.ps1 tray-entry <title> <entry> <workspaces> <index> <entry index>
    # The submenu title and the entry are looked up by name through UI Automation. When Automation lists no such
    # item (it listed none of the popup's entries on CI 2026-11-25) the keyboard does it: the menu's last entry is
    # Quit Puddle, Up from nothing selected lands on it, then Open Puddle, then the workspaces upwards from the last
    # (separators are skipped); Right opens the submenu on its first entry, Down moves on, Enter chooses.
    $menu = Open-TrayMenu
    if (-not $menu) { 'tray menu did not open'; exit 1 }
    $sub = $menu.FindFirst('Descendants', (New-Object System.Windows.Automation.PropertyCondition($A::NameProperty, $Rest[0])))
    $entry = $null
    if ($sub) {
      try { $sub.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand() }
      catch { $sub.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke() }
      $entryName = New-Object System.Windows.Automation.PropertyCondition($A::NameProperty, $Rest[1])
      for ($i = 0; $i -lt 40 -and -not $entry; $i++) {
        $entry = $root.FindFirst('Descendants', $entryName)
        if (-not $entry) { Start-Sleep -Milliseconds 250 }
      }
      if (-not $entry) { 'no such entry in the submenu'; exit 1 }
      Hold-Menu $Rest[5]
      $entry.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
      'entry chosen'
    } else {
      $seen = @($menu.FindAll('Descendants', [System.Windows.Automation.Condition]::TrueCondition) | ForEach-Object { $_.Current.Name }) -join ' | '
      [Console]::Error.WriteLine("Automation lists in the popup: [$seen]; choosing with the keyboard")
      $ups = 3 + ([int]$Rest[2] - 1 - [int]$Rest[3])
      for ($i = 0; $i -lt $ups; $i++) { [System.Windows.Forms.SendKeys]::SendWait('{UP}'); Start-Sleep -Milliseconds 200 }
      [System.Windows.Forms.SendKeys]::SendWait('{RIGHT}')
      Start-Sleep -Milliseconds 500
      for ($i = 0; $i -lt [int]$Rest[4]; $i++) { [System.Windows.Forms.SendKeys]::SendWait('{DOWN}'); Start-Sleep -Milliseconds 200 }
      Hold-Menu $Rest[5]
      [System.Windows.Forms.SendKeys]::SendWait('{ENTER}')
      'entry chosen (keyboard)'
    }
  }
  default { throw "unknown action $Action" }
}

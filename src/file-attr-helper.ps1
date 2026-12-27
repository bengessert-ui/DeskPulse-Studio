param(
  [Parameter(Mandatory=$true)][string]$ListPath,
  [Parameter(Mandatory=$true)][ValidateSet('hide','show')][string]$Mode
)
$ErrorActionPreference = 'SilentlyContinue'

if (-not (Test-Path $ListPath)) { Write-Output "ATTR_CHANGED:0"; exit 0 }
$paths = Get-Content -Path $ListPath -Encoding UTF8 | ForEach-Object { $_.Trim().TrimStart([char]0xFEFF) } | Where-Object { $_ -ne '' }

$mask = [System.IO.FileAttributes]::Hidden -bor [System.IO.FileAttributes]::System
$hide = ($Mode -eq 'hide')
$changed = 0
$changedPaths = New-Object System.Collections.Generic.List[string]

foreach ($p in $paths) {
  if ([string]::IsNullOrWhiteSpace($p)) { continue }
  $isFile = [System.IO.File]::Exists($p)
  $isDir = (-not $isFile) -and [System.IO.Directory]::Exists($p)
  if (-not $isFile -and -not $isDir) { continue }

  try {
    $cur = [System.IO.File]::GetAttributes($p)
    $next = if ($hide) { $cur -bor $mask } else { $cur -band (-bnot $mask) }
    if ($next -ne $cur) {
      [System.IO.File]::SetAttributes($p, $next)
      $changed++
      $changedPaths.Add($p)
    }
  } catch {}
}

if ($changed -gt 0) {
  try {
    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class DeskRefresh {
  [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
  public static extern void SHChangeNotify(uint wEventId, uint uFlags, string dwItem1, IntPtr dwItem2);
}
"@
    foreach ($cp in $changedPaths) {
      [DeskRefresh]::SHChangeNotify(0x00002000, 0x2005, $cp, [IntPtr]::Zero)
    }
    [DeskRefresh]::SHChangeNotify(0x00001000, 0x1005, [Environment]::GetFolderPath("Desktop"), [IntPtr]::Zero)
    [DeskRefresh]::SHChangeNotify(0x00001000, 0x1005, [Environment]::GetFolderPath("CommonDesktopDirectory"), [IntPtr]::Zero)
  } catch {}
}

Write-Output "ATTR_CHANGED:$changed"

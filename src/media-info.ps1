param(
  [switch]$Watch,
  [int]$ParentPid = 0,
  [int]$IntervalMs = 900
)

$ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager, Windows.Media.Control, ContentType=WindowsRuntime]

$script:AsTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
  $_.Name -eq 'AsTask' -and
  $_.GetParameters().Count -eq 1 -and
  $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
})[0]

function Await-WinRT {
  param($WinRtTask, [Type]$ResultType, [int]$TimeoutMs = 2000)
  if ($null -eq $WinRtTask) { return $null }
  try {
    $asTask = $script:AsTaskGeneric.MakeGenericMethod($ResultType)
    $netTask = $asTask.Invoke($null, @($WinRtTask))
    if ($netTask.Wait($TimeoutMs)) {
      return $netTask.Result
    }
  } catch {}
  return $null
}

function Resolve-MediaAppName {
  param([string]$Aumid)
  if ([string]::IsNullOrWhiteSpace($Aumid)) { return '' }
  $l = $Aumid.ToLowerInvariant()
  if ($l -like '*spotify*') { return 'Spotify' }
  if ($l -like '*operagx*' -or $l -like '*opera*gx*') { return 'Opera GX' }
  if ($l -like '*opera*') { return 'Opera' }
  if ($l -like '*chrome*') { return 'Chrome' }
  if ($l -like '*msedge*' -or $l -like '*edge*') { return 'Edge' }
  if ($l -like '*firefox*' -or $l -eq '308046b0af4a39cb') { return 'Firefox' }
  if ($l -like '*brave*') { return 'Brave' }
  if ($l -like '*vivaldi*') { return 'Vivaldi' }
  if ($l -like '*applemusic*' -or $l -like '*itunes*') { return 'Apple Music' }
  if ($l -like '*zunemusic*' -or $l -like '*mediaplayer*') { return 'Media Player' }
  if ($l -like '*vlc*') { return 'VLC' }
  if ($l -like '*tidal*') { return 'TIDAL' }
  if ($l -like '*deezer*') { return 'Deezer' }
  if ($l -like '*discord*') { return 'Discord' }
  if ($l -like '*foobar*') { return 'foobar2000' }

  $clean = $Aumid
  if ($clean -match '!(.+)$') {
    $after = $Matches[1]
    if ($after -and $after -notmatch '^(App|Application)$') { $clean = $after }
    else { $clean = ($clean -split '!')[0] }
  }
  $clean = $clean -replace '_[a-z0-9]{13}$', ''
  $clean = $clean -replace '\.exe$', ''
  if ($clean -match '\.([^.]+)$') { $clean = $Matches[1] }
  return $clean.Trim()
}

function Get-MediaSnapshot {
  param($Manager)
  $empty = [pscustomobject]@{
    active  = $false
    title   = ''
    artist  = ''
    album   = ''
    status  = 'Stopped'
    appName = ''
  }
  if ($null -eq $Manager) { return $empty }

  try {
    $session = $null
    $all = $Manager.GetSessions()
    if ($all -and $all.Count -gt 0) {
      $session = ($all | Where-Object { $_.GetPlaybackInfo().PlaybackStatus -eq 'Playing' } | Select-Object -First 1)
    }
    if ($null -eq $session) {
      $session = $Manager.GetCurrentSession()
    }
    if ($null -eq $session -and $all -and $all.Count -gt 0) {
      $session = $all[0]
    }
    if ($null -eq $session) { return $empty }

    $pb = $session.GetPlaybackInfo()
    $props = Await-WinRT `
      ($session.TryGetMediaPropertiesAsync()) `
      ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties])

    $rawStatus = if ($pb) { [string]$pb.PlaybackStatus } else { 'Stopped' }
    $normStatus = switch ($rawStatus) {
      'Playing' { 'Playing' }
      'Paused'  { 'Paused' }
      default   { 'Stopped' }
    }

    $title  = if ($props -and $props.Title)      { ([string]$props.Title).Trim() } else { '' }
    $artist = if ($props -and $props.Artist)     { ([string]$props.Artist).Trim() } else { '' }
    $album  = if ($props -and $props.AlbumTitle) { ([string]$props.AlbumTitle).Trim() } else { '' }
    $appName = Resolve-MediaAppName ([string]$session.SourceAppUserModelId)

    $isActive = ($title -ne '' -or $normStatus -eq 'Playing' -or $normStatus -eq 'Paused')
    return [pscustomobject]@{
      active  = $isActive
      title   = $title
      artist  = $artist
      album   = $album
      status  = $normStatus
      appName = $appName
    }
  } catch {
    return $empty
  }
}

$mgr = Await-WinRT `
  ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager]::RequestAsync()) `
  ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager])

if (-not $Watch) {
  $snap = Get-MediaSnapshot -Manager $mgr
  [Console]::WriteLine((ConvertTo-Json -InputObject $snap -Compress))
  exit 0
}

$parent = $null
if ($ParentPid -gt 0) {
  try {
    $parent = [System.Diagnostics.Process]::GetProcessById($ParentPid)
    if ($parent.HasExited) { exit 0 }
  } catch {
    exit 0
  }
}

$lastJson = ''
while ($true) {
  if ($null -ne $parent) {
    try { if ($parent.HasExited) { break } } catch { break }
  }
  if ($null -eq $mgr) {
    $mgr = Await-WinRT `
      ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager]::RequestAsync()) `
      ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager])
  }
  $snap = Get-MediaSnapshot -Manager $mgr
  $json = ConvertTo-Json -InputObject $snap -Compress
  if ($json -ne $lastJson) {
    $lastJson = $json
    [Console]::WriteLine($json)
    [Console]::Out.Flush()
  }
  [System.Threading.Thread]::Sleep([Math]::Max(300, $IntervalMs))
}

param(
  [int]$TimeoutSeconds = 9,
  [string]$Culture = 'de-DE'
)
$ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

try {
  Add-Type -AssemblyName System.Speech
  $installed = [System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers()
  if (-not $installed -or $installed.Count -eq 0) {
    Write-Output '{"ok":false,"error":"Kein Windows-Spracherkennungsmodell installiert."}'
    exit 0
  }

  $chosen = $installed | Where-Object { $_.Culture.Name -ieq $Culture } | Select-Object -First 1
  if (-not $chosen) {
    $chosen = $installed | Select-Object -First 1
  }

  $engine = New-Object System.Speech.Recognition.SpeechRecognitionEngine($chosen.Culture)
  $engine.LoadGrammar((New-Object System.Speech.Recognition.DictationGrammar))

  # Add common DeskPulse German command phrases with higher weight for crisp accuracy
  $choices = New-Object System.Speech.Recognition.Choices
  $choices.Add([string[]]@(
    'Desktop sortieren',
    'Sortiere meinen Desktop',
    'Clean Desktop',
    'Desktop aufräumen',
    'Neue Kachel',
    'Kachel erstellen',
    'Kontrollfeld öffnen',
    'Snap Zonen öffnen',
    'Dynamic Shelf öffnen',
    'Zwischenablage zusammenfassen',
    'Wie spät ist es',
    'Welches Datum ist heute'
  ))
  $gb = New-Object System.Speech.Recognition.GrammarBuilder($choices)
  $gb.Culture = $chosen.Culture
  $engine.LoadGrammar((New-Object System.Speech.Recognition.Grammar($gb)))

  $engine.InitialSilenceTimeout = [TimeSpan]::FromSeconds([Math]::Max(3, $TimeoutSeconds))
  $engine.BabbleTimeout = [TimeSpan]::FromSeconds([Math]::Max(5, $TimeoutSeconds))
  $engine.EndSilenceTimeout = [TimeSpan]::FromMilliseconds(900)
  $engine.SetInputToDefaultAudioDevice()

  $res = $engine.Recognize([TimeSpan]::FromSeconds([Math]::Max(4, $TimeoutSeconds)))
  $engine.Dispose()

  if ($res -and $res.Text) {
    $obj = [PSCustomObject]@{
      ok = $true
      text = $res.Text.Trim()
      confidence = [Math]::Round($res.Confidence, 3)
      culture = $chosen.Culture.Name
    }
    Write-Output ($obj | ConvertTo-Json -Compress)
  } else {
    Write-Output '{"ok":false,"error":"Keine Sprache erkannt – sprich einfach etwas deutlicher ins Mikrofon."}'
  }
} catch {
  $msg = ($_.Exception.Message -replace '"', "'")
  Write-Output ("{""ok"":false,""error"":""Mikrofon/Spracherkennung Fehler: " + $msg + """}")
}

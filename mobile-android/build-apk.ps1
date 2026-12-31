$ErrorActionPreference = 'Stop'

$Root = Split-Path -Parent $MyInvocation.MyCommand.Path
$ProjectRoot = Split-Path -Parent $Root
$Sdk = if ($env:ANDROID_HOME) { $env:ANDROID_HOME } else { "$env:LOCALAPPDATA\Android\Sdk" }
$PlatformJar = "$Sdk\platforms\android-34\android.jar"
$BuildTools = "$Sdk\build-tools\35.0.0"

if (-not (Test-Path $PlatformJar)) { throw "android.jar not found at $PlatformJar" }
if (-not (Test-Path "$BuildTools\aapt2.exe")) { throw "aapt2.exe not found in $BuildTools" }

$BuildDir = "$Root\build"
if (Test-Path $BuildDir) { Remove-Item $BuildDir -Recurse -Force }
$ObjDir = "$BuildDir\obj"
$GenDir = "$BuildDir\gen"
$DexDir = "$BuildDir\dex"
$ResDir = "$Root\res"
$MipmapDir = "$ResDir\mipmap-xxhdpi"
New-Item -ItemType Directory -Force -Path $ObjDir, $GenDir, $DexDir, $MipmapDir | Out-Null

# Copy DeskPulse icon as launcher icon
Copy-Item "$ProjectRoot\build\icon.png" "$MipmapDir\ic_launcher.png" -Force

# 1. Compile resources with aapt2
$ResZip = "$BuildDir\res.zip"
& "$BuildTools\aapt2.exe" compile --dir $ResDir -o $ResZip
if ($LASTEXITCODE -ne 0) { throw "aapt2 compile failed" }

# 2. Link resources + AndroidManifest -> base APK + R.java
$UnalignedApk = "$BuildDir\deskpulse-unaligned.apk"
& "$BuildTools\aapt2.exe" link `
  -o $UnalignedApk `
  -I $PlatformJar `
  --manifest "$Root\AndroidManifest.xml" `
  --java $GenDir `
  --min-sdk-version 24 `
  --target-sdk-version 34 `
  --version-code 12 `
  --version-name "3.5.0" `
  $ResZip
if ($LASTEXITCODE -ne 0) { throw "aapt2 link failed" }

# 3. Compile Java sources -> .class (Java 8 bytecode for universal d8 compatibility)
$JavaFiles = Get-ChildItem -Path "$Root\src", $GenDir -Filter "*.java" -Recurse | ForEach-Object { $_.FullName }
& javac --release 11 -classpath $PlatformJar -d $ObjDir $JavaFiles
if ($LASTEXITCODE -ne 0) { throw "javac failed" }

# 4. Dex .class files -> classes.dex via d8
$ClassFiles = Get-ChildItem -Path $ObjDir -Filter "*.class" -Recurse | ForEach-Object { $_.FullName }
& "$BuildTools\d8.bat" --min-api 24 --lib $PlatformJar --output $DexDir $ClassFiles
if ($LASTEXITCODE -ne 0) { throw "d8 failed" }

# 5. Add classes.dex into APK archive
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [System.IO.Compression.ZipFile]::Open($UnalignedApk, [System.IO.Compression.ZipArchiveMode]::Update)
$existing = $zip.GetEntry("classes.dex")
if ($existing) { $existing.Delete() }
[System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, "$DexDir\classes.dex", "classes.dex", [System.IO.Compression.CompressionLevel]::Optimal) | Out-Null
$zip.Dispose()

# 6. Zipalign APK
$AlignedApk = "$BuildDir\deskpulse-aligned.apk"
if (Test-Path $AlignedApk) { Remove-Item $AlignedApk -Force }
& "$BuildTools\zipalign.exe" -f -p 4 $UnalignedApk $AlignedApk
if ($LASTEXITCODE -ne 0) { throw "zipalign failed" }

# 7. Generate local signing keystore (kept outside git in AppData) & sign with apksigner (v1+v2+v3)
$JdkBin = "C:\Program Files\Java\jdk-21.0.12\bin"
$KeytoolExe = if (Test-Path "$JdkBin\keytool.exe") { "$JdkBin\keytool.exe" } else { "keytool" }
$KeystoreDir = "$env:LOCALAPPDATA\DeskPulse Studio"
New-Item -ItemType Directory -Force -Path $KeystoreDir | Out-Null
$Keystore = "$KeystoreDir\deskpulse-mobile-release.jks"
if (-not (Test-Path $Keystore)) {
  & $KeytoolExe -genkeypair -v -keystore $Keystore -storepass deskpulse2026 -keypass deskpulse2026 -alias deskpulse -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=DeskPulse Studio, OU=Mobile, O=DeskPulse, L=Berlin, ST=Berlin, C=DE"
  if ($LASTEXITCODE -ne 0) { throw "keytool failed" }
}

$OutApk = "$ProjectRoot\build\DeskPulse-Mobile.apk"
& "$BuildTools\apksigner.bat" sign --ks $Keystore --ks-key-alias deskpulse --ks-pass pass:deskpulse2026 --key-pass pass:deskpulse2026 --out $OutApk $AlignedApk
if ($LASTEXITCODE -ne 0) { throw "apksigner failed" }

& "$BuildTools\apksigner.bat" verify --verbose $OutApk
if ($LASTEXITCODE -ne 0) { throw "apksigner verify failed" }

$fi = Get-Item $OutApk
Write-Output ("APK_BUILD_OK: " + $fi.FullName + " (" + [math]::Round($fi.Length / 1KB, 1) + " KB)")

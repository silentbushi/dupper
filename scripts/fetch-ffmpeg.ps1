# Downloads the static FFmpeg build bundled with the installer (ffmpeg.exe,
# ffprobe.exe and its license) into app/src-tauri/bundle-extra/, checking its
# SHA-256. Run once before `npm run tauri build`; the files aren't committed.
#
#   powershell -ExecutionPolicy Bypass -File scripts/fetch-ffmpeg.ps1

$ErrorActionPreference = 'Stop'
$version = '8.0'
$url = "https://github.com/GyanD/codexffmpeg/releases/download/$version/ffmpeg-$version-essentials_build.zip"
$sha256 = '647e467caf82b9fa200a562769b5ff4d736aaf725804ed2c64ea9752106fa569'

$root = Split-Path -Parent $PSScriptRoot
$out = Join-Path $root 'app/src-tauri/bundle-extra'
if ((Test-Path "$out/ffmpeg.exe") -and (Test-Path "$out/ffprobe.exe") -and (Test-Path "$out/FFMPEG-LICENSE.txt")) {
    Write-Host "FFmpeg $version ya está en $out"
    exit 0
}

# The archive is extracted in a directory of its own and only three files are kept.
$work = Join-Path ([IO.Path]::GetTempPath()) "dupper-ffmpeg-$([guid]::NewGuid())"
New-Item -ItemType Directory -Force $work | Out-Null
try {
    $zip = Join-Path $work 'ffmpeg.zip'
    Write-Host "Descargando FFmpeg $version…"
    Invoke-WebRequest $url -OutFile $zip -UseBasicParsing
    $actual = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
    if ($actual -ne $sha256) { throw "El archivo descargado no coincide (SHA-256 $actual)" }
    $extracted = Join-Path $work 'x'
    Expand-Archive $zip -DestinationPath $extracted
    $dir = Get-ChildItem $extracted -Directory | Select-Object -First 1
    New-Item -ItemType Directory -Force $out | Out-Null
    Copy-Item (Join-Path $dir.FullName 'bin/ffmpeg.exe') $out
    Copy-Item (Join-Path $dir.FullName 'bin/ffprobe.exe') $out
    Copy-Item (Join-Path $dir.FullName 'LICENSE') (Join-Path $out 'FFMPEG-LICENSE.txt')
    Write-Host "FFmpeg $version listo en $out"
}
finally {
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}

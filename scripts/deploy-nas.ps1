# Builds the library server image and (re)deploys it on the NAS through Portainer.
#
#   $env:DUPPER_PORTAINER_TOKEN = '<token de Portainer>'
#   powershell -ExecutionPolicy Bypass -File scripts/deploy-nas.ps1 [-NoBuild] [-NoUpload]
#
# It runs as root like the NAS's other containers: Synology's ACLs on shared folders
# (mode d---------) don't let a plain uid read them from inside Docker.
#
# The container "dupper" maps /volume1/media (the desktop's Z:) to /media and keeps
# its data in /volume1/docker/dupper. Other containers are never touched.

param(
    [string]$Portainer = 'https://192.168.0.48:9443',
    [int]$Endpoint = 3,
    [string]$Tag = 'dupper-server:latest',
    [string]$Hosts = '192.168.0.48,100.65.75.24',
    [string]$User = '',
    [switch]$NoBuild,
    [switch]$NoUpload
)
$ErrorActionPreference = 'Stop'
$token = $env:DUPPER_PORTAINER_TOKEN
if (-not $token) { throw 'Falta $env:DUPPER_PORTAINER_TOKEN' }
$root = Split-Path -Parent $PSScriptRoot
$api = "$Portainer/api/endpoints/$Endpoint/docker"
$auth = @('-k', '-s', '-H', "X-API-Key: $token")

if (-not $NoBuild) {
    docker build -f "$root/crates/dupper-server/Dockerfile" -t $Tag $root
    if ($LASTEXITCODE -ne 0) { throw 'docker build falló' }
}

if (-not $NoUpload) {
$tar = Join-Path ([IO.Path]::GetTempPath()) 'dupper-server.tar'
docker save $Tag -o $tar
if ($LASTEXITCODE -ne 0) { throw 'docker save falló' }
Write-Host ("Subiendo imagen ({0:N0} MB)..." -f ((Get-Item $tar).Length / 1MB))
$load = curl.exe @auth -X POST -H 'Content-Type: application/x-tar' --data-binary "@$tar" "$api/images/load?quiet=1"
Remove-Item $tar
if (($load -join ' ') -notmatch 'Loaded image') { throw "No se pudo cargar la imagen: $load" }
}

$existing = curl.exe @auth "$api/containers/json?all=1&filters=%7B%22name%22%3A%5B%22%5E%2Fdupper%24%22%5D%7D" | ConvertFrom-Json
foreach ($c in $existing) {
    Write-Host "Reemplazando el contenedor anterior ($($c.Id.Substring(0, 12)))..."
    curl.exe @auth -X POST "$api/containers/$($c.Id)/stop?t=10" | Out-Null
    curl.exe @auth -X DELETE "$api/containers/$($c.Id)" | Out-Null
}

$config = [ordered]@{
    Image        = $Tag
    Env          = @("DUPPER_HOSTS=$Hosts", 'DUPPER_PATHS=Z:\=/media', 'TZ=America/Mexico_City')
    ExposedPorts = @{ '8790/tcp' = @{} }
    HostConfig   = [ordered]@{
        Binds         = @('/volume1/media:/media', '/volume1/docker/dupper:/data')
        PortBindings  = @{ '8790/tcp' = @(@{ HostPort = '8790' }) }
        RestartPolicy = @{ Name = 'unless-stopped' }
        # Half the CPU weight of other containers: Immich, Jellyfin… go first.
        # (Synology's kernel can't cap cores with NanoCpus.)
        CpuShares     = 512
        Memory        = 4GB
        # Readable through the API (Synology's default "db" driver isn't).
        LogConfig     = @{ Type = 'json-file'; Config = @{ 'max-size' = '10m'; 'max-file' = '3' } }
    }
}
if ($User) { $config.User = $User }
$body = Join-Path ([IO.Path]::GetTempPath()) 'dupper-container.json'
[IO.File]::WriteAllText($body, ($config | ConvertTo-Json -Depth 6))
$created = curl.exe @auth -X POST -H 'Content-Type: application/json' --data-binary "@$body" "$api/containers/create?name=dupper" | ConvertFrom-Json
Remove-Item $body
if (-not $created.Id) { throw "No se pudo crear el contenedor: $created" }
curl.exe @auth -X POST "$api/containers/$($created.Id)/start" | Out-Null
Start-Sleep 5
Write-Host "Contenedor dupper iniciado ($($created.Id.Substring(0, 12))). Registro:"
curl.exe @auth "$api/containers/$($created.Id)/logs?stdout=1&stderr=1&tail=30"

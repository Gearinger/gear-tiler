param(
    [string]$GdalDirectory = 'D:\tools\gdal',
    [switch]$SkipBuild,
    [switch]$Portable,
    [switch]$UseCachedNsis,
    [string]$WebViewInstaller = ''
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    if (-not (Test-Path -LiteralPath (Join-Path $GdalDirectory 'ogr2ogr.exe'))) { throw 'GDAL runtime missing' }
    if (-not $SkipBuild) {
        npm run tauri -- build --no-bundle --ci
        if ($LASTEXITCODE -ne 0) { throw 'Tauri build failed' }
        cargo build --release --manifest-path src-tauri/Cargo.toml --bin gear-tiler-worker
        if ($LASTEXITCODE -ne 0) { throw 'Worker build failed' }
    }
    $stage = Join-Path $root 'src-tauri\runtime'
    $version = (Get-Content -LiteralPath (Join-Path $root 'src-tauri\tauri.conf.json') -Raw | ConvertFrom-Json).version
    New-Item -ItemType Directory -Force $stage | Out-Null
    foreach ($runtime in @(@{Source=$GdalDirectory; Destination='gdal'})) {
        $destination = Join-Path $stage $runtime.Destination
        New-Item -ItemType Directory -Force $destination | Out-Null
        Get-ChildItem -LiteralPath $runtime.Source -Force | Copy-Item -Destination $destination -Recurse -Force
    }
    $crtFiles = Get-ChildItem -LiteralPath (Join-Path $stage 'gdal') -File | Where-Object { $_.Name -match '^(msvcp140|vcruntime140|concrt140).*\.dll$' }
    foreach ($file in $crtFiles) {
        Copy-Item -LiteralPath $file.FullName -Destination $stage -Force
    }
    Copy-Item -LiteralPath (Join-Path $root 'src-tauri\target\release\gear-tiler-worker.exe') -Destination (Join-Path $stage 'gear-tiler-worker-x86_64-pc-windows-msvc.exe') -Force
    if ($Portable) {
        $payload = Join-Path $root ("release/Gear3DTiler-$version-portable-" + (Get-Date -Format 'yyyyMMdd-HHmmss'))
        New-Item -ItemType Directory -Force $payload, (Join-Path $payload 'gdal') | Out-Null
        Copy-Item -LiteralPath (Join-Path $root 'src-tauri/target/release/gear-3dtiler.exe'), (Join-Path $root 'src-tauri/target/release/gear-tiler-worker.exe'), (Join-Path $root 'README.md') -Destination $payload -Force
        foreach ($file in $crtFiles) { Copy-Item -LiteralPath $file.FullName -Destination $payload -Force }
        Get-ChildItem -LiteralPath (Join-Path $stage 'gdal') -Force | Copy-Item -Destination (Join-Path $payload 'gdal') -Recurse -Force
        Get-Item -LiteralPath $payload
    } elseif ($UseCachedNsis) {
        if (-not $WebViewInstaller) { throw 'A signed WebView2 offline installer is required' }
        $WebViewInstaller = (Resolve-Path -LiteralPath $WebViewInstaller).Path
        $signature = Get-AuthenticodeSignature -LiteralPath $WebViewInstaller
        if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'Microsoft Corporation') { throw 'Invalid WebView2 installer signature' }
        $payload = Join-Path $stage 'payload'
        New-Item -ItemType Directory -Force $payload | Out-Null
        Copy-Item -LiteralPath (Join-Path $root 'src-tauri\target\release\gear-3dtiler.exe'),(Join-Path $root 'src-tauri\target\release\gear-tiler-worker.exe'),(Join-Path $root 'README.md') -Destination $payload -Force
        foreach ($file in $crtFiles) { Copy-Item -LiteralPath $file.FullName -Destination $payload -Force }
        foreach ($runtime in @(@{Source='gdal'; Destination='gdal'})) {
            $destination = Join-Path $payload $runtime.Destination
            New-Item -ItemType Directory -Force $destination | Out-Null
            Get-ChildItem -LiteralPath (Join-Path $stage $runtime.Source) -Force | Copy-Item -Destination $destination -Recurse -Force
        }
        $outputDirectory = Join-Path $root 'release'
        New-Item -ItemType Directory -Force $outputDirectory | Out-Null
        $output = Join-Path $outputDirectory "Gear3DTiler-$version-win-x64-setup.exe"
        $temporaryOutput = Join-Path $stage 'Gear3DTiler-setup-building.exe'
        $nsis = Join-Path $env:LOCALAPPDATA 'tauri\NSIS\makensis.exe'
        if (-not (Test-Path -LiteralPath $nsis)) { $nsis = (Get-Command makensis.exe).Source }
        & $nsis /INPUTCHARSET UTF8 "/DAPP_ROOT=$payload" "/DWEBVIEW=$WebViewInstaller" "/DOUTPUT=$temporaryOutput" "/DAPP_VERSION=$version" (Join-Path $PSScriptRoot 'offline-installer.nsi')
        if ($LASTEXITCODE -ne 0) { throw 'Windows installer compilation failed' }
        Move-Item -LiteralPath $temporaryOutput -Destination $output -Force
        Get-Item -LiteralPath $output
    } else {
        npm run tauri -- bundle --config src-tauri/tauri.bundle.conf.json --bundles nsis --ci --no-sign
        if ($LASTEXITCODE -ne 0) { throw 'Windows installer bundle failed' }
        Get-ChildItem (Join-Path $root 'src-tauri\target\release\bundle\nsis') -Filter '*.exe'
    }
} finally { Pop-Location }

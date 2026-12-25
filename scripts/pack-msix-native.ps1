# pack-msix-native.ps1 — run on Windows: packs and signs the native app's MSIX from a staged folder.
#   -Stage folder with the app (what the NSIS installer installs)   -Assets electron\msix-assets
#   -Manifest scripts\msix-native-appxmanifest.xml                  -Out adam-<ver>.msix
# The certificate is the one the Electron packages were signed with: its subject is the publisher.
param([Parameter(Mandatory)][string]$Stage, [Parameter(Mandatory)][string]$Assets, [Parameter(Mandatory)][string]$Manifest,
      [Parameter(Mandatory)][string]$Out, [Parameter(Mandatory)][string]$Version,
      [Parameter(Mandatory)][string]$Pfx, [Parameter(Mandatory)][string]$PfxPasswordFile, [string]$SignAlso = '')
$ErrorActionPreference = 'Stop'
function Tool($name) {
    # The Windows SDK's copy first: the one in electron-builder's cache is old and cannot sign an MSIX.
    foreach ($root in "${env:ProgramFiles(x86)}\Windows Kits\10\bin", "$env:LOCALAPPDATA\electron-builder\Cache") {
        $t = Get-ChildItem $root -Recurse -Filter $name -ErrorAction SilentlyContinue |
            Where-Object { $_.FullName -match '\\x64\\' } | Sort-Object FullName | Select-Object -Last 1
        if ($t) { return $t.FullName }
    }
    throw "$name not found (Windows SDK)"
}
$makeappx = Tool 'makeappx.exe'
$signtool = Tool 'signtool.exe'
$pw = (Get-Content $PfxPasswordFile -Raw).Trim()
$F = [System.Security.Cryptography.X509Certificates.X509KeyStorageFlags]
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltinRole]::Administrator)
$flags = if ($admin) { $F::MachineKeySet -bor $F::PersistKeySet } else { $F::PersistKeySet }
$cert = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2($Pfx, $pw, $flags)
$store = New-Object System.Security.Cryptography.X509Certificates.X509Store('My', $(if ($admin) { 'LocalMachine' } else { 'CurrentUser' }))
$store.Open('ReadWrite'); $store.Add($cert)
$pack = Join-Path $env:TEMP "adam-msix-$PID"
try {
    $sign = @('sign') + $(if ($admin) { '/sm' }) + @('/s', 'My', '/fd', 'SHA256', '/sha1', $cert.Thumbprint, '/d', 'Adam')
    if ($SignAlso) { & $signtool @sign $SignAlso; if ($LASTEXITCODE) { throw "signing $SignAlso failed" } }
    New-Item -ItemType Directory -Force "$pack\app", "$pack\assets" | Out-Null
    Copy-Item "$Stage\*" "$pack\app" -Recurse
    Copy-Item "$Assets\*" "$pack\assets"
    # The manifest names each logo without a scale: give it the 100% one.
    Get-ChildItem "$pack\assets\*.scale-100.png" | ForEach-Object { Copy-Item $_ ($_.FullName -replace '\.scale-100', '') }
    $schemes = 'adam', 'music', 'musics', 'itms', 'itmss', 'itunes', 'itals', 'italss', 'itvls', 'itvlss', 'itsradio', 'itunesradio', 'daap', 'itpc'
    $protocols = ($schemes | ForEach-Object { "        <uap3:Extension Category=`"windows.protocol`"><uap3:Protocol Name=`"$_`" Parameters=`"&quot;%1&quot;`"><uap:DisplayName>Adam</uap:DisplayName></uap3:Protocol></uap3:Extension>" }) -join "`n"
    (Get-Content $Manifest -Raw).Replace('@PUBLISHER@', [Security.SecurityElement]::Escape($cert.Subject)).Replace('@VERSION@', $Version).Replace('@PROTOCOLS@', $protocols) |
        Set-Content "$pack\AppxManifest.xml" -Encoding UTF8
    & $makeappx pack /o /d $pack /p $Out; if ($LASTEXITCODE) { throw 'makeappx failed' }
    & $signtool @sign $Out; if ($LASTEXITCODE) { throw 'signing the MSIX failed' }
} finally {
    $store.Remove($cert); $store.Close()
    Remove-Item $pack -Recurse -Force -ErrorAction SilentlyContinue
}

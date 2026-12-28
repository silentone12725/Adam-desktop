<#
.SYNOPSIS
  Builds the Windows installer: dist\adam-setup-<version>.exe

.DESCRIPTION
  1. libdrm_client.dll      mingw32-make -C drm windows-build  (the hybris wrapper + libcrypto)
  2. engine.exe             go build (CGO, adamplay_backend tag, libvlc)
  3. runtime DLLs           libcrypto and its MSYS2 UCRT64 dependencies
  4. VLC runtime subset     libvlc.dll, libvlccore.dll and the audio-side plugins
  5. renderer bundles       verified present (committed; Linux CI checks they are fresh)
  6. NSIS installer         electron-builder --win

  Nightly (lossless on Windows): pass -HybrisDir, a libhybris-win build directory holding libhybris-core.dll and
  hybris-linker\q.so. They are packed next to libdrm_client.dll (q.so takes the place of drm\hybris-linker\q.so in the
  build and is restored afterwards). Apple's FairPlay libraries are downloaded by the app on first launch.
  Without -HybrisDir the installer is the release one: the DRM DLL is built but the Android runtime is not shipped.

  -EngineExe packs a prebuilt engine.exe instead of running go build (for example one cross-compiled on Linux with
  llvm-mingw, when Defender blocks the cgo build on Windows).

  Signing (optional): -Pfx with -PfxPasswordFile (or -PfxPassword) signs engine.exe, libdrm_client.dll,
  libhybris-core.dll, composition-backdrop.dll and, through electron-builder, the app executable, the uninstaller and
  dist\adam-setup-<version>.exe, with SHA-256 and an RFC 3161 timestamp from -TimestampUrl. Third-party DLLs (VLC,
  libcrypto) keep their own signatures. The certificate is imported into the current user's store for the build and
  removed again. A self-issued certificate (the repo's signing\ copy, CN=Silent One) gives the installer a publisher
  name and tamper protection, but Windows and SmartScreen show it as untrusted on any machine that has not installed
  the matching .cer; only a certificate from a public authority clears the SmartScreen warning.

  Release decision (checked on the Windows VM with downloaded-file marking): signing the .exe with the self-issued
  certificate changes nothing for an ordinary user. SmartScreen's "Windows protected your PC" page and "Unknown
  publisher" appear for the unsigned and the signed installer alike; "Silent One" is shown only on a machine that has
  imported the certificate as a trusted root. So the .exe release is NOT signed until a certificate from a public
  authority exists; only the MSIX has to be signed (build-msix.ps1). The options above stay for that day and for testing.

  Prerequisites: MSYS2 UCRT64 (gcc, make, openssl) on PATH, Go, Node, a 64-bit VLC 3.x install,
  and git (to fetch the libvlc headers, which the VLC installer does not ship).

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1
  powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1 -VlcDir D:\vlc -SkipInstaller
  powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1 -Pfx "signing\Silent One Code Signing.pfx" -PfxPasswordFile "signing\Silent One Code Signing.pfx.pwd"
#>
param(
    [string]$VlcDir = 'C:\Program Files\VideoLAN\VLC',
    [string]$VlcInclude = '',      # a directory containing vlc\vlc.h; fetched from VideoLAN's git when empty
    [string]$Msys = 'C:\msys64\ucrt64\bin',
    [string]$HybrisDir = '',       # nightly: a libhybris-win build directory (libhybris-core.dll, hybris-linker\q.so)
    [string]$EngineExe = '',       # a prebuilt engine.exe (cgo + adamplay_backend, e.g. cross-compiled on Linux) to pack instead of building one
    [string]$RustEngineExe = '',   # engine-rs.exe (cargo build --release -p bad-apple-server): packed beside engine.exe, chosen with ADAM_ENGINE_IMPL=rust
    [switch]$SkipInstaller,
    [string]$Pfx = '',                    # a code-signing certificate (.pfx): sign the binaries and the installer
    [string]$PfxPasswordFile = '',        # a text file holding the password (a trailing line break is ignored)
    [securestring]$PfxPassword = $null,   # or the password itself
    [string]$TimestampUrl = 'http://timestamp.digicert.com'   # RFC 3161 server; unreachable: the signature has no timestamp
)
$ErrorActionPreference = 'Stop'
$Repo = (Resolve-Path "$PSScriptRoot\..").Path
$Electron = Join-Path $Repo 'electron'
$Out = Join-Path $Electron 'dist\resources-win'

function Need($cmd) { if (-not (Get-Command $cmd -ErrorAction SilentlyContinue)) { throw "'$cmd' is required but not on PATH" } }
foreach ($t in 'go', 'node', 'npm', 'gcc', 'mingw32-make') { Need $t }
if (-not (Test-Path "$VlcDir\libvlc.dll")) { throw "libvlc.dll not found in $VlcDir (install 64-bit VLC 3.x or pass -VlcDir)" }
if (-not (Test-Path "$Msys\libcrypto-3-x64.dll")) { throw "libcrypto-3-x64.dll not found in $Msys (pacman -S mingw-w64-ucrt-x86_64-openssl)" }
$Version = (Get-Content "$Electron\package.json" -Raw | ConvertFrom-Json).version
Write-Host "Building Adam $Version for Windows..."

# ── Signing inputs (checked now, so a bad certificate fails before the long build) ──
$Sign = [bool]$Pfx
$signPlain = ''
$signImported = $null
$SignCfg = Join-Path $Electron 'electron-builder.sign.json'
$SignHook = Join-Path $Electron 'dist\win-sign.cjs'
if ($Sign) {
    if (-not (Test-Path $Pfx)) { throw "-Pfx: $Pfx not found" }
    if ($PfxPasswordFile) { $signPlain = (Get-Content $PfxPasswordFile -Raw).Trim() }
    elseif ($PfxPassword) { $signPlain = [Runtime.InteropServices.Marshal]::PtrToStringAuto([Runtime.InteropServices.Marshal]::SecureStringToBSTR($PfxPassword)) }
    else { throw 'signing needs -PfxPasswordFile or -PfxPassword' }
    $signCert = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2($Pfx, $signPlain)
    if (-not $signCert.HasPrivateKey) { throw 'the .pfx has no private key' }
    if ($signCert.NotAfter -le (Get-Date)) { throw "the certificate expired on $($signCert.NotAfter)" }
    # The SDK signtool signs by thumbprint, so the password never appears on a command line.
    $signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin" -Recurse -Filter signtool.exe -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -match '\\x64\\' } | Sort-Object FullName | Select-Object -Last 1
    if (-not $signtool) { throw 'signtool.exe (Windows SDK) not found under Windows Kits\10\bin' }
    Write-Host "Signing as '$($signCert.Subject)' (thumbprint $($signCert.Thumbprint), valid until $($signCert.NotAfter.ToString('yyyy-MM-dd')))"
}
# Imports the signing certificate for the build. Elevated: with a machine key set into LocalMachine\My, which works in
# every kind of session (over SSH the user's DPAPI key store is not available, so signtool finds no usable key there).
# Otherwise into the current user's store. Remove-SigningCert undoes it, including the machine key container.
function Import-SigningCert($pfxPath, $plainPw) {
    $admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltinRole]::Administrator)
    if ($admin) {
        $F = [System.Security.Cryptography.X509Certificates.X509KeyStorageFlags]
        $c = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2($pfxPath, $plainPw, ($F::MachineKeySet -bor $F::PersistKeySet))
        $st = New-Object System.Security.Cryptography.X509Certificates.X509Store('My', 'LocalMachine'); $st.Open('ReadWrite'); $st.Add($c); $st.Close()
        return @{ Cert = $c; Machine = $true }
    }
    $c = Import-PfxCertificate -FilePath $pfxPath -CertStoreLocation Cert:\CurrentUser\My -Password (ConvertTo-SecureString $plainPw -AsPlainText -Force)
    if (-not $c -or -not $c.Thumbprint) { throw 'could not import the signing certificate' }
    return @{ Cert = $c; Machine = $false }
}
function Remove-SigningCert($imp) {
    if (-not $imp) { return }
    $loc = if ($imp.Machine) { 'LocalMachine' } else { 'CurrentUser' }
    $st = New-Object System.Security.Cryptography.X509Certificates.X509Store('My', $loc); $st.Open('ReadWrite'); $st.Remove($imp.Cert); $st.Close()
    if ($imp.Machine) { try { $imp.Cert.PrivateKey.PersistKeyInCsp = $false; $imp.Cert.PrivateKey.Clear() } catch { } }
}
function Sign-File($path) {
    # Windows PowerShell 5.1 turns redirected native stderr into a terminating error under 'Stop', which would skip the
    # fallback below. The exit code is what is checked.
    $ErrorActionPreference = 'Continue'
    $storeArgs = if ($signImported.Machine) { @('/sm', '/s', 'My') } else { @() }
    $common = @('sign') + $storeArgs + @('/fd', 'SHA256', '/sha1', $signImported.Cert.Thumbprint, '/d', 'Adam')
    & $signtool.FullName @common '/tr' $TimestampUrl '/td' 'SHA256' $path 2>&1 | Out-Null
    if ($LASTEXITCODE -ne 0) {
        Write-Warning "no timestamp for $path (is $TimestampUrl reachable?): signing without one"
        & $signtool.FullName @common $path 2>&1 | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "signing failed: $path" }
    }
}

if (Test-Path $Out) { Remove-Item -Recurse -Force $Out }
New-Item -ItemType Directory -Force $Out | Out-Null

# cgo cannot take -I/-L paths containing spaces, so reach everything through spaceless junctions.
$Link = Join-Path $env:TEMP 'adam-build'
if (Test-Path $Link) {
    # A previous run left junctions to the VLC folder and to drm\ here. Remove-Item -Recurse can follow a junction
    # and delete the target's contents (reported for Windows PowerShell 5.1), so drop the links themselves first.
    Get-ChildItem $Link -Force | Where-Object { $_.Attributes -band [IO.FileAttributes]::ReparsePoint } |
        ForEach-Object { cmd /c rmdir "`"$($_.FullName)`"" | Out-Null }
    Remove-Item -Recurse -Force $Link
}
New-Item -ItemType Directory $Link | Out-Null
cmd /c mklink /J "$Link\vlc" "$VlcDir" | Out-Null
cmd /c mklink /J "$Link\drm" "$Repo\drm" | Out-Null

# ── 1. DRM client DLL ────────────────────────────────────────────────────────
Write-Host '[1/6] libdrm_client.dll'
mingw32-make -C "$Repo\drm" MINGW_CC=gcc MINGW_CXX=g++ windows-build | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'DRM client build failed' }
Copy-Item "$Repo\drm\build-windows\libdrm_client.dll" "$Repo\drm\libdrm_client.dll" -Force

# ── 2. Engine ────────────────────────────────────────────────────────────────
Write-Host '[2/6] engine.exe'
if (-not $VlcInclude) {
    $VlcInclude = Join-Path $env:TEMP 'adam-vlc-headers'
    if (-not (Test-Path "$VlcInclude\vlc\vlc.h")) {
        Need git
        $tmp = Join-Path $env:TEMP 'adam-vlc-src'
        if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp }
        git clone --depth 1 --branch 3.0.21 https://code.videolan.org/videolan/vlc.git $tmp
        if ($LASTEXITCODE -ne 0) { throw 'could not fetch the libvlc headers' }
        New-Item -ItemType Directory -Force "$VlcInclude\vlc" | Out-Null
        Copy-Item "$tmp\include\vlc\*.h" "$VlcInclude\vlc"
        (Get-Content "$tmp\include\vlc\libvlc_version.h.in" -Raw) `
            -replace '@VERSION_MAJOR@', '3' -replace '@VERSION_MINOR@', '0' -replace '@VERSION_REVISION@', '21' `
            -replace '@VERSION_EXTRA@', '0' -replace '@VERSION@', '3.0.21' |
            Set-Content "$VlcInclude\vlc\libvlc_version.h"
        Remove-Item -Recurse -Force $tmp
    }
}
cmd /c mklink /J "$Link\inc" "$VlcInclude" | Out-Null
$env:CGO_ENABLED = '1'
$env:CC = 'gcc'
$env:CGO_CFLAGS = "-I$($Link -replace '\\','/')/inc"
$env:CGO_LDFLAGS = "-L$($Link -replace '\\','/')/vlc -L$($Link -replace '\\','/')/drm"
if ($EngineExe) {
    if (-not (Test-Path $EngineExe)) { throw "-EngineExe: $EngineExe not found" }
    Copy-Item $EngineExe "$Out\engine.exe"
} else {
    Push-Location "$Repo\engine"
    try {
        go build -tags adamplay_backend -ldflags '-w -s' -trimpath -o "$Out\engine.exe" .\cmd
        if ($LASTEXITCODE -ne 0) { throw 'engine build failed' }
    } finally { Pop-Location }
}

# The Rust engine travels beside the Go one while both are supported: it opens libdrm_client.dll at run time
# (nothing is linked), so a plain `cargo build --release -p bad-apple-server` on Windows is all it takes.
if ($RustEngineExe) {
    if (-not (Test-Path $RustEngineExe)) { throw "-RustEngineExe: $RustEngineExe not found" }
    Copy-Item $RustEngineExe "$Out\engine-rs.exe"
}

# ── 3. Runtime DLLs ──────────────────────────────────────────────────────────
Write-Host '[3/6] runtime DLLs'
Copy-Item "$Repo\drm\libdrm_client.dll" $Out
# The Android linker shim is staged here (not taken from drm\ by electron-builder), so that the NSIS installer and a later
# MSIX both pack the one that matches libhybris-core.dll.
New-Item -ItemType Directory -Force (Join-Path $Out 'hybris-linker') | Out-Null
Copy-Item (Join-Path $Repo 'drm\hybris-linker\q.so') (Join-Path $Out 'hybris-linker\q.so') -Force
if ($HybrisDir) {
    foreach ($f in 'libhybris-core.dll', 'hybris-linker\q.so') {
        if (-not (Test-Path "$HybrisDir\$f")) { throw "-HybrisDir: $f not found in $HybrisDir" }
    }
    Copy-Item "$HybrisDir\libhybris-core.dll" $Out
    Copy-Item "$HybrisDir\hybris-linker\q.so" (Join-Path $Out 'hybris-linker\q.so') -Force
}
# libcrypto plus every MSYS2 DLL that it or the packed binaries (engine, DRM DLL, hybris core) import, transitively;
# system DLLs are skipped. libdrm_client.dll and libhybris-core.dll need libstdc++, libgcc_s and libwinpthread.
$queue = [System.Collections.Queue]::new(); $queue.Enqueue('libcrypto-3-x64.dll'); $seen = @{}
foreach ($bin in 'engine.exe', 'engine-rs.exe', 'libdrm_client.dll', 'libhybris-core.dll') {
    if (Test-Path "$Out\$bin") {
        & "$Msys\objdump.exe" -p "$Out\$bin" | Select-String 'DLL Name' | ForEach-Object { $queue.Enqueue(($_ -split ':')[1].Trim()) }
    }
}
while ($queue.Count) {
    $dll = $queue.Dequeue()
    if ($seen[$dll]) { continue }; $seen[$dll] = $true
    $path = Join-Path $Msys $dll
    if (-not (Test-Path $path)) { continue }
    Copy-Item $path $Out
    & "$Msys\objdump.exe" -p $path | Select-String 'DLL Name' | ForEach-Object { $queue.Enqueue(($_ -split ':')[1].Trim()) }
}

# ── 4. VLC runtime subset ────────────────────────────────────────────────────
Write-Host '[4/6] VLC subset'
$vlcOut = Join-Path $Out 'vlc'
New-Item -ItemType Directory -Force "$vlcOut\plugins" | Out-Null
Copy-Item "$VlcDir\libvlc.dll", "$VlcDir\libvlccore.dll" $vlcOut
foreach ($d in 'access', 'audio_filter', 'audio_mixer', 'audio_output', 'codec', 'demux', 'packetizer', 'stream_filter', 'control', 'misc') {
    if (Test-Path "$VlcDir\plugins\$d") { Copy-Item "$VlcDir\plugins\$d" "$vlcOut\plugins\$d" -Recurse }
}
# VLC's plugins.dat must describe exactly the packed subset. Without it libvlc_new loads every
# plugin DLL on each start, and on the first launch after an install Defender scans all of them:
# about a minute before the engine answers. With it VLC loads only the plugins it uses (~0.2 s).
# vlc-cache-gen itself pays that scan once, here at build time.
Remove-Item "$vlcOut\plugins\plugins.dat" -ErrorAction SilentlyContinue
$cacheGen = Join-Path $VlcDir 'vlc-cache-gen.exe'
if (Test-Path $cacheGen) {
    & $cacheGen "$vlcOut\plugins" | Out-Null
    if (-not (Test-Path "$vlcOut\plugins\plugins.dat")) { throw 'vlc-cache-gen did not write plugins.dat' }
} else {
    Write-Warning "vlc-cache-gen.exe not found in $VlcDir`: the first launch after install will stall while VLC loads every plugin"
}

# Minimal FFmpeg: the engine runs it for music-video remux and export. Prebuilt and committed
# (scripts/build-ffmpeg-windows.sh regenerates it), so the app needs nothing installed.
$ff = Join-Path $Repo 'third_party\ffmpeg-win'
if (-not (Test-Path "$ff\bin\ffmpeg.exe")) { throw "third_party\ffmpeg-win\bin\ffmpeg.exe is missing (git lfs pull, or run scripts/build-ffmpeg-windows.sh from an MSYS2 UCRT64 shell)" }
Copy-Item $ff (Join-Path $Out 'ffmpeg') -Recurse

# Apple's Android FairPlay libraries cannot ship with Adam: the app downloads them on first launch from the sources
# pinned in fairplay-libs.lock (electron\fairplay-fetch.mjs). Only our own empty stubs (libandroid, libOpenSLES, libdl)
# are packed, built on Linux with `make -C drm android-stubs` (they are ELF files).
Copy-Item (Join-Path $Repo 'drm\fairplay-libs.lock') $Out
$stubs = Join-Path $Repo 'drm\stubs\out'
if (Test-Path "$stubs\libdl.so") { Copy-Item $stubs (Join-Path $Out 'android-stubs') -Recurse }
else { Write-Warning 'drm\stubs\out is missing: run `make -C drm android-stubs` on Linux and copy it over, or lossless will not start on Windows' }

# The window blur: a native Windows Composition backdrop (electron\native). It is a build output, not committed;
# electron-builder packs it as resources\composition-backdrop.dll. Needs Visual Studio 2022 Build Tools and the
# Windows 10/11 SDK (the C++/WinRT headers), see native\build-composition-backdrop.cmd.
$Backdrop = Join-Path $Electron 'native\composition-backdrop.dll'
if (-not (Test-Path $Backdrop)) {
    Write-Host '      building composition-backdrop.dll'
    cmd /c "`"$Electron\native\build-composition-backdrop.cmd`""
    if (-not (Test-Path $Backdrop)) { throw 'composition-backdrop.dll was not built (install Visual Studio 2022 Build Tools with the Windows SDK)' }
}

# ── 5. Renderer bundles ──────────────────────────────────────────────────────
Write-Host '[5/6] renderer bundles'
Push-Location $Electron
try {
    npm install --no-audit --no-fund
    if ($LASTEXITCODE -ne 0) { throw 'npm install failed' }
    # npm 11 skips install scripts until approved; fetch the Electron binary ourselves if needed.
    if (-not (Test-Path 'node_modules\electron\dist\electron.exe')) { node node_modules\electron\install.js }
    # The injected bundles are committed and rebuilt by scripts/build-renderer.sh (bash) on Linux,
    # where CI checks they are current. Here they only have to exist.
    foreach ($b in 'engine-bundle.js', 'engine-sse-bundle.js', 'smart-cache-bundle.js', 'vision-bundle.js') {
        if (-not (Test-Path "$Electron\$b") -or (Get-Item "$Electron\$b").Length -eq 0) { throw "electron\$b is missing; run scripts/build-renderer.sh on Linux and commit it" }
    }

    if ($SkipInstaller) { Write-Host "Skipped installer. Resources are in $Out"; return }

    # ── 6. Installer ─────────────────────────────────────────────────────────
    Write-Host '[6/6] electron-builder --win'
    $builderArgs = @()
    if ($Sign) {
        $signImported = Import-SigningCert $Pfx $signPlain
        # Our own binaries are signed here; electron-builder signs the app exe, the uninstaller and the installer.
        foreach ($f in "$Out\engine.exe", "$Out\engine-rs.exe", "$Out\libdrm_client.dll", "$Out\libhybris-core.dll", "$Electron\native\composition-backdrop.dll") {
            if (Test-Path $f) { Write-Host "  signing $(Split-Path $f -Leaf)"; Sign-File $f }
        }
        $env:ADAM_SIGNTOOL = $signtool.FullName
        $env:ADAM_SIGN_THUMBPRINT = $signImported.Cert.Thumbprint
        $env:ADAM_SIGN_MACHINE = if ($signImported.Machine) { '1' } else { '' }
        $env:ADAM_SIGN_TIMESTAMP = $TimestampUrl
        $env:CSC_KEY_PASSWORD = $signPlain
        @'
const { execFileSync } = require('child_process');
module.exports = async (config) => {
    const run = (extra) => execFileSync(process.env.ADAM_SIGNTOOL, ['sign', ...(process.env.ADAM_SIGN_MACHINE === '1' ? ['/sm', '/s', 'My'] : []), '/fd', 'SHA256', '/sha1', process.env.ADAM_SIGN_THUMBPRINT, '/d', 'Adam', ...extra, config.path], { stdio: 'pipe' });
    try { run(['/tr', process.env.ADAM_SIGN_TIMESTAMP, '/td', 'SHA256']); }
    catch { run([]); } // no timestamp server reachable: valid for the certificate's lifetime
};
'@ | Set-Content $SignHook -Encoding utf8
        @'
const fs = require('fs');
const [,, out, hook, pfx] = process.argv;
const b = JSON.parse(fs.readFileSync('package.json', 'utf8')).build;
b.win = { ...b.win, signtoolOptions: { certificateFile: pfx, sign: hook, signingHashAlgorithms: ['sha256'] } };
fs.writeFileSync(out, JSON.stringify(b, null, 2));
'@ | Set-Content "$Electron\dist\gen-sign-config.cjs" -Encoding utf8
        node "$Electron\dist\gen-sign-config.cjs" $SignCfg $SignHook $Pfx
        if ($LASTEXITCODE -ne 0) { throw 'could not generate the signing config' }
        $builderArgs = @('--config', $SignCfg)
    }
    # Build stamp (channel, commit); without bash the app reports its channel as "unknown".
    if (Get-Command bash -ErrorAction SilentlyContinue) { bash "$PSScriptRoot/stamp-build.sh" } else { Write-Warning 'bash not found: no build stamp' }
    npx electron-builder --win nsis @builderArgs
    if ($LASTEXITCODE -ne 0) { throw 'electron-builder failed' }
} finally {
    Pop-Location
    Remove-Item Env:\CSC_KEY_PASSWORD, Env:\ADAM_SIGNTOOL, Env:\ADAM_SIGN_THUMBPRINT, Env:\ADAM_SIGN_TIMESTAMP, Env:\ADAM_SIGN_MACHINE -ErrorAction SilentlyContinue
    Remove-SigningCert $signImported
    Remove-Item $SignCfg, $SignHook, "$Electron\dist\gen-sign-config.cjs" -Force -ErrorAction SilentlyContinue
    $signPlain = ''
}
Write-Host "Done: $Electron\dist\adam-setup-$Version.exe"
if ($Sign) {
    $sig = Get-AuthenticodeSignature "$Electron\dist\adam-setup-$Version.exe"
    Write-Host "Signature: $($sig.Status) by $($sig.SignerCertificate.Subject)  (NotTrusted is expected until the .cer is trusted on the machine)"
}

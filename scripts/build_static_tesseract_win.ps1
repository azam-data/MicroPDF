<#
.SYNOPSIS
  Builds a minimal, 100% self-contained, PNG-only static tesseract.exe for Windows x64.
  - Statically links zlib 1.3.1 + libpng 1.6.44 + Leptonica 1.84.1 (PNG-only) + Tesseract 5.4.1 (LSTM-only)
  - Uses MSVC /MT static runtime (zero DLLs required — no vcruntime140.dll, no libpng, no libtiff, no OpenSSL)
  - Designed to be cached via actions/cache keyed on this script's hash.
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$OutExe,
    [string]$WorkDir = "ocr_static_build"
)

$ErrorActionPreference = "Stop"

function Invoke-Checked {
    param([string]$File, [string[]]$ArgList)
    Write-Host ">> $File $($ArgList -join ' ')"
    & $File @ArgList
    if ($LASTEXITCODE -ne 0) {
        throw "Command failed with exit code ${LASTEXITCODE}: $File $($ArgList -join ' ')"
    }
}

function Fetch-And-Verify {
    param([string]$Url, [string]$OutFile, [string]$ExpectedSha256)
    if (-not (Test-Path $OutFile)) {
        Write-Host "Downloading $Url ..."
        Invoke-WebRequest -Uri $Url -OutFile $OutFile
    }
    $actual = (Get-FileHash -Path $OutFile -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $ExpectedSha256) {
        Remove-Item $OutFile -Force -ErrorAction SilentlyContinue
        throw "SHA-256 mismatch for ${OutFile}: expected $ExpectedSha256 got $actual"
    }
}

$workAbs = [System.IO.Path]::GetFullPath($WorkDir)
$srcDir = Join-Path $workAbs "src"
$bldDir = Join-Path $workAbs "build"
$prefix = Join-Path $workAbs "prefix"
$prefixFwd = $prefix.Replace('\', '/')

New-Item -ItemType Directory -Force -Path $srcDir, $bldDir, $prefix | Out-Null

# 1. Fetch & verify pinned upstream source archives
$archives = @(
    @{
        Name = "zlib-1.3.1.tar.gz"
        Url  = "https://github.com/madler/zlib/releases/download/v1.3.1/zlib-1.3.1.tar.gz"
        Sha  = "9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23"
    },
    @{
        Name = "libpng-1.6.44.tar.gz"
        Url  = "https://github.com/pnggroup/libpng/archive/refs/tags/v1.6.44.tar.gz"
        Sha  = "0ef5b633d0c65f780c4fced27ff832998e71478c13b45dfb6e94f23a82f64f7c"
    },
    @{
        Name = "leptonica-1.84.1.tar.gz"
        Url  = "https://github.com/DanBloomberg/leptonica/releases/download/1.84.1/leptonica-1.84.1.tar.gz"
        Sha  = "2b3e1254b1cca381e77c819b59ca99774ff43530209b9aeb511e1d46588a64f6"
    },
    @{
        Name = "tesseract-5.4.1.tar.gz"
        Url  = "https://github.com/tesseract-ocr/tesseract/archive/refs/tags/5.4.1.tar.gz"
        Sha  = "c4bc2a81c12a472f445b7c2fb4705a08bd643ef467f51ec84f0e148bd368051b"
    }
)

foreach ($a in $archives) {
    $tarPath = Join-Path $srcDir $a.Name
    Fetch-And-Verify -Url $a.Url -OutFile $tarPath -ExpectedSha256 $a.Sha
    Invoke-Checked -File "tar" -ArgList @("-xzf", $tarPath, "-C", $srcDir)
}

$commonFlags = @(
    "-G", "Ninja",
    "-DCMAKE_BUILD_TYPE=Release",
    "-DCMAKE_POLICY_VERSION_MINIMUM=3.5",
    "-DCMAKE_POLICY_DEFAULT_CMP0091=NEW",
    "-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded",
    "-DCMAKE_INSTALL_PREFIX=$prefixFwd",
    "-DCMAKE_PREFIX_PATH=$prefixFwd"
)

# 2. Build static zlib
Invoke-Checked -File "cmake" -ArgList (
    @("-S", (Join-Path $srcDir "zlib-1.3.1"), "-B", (Join-Path $bldDir "zlib")) +
    $commonFlags +
    @("-DBUILD_SHARED_LIBS=OFF", "-DZLIB_BUILD_EXAMPLES=OFF")
)
Invoke-Checked -File "cmake" -ArgList @("--build", (Join-Path $bldDir "zlib"), "--target", "install", "--parallel")

$zlibLib = Get-ChildItem (Join-Path $prefix "lib") -Filter "zlibstatic*.lib" | Select-Object -First 1
if (-not $zlibLib) {
    $zlibLib = Get-ChildItem (Join-Path $prefix "lib") -Filter "z*.lib" | Select-Object -First 1
}
if (-not $zlibLib) { throw "Could not locate installed static zlib .lib in $prefix\lib" }
$zlibLibFwd = $zlibLib.FullName.Replace('\', '/')
$incFwd = (Join-Path $prefix "include").Replace('\', '/')

# 3. Build static libpng
Invoke-Checked -File "cmake" -ArgList (
    @("-S", (Join-Path $srcDir "libpng-1.6.44"), "-B", (Join-Path $bldDir "libpng")) +
    $commonFlags +
    @(
        "-DPNG_SHARED=OFF",
        "-DPNG_STATIC=ON",
        "-DPNG_TESTS=OFF",
        "-DPNG_TOOLS=OFF",
        "-DZLIB_LIBRARY=$zlibLibFwd",
        "-DZLIB_INCLUDE_DIR=$incFwd"
    )
)
Invoke-Checked -File "cmake" -ArgList @("--build", (Join-Path $bldDir "libpng"), "--target", "install", "--parallel")

$pngLib = Get-ChildItem (Join-Path $prefix "lib") -Filter "libpng*static*.lib" | Select-Object -First 1
if (-not $pngLib) {
    $pngLib = Get-ChildItem (Join-Path $prefix "lib") -Filter "*png*.lib" | Select-Object -First 1
}
if (-not $pngLib) { throw "Could not locate installed static libpng .lib in $prefix\lib" }
$pngLibFwd = $pngLib.FullName.Replace('\', '/')

# 4. Build static Leptonica (PNG + ZLIB ONLY — no TIFF, JPEG, GIF, WebP, OpenJPEG)
Invoke-Checked -File "cmake" -ArgList (
    @("-S", (Join-Path $srcDir "leptonica-1.84.1"), "-B", (Join-Path $bldDir "leptonica")) +
    $commonFlags +
    @(
        "-DBUILD_SHARED_LIBS=OFF",
        "-DBUILD_PROG=OFF",
        "-DSW_BUILD=OFF",
        "-DENABLE_ZLIB=ON",
        "-DENABLE_PNG=ON",
        "-DENABLE_GIF=OFF",
        "-DENABLE_JPEG=OFF",
        "-DENABLE_TIFF=OFF",
        "-DENABLE_WEBP=OFF",
        "-DENABLE_OPENJPEG=OFF",
        "-DZLIB_LIBRARY=$zlibLibFwd",
        "-DZLIB_INCLUDE_DIR=$incFwd",
        "-DPNG_LIBRARY=$pngLibFwd",
        "-DPNG_PNG_INCLUDE_DIR=$incFwd"
    )
)
Invoke-Checked -File "cmake" -ArgList @("--build", (Join-Path $bldDir "leptonica"), "--target", "install", "--parallel")

$leptDirFwd = (Join-Path $prefix "lib/cmake/leptonica").Replace('\', '/')

# 5. Build static Tesseract 5.4.1 (LSTM-only, no curl, no archive, no tiff, no training tools)
# Work around upstream Tesseract 5.4.1 CMake bug: install(FILES $<TARGET_PDB_FILE:libtesseract> ...)
# fails under MSVC when BUILD_SHARED_LIBS=OFF because static libraries have no linker PDB file.
$tessCmake = Join-Path $srcDir "tesseract-5.4.1/CMakeLists.txt"
(Get-Content $tessCmake) | Where-Object { $_ -notmatch 'TARGET_PDB_FILE:libtesseract' } | Set-Content $tessCmake

Invoke-Checked -File "cmake" -ArgList (
    @("-S", (Join-Path $srcDir "tesseract-5.4.1"), "-B", (Join-Path $bldDir "tesseract")) +
    $commonFlags +
    @(
        "-DBUILD_SHARED_LIBS=OFF",
        "-DSW_BUILD=OFF",
        "-DWIN32_MT_BUILD=ON",
        "-DBUILD_TRAINING_TOOLS=OFF",
        "-DBUILD_TESTS=OFF",
        "-DDISABLE_TIFF=ON",
        "-DDISABLE_ARCHIVE=ON",
        "-DDISABLE_CURL=ON",
        "-DGRAPHICS_DISABLED=ON",
        "-DDISABLED_LEGACY_ENGINE=ON",
        "-DOPENMP_BUILD=OFF",
        "-DENABLE_LTO=OFF",
        "-DINSTALL_CONFIGS=OFF",
        "-DLeptonica_DIR=$leptDirFwd"
    )
)
Invoke-Checked -File "cmake" -ArgList @("--build", (Join-Path $bldDir "tesseract"), "--target", "tesseract", "--parallel")

$builtExeObj = Get-ChildItem (Join-Path $bldDir "tesseract") -Recurse -Filter "tesseract.exe" -File | Select-Object -First 1
if (-not $builtExeObj) {
    throw "Expected built binary tesseract.exe not found under $(Join-Path $bldDir 'tesseract')"
}
$builtExe = $builtExeObj.FullName

$outParent = Split-Path -Parent ([System.IO.Path]::GetFullPath($OutExe))
New-Item -ItemType Directory -Force -Path $outParent | Out-Null
Copy-Item $builtExe -Destination $OutExe -Force

$sizeMb = [math]::Round((Get-Item $OutExe).Length / 1MB, 2)
Write-Host "Built single-file static tesseract.exe: ${sizeMb} MB -> $OutExe"

# Verify zero non-system DLL dependencies via dumpbin
$dumpbin = Get-Command dumpbin -ErrorAction SilentlyContinue
if ($dumpbin) {
    $deps = & dumpbin /dependents $OutExe
    Write-Host ($deps -join "`n")
    $bad = $deps | Where-Object { $_ -match "\.dll\s*$" -and $_ -notmatch "(?i)(KERNEL32|ADVAPI32|USER32|WS2_32|GDI32|SHELL32|OLE32|RPCRT4|BCRYPT|CRYPT32|COMDLG32|SHLWAPI)\.dll" }
    if ($bad) {
        throw "Unexpected non-system DLL dependency in static tesseract.exe: $($bad -join ', ')"
    }
}

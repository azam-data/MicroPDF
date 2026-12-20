<#
.SYNOPSIS
  Builds a minimal, 100% self-contained, static jbig2.exe (jbig2enc + PBM-only Leptonica 1.84.1)
  for Windows x64 using MSVC /MT static runtime (0 external DLLs).
  - Apache-2.0 (jbig2enc) + BSD-2-Clause (Leptonica)
  - Designed to be cached via actions/cache keyed on this script's hash.
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$OutExe,
    [string]$WorkDir = "jbig2_static_build"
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

# 1. Fetch & verify pinned upstream sources
$leptCommit = "1.84.1"
$jbig2Commit = "4553595aa094cad7d55c4efc9657ea31db23c742"
$archives = @(
    @{
        Name = "leptonica-$leptCommit.tar.gz"
        Url  = "https://github.com/DanBloomberg/leptonica/releases/download/$leptCommit/leptonica-$leptCommit.tar.gz"
        Sha  = "2b3e1254b1cca381e77c819b59ca99774ff43530209b9aeb511e1d46588a64f6"
    },
    @{
        Name = "jbig2enc-$jbig2Commit.tar.gz"
        Url  = "https://github.com/agl/jbig2enc/archive/$jbig2Commit.tar.gz"
        Sha  = "c758d0c41aaaad266f53f3cbef2560b0df8886293add1dcb0eba80c2ff6ca873"
    }
)

foreach ($a in $archives) {
    $tarPath = Join-Path $srcDir $a.Name
    Fetch-And-Verify -Url $a.Url -OutFile $tarPath -ExpectedSha256 $a.Sha
    Invoke-Checked -File "tar" -ArgList @("-xzf", $tarPath, "-C", $srcDir)
}

# 2. Build static PBM-only Leptonica 1.84.1 (0 external image libs!)
$commonFlags = @(
    "-G", "Ninja",
    "-DCMAKE_BUILD_TYPE=Release",
    "-DCMAKE_POLICY_VERSION_MINIMUM=3.5",
    "-DCMAKE_POLICY_DEFAULT_CMP0091=NEW",
    "-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded",
    "-DCMAKE_INSTALL_PREFIX=$prefixFwd"
)

Invoke-Checked -File "cmake" -ArgList (
    @("-S", (Join-Path $srcDir "leptonica-$leptCommit"), "-B", (Join-Path $bldDir "leptonica")) +
    $commonFlags +
    @(
        "-DBUILD_SHARED_LIBS=OFF",
        "-DBUILD_PROG=OFF",
        "-DSW_BUILD=OFF",
        "-DENABLE_ZLIB=OFF",
        "-DENABLE_PNG=OFF",
        "-DENABLE_GIF=OFF",
        "-DENABLE_JPEG=OFF",
        "-DENABLE_TIFF=OFF",
        "-DENABLE_WEBP=OFF",
        "-DENABLE_OPENJPEG=OFF"
    )
)
Invoke-Checked -File "cmake" -ArgList @("--build", (Join-Path $bldDir "leptonica"), "--target", "install", "--parallel")

$leptLib = Get-ChildItem (Join-Path $prefix "lib") -Filter "leptonica*.lib" | Select-Object -First 1
if (-not $leptLib) { throw "Could not locate installed static leptonica .lib in $prefix\lib" }
$leptInc = Join-Path $prefix "include"
$jbig2Src = Join-Path $srcDir "jbig2enc-$jbig2Commit\src"

$outAbs = [System.IO.Path]::GetFullPath($OutExe)
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $outAbs) | Out-Null

# 3. Compile jbig2enc directly into a single static /MT jbig2.exe
$objDir = Join-Path $bldDir "jbig2_obj"
New-Item -ItemType Directory -Force -Path $objDir | Out-Null
$sources = @(
    (Join-Path $jbig2Src "jbig2.cc"),
    (Join-Path $jbig2Src "jbig2arith.cc"),
    (Join-Path $jbig2Src "jbig2comparator.cc"),
    (Join-Path $jbig2Src "jbig2enc.cc"),
    (Join-Path $jbig2Src "jbig2sym.cc")
)

$clArgs = @(
    "/nologo",
    "/O2",
    "/MT",
    "/EHsc",
    "/DVERSION=`"0.29`"",
    "/DNOMINMAX",
    "/D_CRT_SECURE_NO_WARNINGS",
    "/I$leptInc",
    "/I$jbig2Src",
    "/Fo$objDir\",
    "/Fe:$outAbs"
) + $sources + @(
    "/link",
    $leptLib.FullName,
    "ws2_32.lib",
    "advapi32.lib",
    "/OPT:REF",
    "/OPT:ICF"
)

Invoke-Checked -File "cl.exe" -ArgList $clArgs

# 4. Verify zero non-system DLL dependencies
$depsOut = & dumpbin /dependents $outAbs
$nonSystem = $depsOut | Select-String -Pattern '\.dll' | ForEach-Object { $_.Line.Trim() } | Where-Object {
    $_ -notmatch '^(KERNEL32|WS2_32|ADVAPI32|USER32|GDI32|SHELL32|OLE32|RPCRT4|BCRYPT|CRYPT32|NTDLL|API-MS-WIN-).*\.dll$'
}
if ($nonSystem) {
    throw "Static jbig2.exe has unexpected non-system DLL dependencies: $($nonSystem -join ', ')"
}

$exeMb = [math]::Round((Get-Item $outAbs).Length / 1MB, 2)
Write-Host "Built single-file static jbig2.exe: ${exeMb} MB -> $outAbs (0 external DLLs)"

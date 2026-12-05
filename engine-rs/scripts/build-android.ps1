<#
.SYNOPSIS
    Cross-compiles the Wukong Xiangqi engine library for Android.

.DESCRIPTION
    Configures the Android NDK clang as Cargo linker/CC/AR for the selected
    Rust target and builds `libwukong_xiangqi.so` in release mode.

.EXAMPLE
    .\build-android.ps1 -NdkPath "C:\Android\Sdk\ndk\26.1.10909125"

.EXAMPLE
    .\build-android.ps1 -NdkPath /opt/android-ndk -Target armv7-linux-androideabi `
        -ApiLevel 23 -OutDir ..\..\android\app\src\main\jniLibs\armeabi-v7a
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$NdkPath,

    [ValidateSet('aarch64-linux-android', 'armv7-linux-androideabi', 'x86_64-linux-android', 'i686-linux-android')]
    [string]$Target = 'aarch64-linux-android',

    [int]$ApiLevel = 21,

    [string]$OutDir
)

$ErrorActionPreference = 'Stop'

$clangPrefixes = @{
    'aarch64-linux-android'   = 'aarch64-linux-android'
    'armv7-linux-androideabi' = 'armv7a-linux-androideabi'
    'x86_64-linux-android'    = 'x86_64-linux-android'
    'i686-linux-android'      = 'i686-linux-android'
}

$hostTag = 'linux-x86_64'
$clangSuffix = ''
if ($env:OS -eq 'Windows_NT') {
    $hostTag = 'windows-x86_64'
    $clangSuffix = '.cmd'
}
else {
    $uname = ''
    try { $uname = (& uname -s) } catch { }
    if ($uname -eq 'Darwin') { $hostTag = 'darwin-x86_64' }
}

$toolchainBin = Join-Path $NdkPath "toolchains/llvm/prebuilt/$hostTag/bin"
$clang = Join-Path $toolchainBin ("{0}{1}-clang{2}" -f $clangPrefixes[$Target], $ApiLevel, $clangSuffix)
if (-not (Test-Path $clang)) {
    throw "NDK clang not found: $clang (check -NdkPath and -ApiLevel)"
}

$installedTargets = & rustup target list --installed
if ($installedTargets -notcontains $Target) {
    throw "Rust target '$Target' is not installed. Run: rustup target add $Target"
}

$slug = $Target.Replace('-', '_')
Set-Item -Path "Env:CARGO_TARGET_$($Target.ToUpperInvariant().Replace('-', '_'))_LINKER" -Value $clang
Set-Item -Path "Env:CC_$slug" -Value $clang

$arName = if ($env:OS -eq 'Windows_NT') { 'llvm-ar.exe' } else { 'llvm-ar' }
$ar = Join-Path $toolchainBin $arName
if (Test-Path $ar) {
    Set-Item -Path "Env:AR_$slug" -Value $ar
}

$crateDir = Split-Path -Parent $PSScriptRoot
Push-Location $crateDir
try {
    & cargo build --release --target $Target
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }
}
finally {
    Pop-Location
}

$library = Join-Path $crateDir "target/$Target/release/libwukong_xiangqi.so"
Write-Host "Built: $library"

if ($OutDir) {
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
    Copy-Item $library (Join-Path $OutDir 'libwukong_xiangqi.so') -Force
    Write-Host "Copied to: $OutDir"
}

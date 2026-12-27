# Build script for Sony Light Android (Rust cdylib + Kotlin RFCOMM bridge -> Debug/Release APK)
param(
    [switch]$Release,
    [switch]$DebugNative,
    [switch]$SkipApk
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $MyInvocation.MyCommand.Path

$SdkRoot = if ($env:ANDROID_HOME) { $env:ANDROID_HOME } elseif ($env:ANDROID_SDK_ROOT) { $env:ANDROID_SDK_ROOT } else { "$env:USERPROFILE\Android\Sdk" }
$NdkDir = Get-ChildItem -Directory (Join-Path $SdkRoot "ndk") | Sort-Object Name -Descending | Select-Object -First 1
if (-not $NdkDir) {
    throw "Android NDK not found under $SdkRoot\ndk"
}

$ToolchainBin = Join-Path $NdkDir.FullName "toolchains\llvm\prebuilt\windows-x86_64\bin"
$Linker = Join-Path $ToolchainBin "aarch64-linux-android26-clang.cmd"
$Ar = Join-Path $ToolchainBin "llvm-ar.exe"

if (-not (Test-Path $Linker)) {
    throw "NDK linker not found at $Linker"
}

# Build optimized release Rust native library by default (drastically lower CPU/battery usage and APK size).
$UseReleaseNative = $Release -or (-not $DebugNative)
$ProfileArgs = @(if ($UseReleaseNative) { "--release" })
$ProfileDir = if ($UseReleaseNative) { "release" } else { "debug" }
$ApkDir = if ($Release) { "release" } else { "debug" }

Write-Host "[1/3] Compiling sony-android (aarch64-linux-android, $ProfileDir) with NDK $($NdkDir.Name)..." -ForegroundColor Cyan
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $Linker
$env:CC_aarch64_linux_android = $Linker
$env:AR_aarch64_linux_android = $Ar

Push-Location $Root
try {
    & cargo build -p sony-android --target aarch64-linux-android @ProfileArgs
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

    $SoSrc = Join-Path $Root "target\aarch64-linux-android\$ProfileDir\libsony_android.so"
    $JniDir = Join-Path $Root "android\app\src\main\jniLibs\arm64-v8a"
    New-Item -ItemType Directory -Force -Path $JniDir | Out-Null
    Copy-Item -Force $SoSrc (Join-Path $JniDir "libsony_android.so")
    Write-Host "[2/3] Copied libsony_android.so ($ProfileDir) -> $JniDir" -ForegroundColor Green

    if (-not $SkipApk) {
        Write-Host "[3/3] Building Android APK via Gradle..." -ForegroundColor Cyan
        $env:ANDROID_HOME = $SdkRoot
        if (-not $env:JAVA_HOME -or -not (Test-Path (Join-Path $env:JAVA_HOME "bin\java.exe"))) {
            $javaCmd = Get-Command java -ErrorAction SilentlyContinue
            if ($javaCmd) {
                $env:JAVA_HOME = Split-Path -Parent (Split-Path -Parent $javaCmd.Source)
            }
        }
        Push-Location (Join-Path $Root "android")
        try {
            $AppTask = if ($Release) { ":app:assembleRelease" } else { ":app:assembleDebug" }
            $HelperTask = if ($Release) { ":xm4keep:assembleRelease" } else { ":xm4keep:assembleDebug" }
            & .\gradlew.bat $AppTask $HelperTask
            if ($LASTEXITCODE -ne 0) { throw "Gradle build failed" }
        } finally {
            Pop-Location
        }
        $ApkPath = Join-Path $Root "android\app\build\outputs\apk\$ApkDir\app-$ApkDir.apk"
        $HelperApkPath = Join-Path $Root "android\xm4keep\build\outputs\apk\$ApkDir\xm4keep-$ApkDir.apk"
        Write-Host "APK Ready: $ApkPath" -ForegroundColor Green
        Write-Host "Helper APK Ready: $HelperApkPath" -ForegroundColor Green
    }
} finally {
    Pop-Location
}

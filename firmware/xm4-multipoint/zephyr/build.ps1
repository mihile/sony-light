# Rebuild in a local, space-free Zephyr workspace. Produces an offline ELF only.
param([string]$Workspace = "$env:TEMP\xm4-zephyr-432")
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath $Workspace).Path
if ($root -match '\s') { throw 'Use a workspace path without whitespace' }
$env:ZEPHYR_BASE = Join-Path $root 'zephyr'
$env:ZEPHYR_TOOLCHAIN_VARIANT = 'gnuarmemb'
$env:GNUARMEMB_TOOLCHAIN_PATH = Join-Path $root 'gcc'
$env:Path = "$root\venv\Scripts;$root\gcc\bin;" + $env:Path
$python = Join-Path $root 'venv\Scripts\python.exe'
$build = Join-Path $root 'cortex'
$source = Join-Path $root 'app'
if ((git -C $env:ZEPHYR_BASE rev-parse HEAD) -ne '28af05ca658cbacf745fd5b099566311c58ccb1d') {
    throw 'Zephyr v4.3.2 required'
}
New-Item -ItemType Directory -Force -Path $source | Out-Null
foreach ($name in 'CMakeLists.txt','boards','dts','prj.conf','soc','src') {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot $name) -Destination $source -Recurse -Force
}
cmake -S $source -B $build -G Ninja -DBOARD=xm4_lab "-DPython3_EXECUTABLE=$python" "-DWEST_PYTHON=$python" -DUSE_CCACHE=OFF
if ($LASTEXITCODE) { throw 'Zephyr configuration failed' }
cmake --build $build --parallel 10
if ($LASTEXITCODE) { throw 'Zephyr build failed' }
& $python -B "$PSScriptRoot\verify.py" "$build\zephyr"
if ($LASTEXITCODE) { throw 'Offline verification failed' }
if (Get-Command gcc -ErrorAction SilentlyContinue) {
    $pairTest = Join-Path $root 'pair-test.exe'
    gcc -Wall -Wextra -Werror -std=c11 -O2 "$PSScriptRoot\src\pair_test.c" -o $pairTest
    if ($LASTEXITCODE) { throw 'Host policy test build failed' }
    & $pairTest
    if ($LASTEXITCODE) { throw 'Stereo policy test failed' }
}

# KeyPulse 本地编译环境（全部路径都位于 KeyPulse 内）
$Root = Split-Path -Parent $PSScriptRoot
$env:KEYPULSE_ROOT = $Root
# MinGW 目录必须排在 Rust 目录之前：Rust 自带的 libwinpthread-1.dll 与 MinGW gcc/cc1 需要的新版不兼容
$env:PATH = "$Root\toolchain\mingw64\bin;$Root\toolchain\rust\bin;$env:PATH"
$env:CARGO_HOME = "$Root\toolchain\cargo-home"
$env:CARGO_TARGET_DIR = "$Root\target"
$env:TMP = "$Root\build\tmp"
$env:TEMP = "$Root\build\tmp"
if (-not (Test-Path -LiteralPath $env:TMP)) {
    New-Item -ItemType Directory -Force -Path $env:TMP | Out-Null
}
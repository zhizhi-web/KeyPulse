# KeyPulse 本地编译环境（Rust / MinGW 工具链统一放在项目同级的 Tools 目录，KeyPulse 内只保留源码与编译产物）
$Root = Split-Path -Parent $PSScriptRoot
$Tools = Join-Path (Split-Path -Parent $Root) 'Tools'
$env:KEYPULSE_ROOT = $Root
$env:KEYPULSE_TOOLS = $Tools
# MinGW 目录必须排在 Rust 目录之前：Rust 自带的 libwinpthread-1.dll 与 MinGW gcc/cc1 需要的新版不兼容
$env:PATH = "$Tools\MinGW\bin;$Tools\Rust\bin;$env:PATH"
$env:CARGO_HOME = "$Tools\Rust\cargo-home"
$env:CARGO_TARGET_DIR = "$Root\target"
$env:TMP = "$Root\build\tmp"
$env:TEMP = "$Root\build\tmp"
if (-not (Test-Path -LiteralPath $env:TMP)) {
    New-Item -ItemType Directory -Force -Path $env:TMP | Out-Null
}
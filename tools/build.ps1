# 构建 Release 单文件 exe 并输出到 dist\KeyPulse.exe
. "$PSScriptRoot\env.ps1"
Push-Location $env:KEYPULSE_ROOT
try {
    & "$env:KEYPULSE_ROOT\toolchain\rust\bin\cargo.exe" build --release --locked 2>&1 | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed: $LASTEXITCODE" }
    $src = "$env:KEYPULSE_ROOT\target\x86_64-pc-windows-gnu\release\KeyPulse.exe"
    $dst = "$env:KEYPULSE_ROOT\dist\KeyPulse.exe"
    Copy-Item -LiteralPath $src -Destination $dst -Force
    $h = (Get-FileHash -LiteralPath $dst -Algorithm SHA256).Hash
    $len = (Get-Item -LiteralPath $dst).Length
    "BUILD OK: $dst  size=$len bytes ({0:N2} MB)  sha256={1}" -f ($len/1MB), $h
} finally {
    Pop-Location
}
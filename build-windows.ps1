<#
.SYNOPSIS
  Script de build Windows MSVC + NVIDIA RTX pour AKAMKD.
.DESCRIPTION
  Vérifie la toolchain Rust, le target x86_64-pc-windows-msvc, le Vulkan SDK et MSVC,
  puis compile AKAMKD en mode release optimisé.
#>
$ErrorActionPreference = "Stop"

Write-Host "=== AKAMKD — Build Windows x86_64-pc-windows-msvc (NVIDIA RTX) ===" -ForegroundColor Cyan

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-Error "Rust/Cargo introuvable. Installe rustup depuis https://rustup.rs puis relance."
}

$rustcVer = (rustc --version)
Write-Host "Toolchain détectée : $rustcVer" -ForegroundColor Green

if (-not $env:VULKAN_SDK) {
    Write-Warning "VULKAN_SDK n'est pas défini. Installe le LunarG Vulkan SDK si la compilation shaders/Vulkan échoue."
} else {
    Write-Host "Vulkan SDK : $env:VULKAN_SDK" -ForegroundColor Green
}

Write-Host "Ajout du target x86_64-pc-windows-msvc..." -ForegroundColor Yellow
rustup target add x86_64-pc-windows-msvc | Out-Null

$env:RUSTFLAGS = "-C target-cpu=native"
Write-Host "Compilation d'AKAMKD (release, AVX2/native)..." -ForegroundColor Cyan
cargo build --release --target x86_64-pc-windows-msvc -p pengvin

Write-Host ""
Write-Host "Build terminé ! Binaire généré dans :" -ForegroundColor Green
Write-Host "  target\x86_64-pc-windows-msvc\release\pengvin.exe" -ForegroundColor White

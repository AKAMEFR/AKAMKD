<#
.SYNOPSIS
    Script de vérification matérielle NVIDIA RTX et de compilation Windows MSVC pour AKAMKD.
.EXAMPLE
    .\build-windows-nvidia.ps1
    .\build-windows-nvidia.ps1 -CheckOnly
#>
[CmdletBinding()]
param(
    [switch]$CheckOnly,
    [switch]$DebugBuild
)

$ErrorActionPreference = "Stop"

Write-Host "=== AKAMKD — Preflight & Build Windows NVIDIA RTX ===" -ForegroundColor Cyan

# 1. Vérification NVIDIA GPU, Pilote, VRAM et Resizable BAR
$nvidiaSmi = Get-Command nvidia-smi -ErrorAction SilentlyContinue
if ($nvidiaSmi) {
    $gpuInfo = & nvidia-smi --query-gpu=name,driver_version,memory.total --format=csv,noheader 2>$null
    Write-Host "[OK] GPU NVIDIA détecté : $gpuInfo" -ForegroundColor Green

    $barInfo = & nvidia-smi -q 2>$null | Select-String -Pattern "BAR1 Memory Usage" -Context 0,3
    if ($barInfo) {
        Write-Host "[INFO] Statut BAR1 / Resizable BAR :" -ForegroundColor DarkCyan
        $barInfo | ForEach-Object { Write-Host "       $($_.Line.Trim())" }
    }
} else {
    Write-Warning "nvidia-smi introuvable. Installez les derniers pilotes NVIDIA Game Ready."
}

# 2. Vérification Vulkan + NVML + NGX (DLSS)
$sys32 = Join-Path $env:WINDIR "System32"
foreach ($dll in @("vulkan-1.dll", "nvml.dll")) {
    $p = Join-Path $sys32 $dll
    if (Test-Path $p) {
        Write-Host "[OK] $dll présent ($p)" -ForegroundColor Green
    } else {
        Write-Warning "$dll absent dans System32 — vérifiez le pilote NVIDIA et le runtime Vulkan."
    }
}

$ngxFound = Get-ChildItem -Path "$sys32\DriverStore\FileRepository" -Filter "_nvngx.dll" -Recurse -ErrorAction SilentlyContinue | Select-Object -First 1
if ($ngxFound) {
    Write-Host "[OK] NVIDIA NGX/DLSS détecté ($($ngxFound.FullName))" -ForegroundColor Green
} else {
    Write-Warning "_nvngx.dll introuvable dans DriverStore (DLSS natif nécessitera une carte RTX + pilote Game Ready)."
}

# 3. Vérification Vulkan SDK
if ($env:VULKAN_SDK -and (Test-Path $env:VULKAN_SDK)) {
    Write-Host "[OK] VULKAN_SDK = $env:VULKAN_SDK" -ForegroundColor Green
} else {
    Write-Warning "Variable VULKAN_SDK non définie. Installez le LunarG Vulkan SDK si des headers Vulkan sont requis."
}

# 4. Vérification Rust Toolchain + cible x86_64-pc-windows-msvc
$rustc = Get-Command rustc -ErrorAction SilentlyContinue
if (-not $rustc) {
    throw "rustc introuvable. Installez Rust via https://rustup.rs/ (toolchain 1.100+ / nightly requise)."
}
$rustVer = & rustc --version
Write-Host "[OK] Toolchain : $rustVer" -ForegroundColor Green

if (Get-Command rustup -ErrorAction SilentlyContinue) {
    & rustup target add x86_64-pc-windows-msvc | Out-Null
}

if ($CheckOnly) {
    Write-Host "`nMode -CheckOnly terminé : prérequis vérifiés." -ForegroundColor Cyan
    exit 0
}

# 5. Compilation AKAMKD (x86_64-pc-windows-msvc)
$profileArgs = if ($DebugBuild) { @() } else { @("--release") }
Write-Host "`nLancement de : cargo build $($profileArgs -join ' ') --target x86_64-pc-windows-msvc -p pengvin" -ForegroundColor Cyan
$priorLto = $env:CARGO_PROFILE_RELEASE_LTO
try {
    $env:CARGO_PROFILE_RELEASE_LTO = "off"
    & cargo build @profileArgs --locked --config 'profile.release.codegen-units=8' --config 'profile.release.debug=0' --jobs 3 --target x86_64-pc-windows-msvc -p pengvin
} finally {
    $env:CARGO_PROFILE_RELEASE_LTO = $priorLto
}

if ($LASTEXITCODE -ne 0) {
    throw "Échec de la compilation Windows MSVC (code $LASTEXITCODE)."
}

$binDir = if ($DebugBuild) { "target\x86_64-pc-windows-msvc\debug" } else { "target\x86_64-pc-windows-msvc\release" }
Write-Host "`n[SUCCÈS] Build AKAMKD Windows terminé dans $binDir" -ForegroundColor Green
Write-Host "Copiez config.windows-nvidia.example.toml pour démarrer avec les réglages NVIDIA RTX recommandés." -ForegroundColor Cyan

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/splash.svg">
    <img src="assets/logo-light.svg" alt="AKAMKD" width="460">
  </picture>
</p>

<h1 align="center">AKAMKD</h1>

<p align="center">
  Windows & NVIDIA RTX Edition (fork AKAMKD)
</p>

## Note

AKAMKD est le fork orienté Windows natif + NVIDIA RTX (Vulkan/DLSS/Reflex) avec UI dédiée.


## Requirements (Windows & NVIDIA RTX)

- **OS** : Windows 10/11 64-bit (ou Linux x86_64).
- **GPU** : **NVIDIA GeForce RTX 20 / 30 / 40 / 50** avec pilotes Game Ready récents et **Resizable BAR activé** dans le BIOS (AMD RDNA 2/3/4 reste compatible sous Linux).
- **CPU** : processeur x86-64 avec AVX2.
- **Compilation locale** : [Rustup](https://rustup.rs) (`nightly` / `1.100+`), MSVC Build Tools (Visual Studio) et Vulkan SDK.

## Fonctionnalités clés AKAMKD (NVIDIA RTX)

- **Vulkan natif Windows (`vulkan-1.dll`)** avec surface `VK_KHR_win32_surface` et détection matérielle `nvml.dll`.
- **NVIDIA DLSS Super Resolution, DLSS Frame Generation (DLSS-G) & DLSS Ray Reconstruction** via NGX natif (`_nvngx.dll` / `nvngx_dlss.dll`).
- **NVIDIA Reflex (`VK_NV_low_latency2`)** + frame pacing QPC + timer Windows 0,5 ms / MMCSS `Games`.
- **Arena mémoire VRAM/RAM** portée sur `VirtualAlloc`/`VirtualFree` et pré-compilation multi-workers des shaders (anti-stuttering).
- **Build automatisé GitHub Actions** : chaque push sur `akamkd-win-nvidia` compile `AKAMKD.exe` (`x86_64-pc-windows-msvc`, `opt-level = 3`, `LTO fat`) sur runner `windows-latest` et publie l'archive testable par la communauté.

## Build rapide sur Windows

```powershell
.\build-windows-nvidia.ps1
```

Copiez ensuite `config.windows-nvidia.example.toml` vers `%APPDATA%\AKAMKD\config.toml` et indiquez le chemin de vos fichiers de jeu.

## Install (Linux / Radicle)

Install Radicle:

```sh
curl -sSfL https://radicle.dev/install | sh
```

In a new terminal, create your Radicle identity and start its node:

```sh
rad auth
rad node start
```

Then install PengVIn. It builds from source, which takes a while, then opens; from then on it is in your application menu.

```sh
PATH="$HOME/.radicle/bin:$PATH" rad node connect --timeout 4s z6MkoD4tKh4U8QKLQi5c91QMrAPJNVKsXEmfXEWHnZN5YenP@hkm0b4ywrts.sn.mynetname.net:8776 || :
PATH="$HOME/.radicle/bin:$PATH" rad clone --seed z6MkoD4tKh4U8QKLQi5c91QMrAPJNVKsXEmfXEWHnZN5YenP --scope followed --timeout 90s --signed-refs-feature-level parent rad:z2K8fticzSEZb5PF9YDFk2GHY3V3b PengVIn &&
  ./PengVIn/install.sh
```

## DLSSNR-AMD

PengVIn can run DLSSNR-AMD neural rendering on an AMD RDNA 4 GPU with RADV. It processes each real scene after upscaling and before frame generation, leaving the title's separate UI and PengVIn overlays untouched. Both SDR and HDR10 work. For HDR10, PengVIn applies the model's changes to the original 10-bit scene in linear light. The first activation builds the network in the background.

In **Graphics Components → Neural rendering**, choose your own `nvngx_dlssnr.dll` (310.9.16 or 310.8.0) or a ZIP containing it. Enable and tune DLSSNR-AMD under **Graphics → Neural rendering**. Setup builds the native Vulkan adapter, verifies the release files, and extracts the model weights without loading the DLL. It needs a C++ compiler, Vulkan headers and loader development files, and Python 3.

```sh
pengvin setup --dlssnr-model /path/to/nvngx_dlssnr.dll
pengvin run --set display.neural_rendering=true
```

When both models are installed, you can choose `CC_SMALL_FP8` or `CC_SILVER_AARDWOLD` for the next launch. PengVIn selects the available model automatically if only one is installed. See the [DLSSNR-AMD release](https://gitlab.com/mochizuki0323/DLSSNR-AMD/-/releases/v0.1.1-alpha-hotfix) for model and driver details.

## Credits

- 2SHY
- AnitaNothahit
- Arisechikun
- Boobaloo
- Cadyx
- cbd
- cerealfordinner
- Class
- ClosetPie
- Communist Austin Ayers
- d@wgson
- Dazd
- deadkid14
- Dot
- ę
- eryk (larp)
- Exo
- FLOPPY
- Florens
- Freaknd
- Fufunatorious
- goldfishdev
- Hellbound
- HeroOfOlympus
- Hufflez
- igotinfected
- Keldix
- Kroete
- ligmaballs
- lobomfz
- LOCKhart
- luke was here :)
- Noranumi
- owlw
- P@bc
- post
- Raptorbk45
- Rollins
- sandhu-s
- Semog
- SenNerd
- Smimo
- tav5c
- umceko
- v.v
- Valak
- VC12
- volcie
- zocram

## Extra credits

my beautiful wife
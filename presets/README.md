# Presets Hardware NVIDIA Windows — AKAMKD

Profils `config.toml` prêts à l'emploi pour tester **AKAMKD** sur Windows 10/11 avec un GPU NVIDIA GeForce RTX.

## Quel preset choisir ?

| Gamme GPU / VRAM | Résolution & écran | Preset | Upscaler & FG |
| :--- | :--- | :--- | :--- |
| **RTX 8 Go** (3060 Ti, 3070, 4060, 4060 Ti 8 Go) | 1080p 60–144 Hz | `presets/rtx-1080p-8gb.toml` | DLSS Balanced, FG Off |
| **RTX 12 Go** (4070, 4070 Super, 4070 Ti, 5070) | 1440p 144–165 Hz G-Sync | `presets/rtx-1440p-12gb.toml` | DLSS Quality, DLSS FG Lite |
| **RTX 16 Go+** (4070 Ti Super, 4080, 4090, 5080, 5090) | 4K 120–240 Hz G-Sync / OLED | `presets/rtx-4k-oled-16gb-plus.toml` | DLSS Quality, DLSS FG Full |

> Sur **RTX 20 / 30-series**, passez `frame_generation = "off"` dans le preset 1440p (DLSS Frame Generation nécessite RTX 40/50).

## Checklist PC avant le premier lancement

- **CPU & RAM** : 8 cœurs / 16 threads recommandé (Ryzen 7 5700X3D / 7800X3D / 9800X3D ou Intel i5-13600K / i7-14700K+) et **32 Go de RAM** (16 Go minimum) pour le pré-chauffage du cache shaders sans swap.
- **Stockage** : SSD NVMe obligatoire pour le streaming des assets et le cache de shaders.
- **BIOS / Windows** : activer **Resizable BAR** (Above 4G Decoding), **HAGS** (Planification GPU à accélération matérielle, requis pour DLSS Frame Generation), et le **Mode Jeu** Windows.
- **Écran G-Sync / OLED** : activer G-Sync en mode plein écran dans le panneau NVIDIA, laisser **V-Sync activé** dans le panneau NVIDIA + **NVIDIA Reflex** actif dans AKAMKD (`frame_start = "anti_lag"`).

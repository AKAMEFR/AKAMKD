<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/splash.svg">
    <img src="assets/logo-light.svg" alt="AKAMKD" width="248">
  </picture>
</p>

<h1 align="center">AKAMKD</h1>

<p align="center">Windows x64 · NVIDIA RTX · Vulkan</p>

AKAMKD réunit un lanceur Windows, des profils graphiques et des outils de diagnostic. Le dépôt contient le code et les réglages du projet. Les fichiers de jeu ne sont pas inclus.

## Obtenir la version Windows

1. Ouvrez les [compilations GitHub Actions](https://github.com/AKAMEFR/AKAMKD/actions/workflows/build-windows-nvidia.yml) et sélectionnez une exécution réussie de la branche souhaitée.
2. Téléchargez l’archive **AKAMKD-Windows-NVIDIA-x64** dans la section *Artifacts* et décompressez-la dans un dossier dédié.
3. Lancez `AKAMKD.exe`. Pour personnaliser les réglages, consultez [la configuration NVIDIA](config.windows-nvidia.example.toml) et les [préréglages](presets/README.md).

Le fichier de configuration par défaut est `%APPDATA%\AKAMKD\config.toml`. Les données locales, le cache et l’état du lanceur utilisent `%LOCALAPPDATA%\AKAMKD`. Une installation existante peut conserver ses anciens dossiers. Conservez vos réglages avant de changer de version.

## Gestion de la mémoire

Le lanceur ajuste le nombre de tâches de préparation des shaders selon la RAM disponible. Les réserves de mémoire inutilisées et le travail en arrière-plan diminuent lorsque le système manque de mémoire ou que le rendu prend du retard. Ces ajustements conservent les réglages graphiques choisis.

Depuis la v0.3.2, le gestionnaire de transferts Windows libère progressivement les blocs de mémoire hôte inutilisés après les chargements. Il en rend au plus deux par passage, avec un délai de 6 à 45 secondes selon la RAM disponible. Les blocs actifs et le bloc réservé à la carte graphique sont conservés.

Le gestionnaire Vulkan évite de recompter les pages libres lorsque le stock ne peut pas avoir augmenté. Les envois simples d’une texture évitent aussi la construction d’une table de suivi des accès.

Une compilation réussie confirme la création du paquet. Les performances et la compatibilité dépendent du matériel, des pilotes et de la charge réelle.

## Compiler depuis les sources

Le [workflow Windows](.github/workflows/build-windows-nvidia.yml) décrit la compilation sur GitHub. Il utilise Rust nightly, la cible MSVC x64 et glslang. Le paquet Cargo principal s’appelle `akamkd`.

Pour compiler sur une machine Windows équipée de Rust, des outils C++ de Visual Studio et de glslang, utilisez le script fourni.

```powershell
.\build-windows-nvidia.ps1
```

Le binaire produit par Cargo se trouve dans `target\x86_64-pc-windows-msvc\release\akamkd.exe`. GitHub Actions le distribue sous le nom `AKAMKD.exe`.

## Sources et contributions

- [Application](apps/akamkd) et [interface](crates/akamkd-gui)
- [Rendu](crates/akamkd-gpu) et [Vulkan](crates/akamkd-vk)
- [Rendu neuronal sous Linux et RADV](docs/neural-rendering.md)
- [Licence GPL-3.0-or-later](LICENSE) et [origine du code et composants tiers](THIRD-PARTY.md)

## Crédits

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

## Remerciements

my beautiful wife

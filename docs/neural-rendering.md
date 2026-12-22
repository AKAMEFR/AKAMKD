# DLSSNR-AMD

AKAMKD can run DLSSNR-AMD neural rendering on an AMD RDNA 4 GPU with RADV. It processes each real scene after upscaling and before frame generation, leaving the title's separate UI and AKAMKD overlays untouched. Both SDR and HDR10 work. For HDR10, AKAMKD applies the model's changes to the original 10-bit scene in linear light. The first activation builds the network in the background.

In **Graphics Components → Neural rendering**, choose your own `nvngx_dlssnr.dll` (310.9.16 or 310.8.0) or a ZIP containing it. Enable and tune DLSSNR-AMD under **Graphics → Neural rendering**. Setup builds the native Vulkan adapter, verifies the release files, and extracts the model weights without loading the DLL. It needs a C++ compiler, Vulkan headers and loader development files, and Python 3.

```sh
akamkd setup --dlssnr-model /path/to/nvngx_dlssnr.dll
akamkd run --set display.neural_rendering=true
```

When both models are installed, you can choose `CC_SMALL_FP8` or `CC_SILVER_AARDWOLD` for the next launch. AKAMKD selects the available model automatically if only one is installed. See the [DLSSNR-AMD release](https://gitlab.com/mochizuki0323/DLSSNR-AMD/-/releases/v0.1.1-alpha-hotfix) for model and driver details.

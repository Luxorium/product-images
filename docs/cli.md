# Command line and builds

Run `product-images` with no arguments for the desktop, or `product-images --help` for all commands.

```sh
# Check photos without changing anything. One JSON object per input.
product-images audit ./photos

# Use local inference. The first run downloads verified weights.
product-images run --model birefnet-512 --keep-alpha --output ./batch-1 ./photos

# Reuse native cutouts and make smaller thumbnails with a white background.
product-images run --model alpha --canvas 800x800 --fill 90 \
  --background white --format jpeg --quality 94 \
  --upscale never --output ./thumbnails ./batch-1/cutouts

# Save a preset. Specify --preset for audit or run.
product-images preset --canvas 1600x2000 --fit 1450x1800 \
  --vertical end --margin 80 --upscale hold --limit-percent 10 shop.json
```

The CLI defaults to `--model alpha` for existing cutouts. Use `birefnet-512` for the desktop default or `birefnet` for the higher-memory 1024 px model. `--keep-alpha` skips inference for inputs with fully transparent pixels. `--background` accepts `transparent`, `white`, `black` or six-digit RGB hex. `gui --model PATH` opens a model on CPU.

Input: PNG, JPEG, WebP, BMP, TIFF and GIF (first frame). Images are oriented and decoded to 8-bit RGBA. Output: transparent or solid PNG, lossless WebP, or JPEG on a solid color. Input limits are 256 MiB and 64 megapixels; canvas limit is 50 megapixels. Preserve original masters if you need metadata, animations, ICC profiles or higher bit depth.

Output folders must be empty or new. Resume with the original command plus `--resume`. Processing logs failures per image, continues, then returns a nonzero status if any failed. After an interruption, Luxor preserves an incomplete final report fragment separately. Unconfirmed outputs are regenerated and reused only if the bytes match. A changed source, model, transform or completed output requires a new folder. Never edit a completed file in place.

## Check the inference device

```sh
product-images profile --model birefnet-512 --device cpu ./photos/bottle.jpg
```

Use one opaque photo with a clear subject. This command runs one cutout and prints JSON without saving the photo. It reports the requested provider, observed ONNX compute events by provider, summed kernel durations and cutout time. The clock excludes model loading. Bounds are `[left, top, right, bottom]` in oriented source pixels, excluding right and bottom.

The command fails if the runtime reports no compute events for the requested provider. Some macOS runtimes may omit these events even after successful inference. A mixed report means some operations ran elsewhere. A fused node can represent many layers; event counts and durations cannot establish the fraction of work offloaded or the speedup. Confirm performance with vendor tools and representative batches.

## Build from source

Use stable Rust 1.95+ with a native toolchain (Xcode tools on macOS, MSVC Build Tools and Windows SDK on Windows). Linux needs a C compiler, CMake, X11 or Wayland, OpenGL and an XDG file portal.

```sh
cargo build --release --locked
cargo test --locked
cargo run --locked -- gui
cargo build --release --locked --no-default-features
```

For ONNX features, put the platform's ONNX Runtime library alongside the executable or set `ORT_DYLIB_PATH`. See [models](models.md). No Python installation is needed for the app.

To reproduce a native package after a release build, run `python3 scripts/package.py linux-x64` (or `windows-x64`, `macos-arm64`, `macos-x64`). The script verifies the runtime checksum, gathers notices, and tests local normalization and inference. `--gui` also renders several frames. Linux CI uses Xvfb. `cargo test --lib shopify_demo -- --ignored --nocapture` contacts Shopify's demo Storefront API and downloads two public examples.

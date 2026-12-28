# Command line and builds

Run `product-images` with no arguments for the desktop, or `product-images --help` for all commands.

```sh
# Check photos without changing anything. One JSON object per input.
product-images audit ./photos

# Use local inference. The first run downloads verified weights.
product-images run --model birefnet --keep-alpha --output ./batch-1 ./photos

# Reuse native cutouts and make smaller thumbnails with a white background.
product-images run --model alpha --canvas 800x800 --fill 90 \
  --background FFFFFF --format jpeg --quality 94 \
  --upscale never --output ./thumbnails ./batch-1/cutouts

# Save a preset. Specify --preset for audit or run.
product-images preset --canvas 1600x2000 --fit 1450x1800 \
  --vertical end --margin 80 --upscale hold --limit 10 shop.json
```

Input: PNG, JPEG, WebP, BMP, TIFF and GIF (first frame). Images are oriented and decoded to 8-bit RGBA. Output: transparent or solid PNG, lossless WebP, or JPEG on a solid color. Input limits are 256 MiB and 64 megapixels; canvas limit is 50 megapixels. Preserve original masters if you need metadata, animations, ICC profiles or higher bit depth.

Output folders must be empty or new. Resume with the original command plus `--resume`. Processing logs failures per image, continues, then returns a nonzero status if any failed. Never edit a completed file in place. A power loss between saving a file and recording its checksum can leave an unconfirmed output. Inspect it and rerun into a new folder.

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

# Install Luxor Product Images

Download an archive from the [official releases](https://github.com/Luxorium/product-images/releases). Choose the file for your processor. Extract the whole archive to a folder you control. Source-code archives do not contain an executable.

## Windows

Use `windows-x64.zip` on a 64-bit Windows 10 or 11 PC. Open **Luxor Product Images.exe**. For terminal use, run `product-images.exe` from the same folder. The package is unsigned. If a runtime DLL is missing, check that the archive is fully extracted and the [Microsoft Visual C++ x64 runtime](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist) is installed.

## macOS

Use `macos-arm64.zip` on Apple silicon (macOS 14 or later), or `macos-x64.zip` on Intel (macOS 13.4 or later). Move **Luxor Product Images.app** to Applications. The bundle has an ad hoc signature and is not notarized. Check its source and checksum before using Apple's [app-opening guidance](https://support.apple.com/guide/mac-help/open-a-mac-app-from-an-unknown-developer-mh40616/mac). For the CLI, use the executable under `Contents/MacOS/product-images`.

## Linux

Extract `linux-x64.tar.gz` on a recent 64-bit distribution with Wayland or X11 and working OpenGL drivers. Run `./product-images` in the extracted folder. Keep `libonnxruntime.so` and the provider library alongside it. X11 needs the xkbcommon X11 library (`libxkbcommon-x11-0` on Ubuntu). Native file dialogs use the desktop portal; make sure a portal implementation for your desktop is running.

## Verify a download

Compare the SHA-256 with the release's checksum file using `Get-FileHash` in PowerShell, `shasum -a 256` on macOS, or `sha256sum` on Linux.

## Choose photos

Try the six sample products offline. To bring in local photos, drop files or a folder on Catalog. Folders include subfolders. Click a photo and Shift-click another for a range of visible, available files. Filters keep earlier selections. In the batch confirmation, **Deselect hidden photos** limits the batch to visible matches.

The circular arrow beside **Add images** rechecks local files. Replaced and missing files lose their selection. Use **Connect Shopify** to switch to a [store catalog](shopify.md).

## Data and updates

**Help & shortcuts → Show local app data** opens local preferences, model downloads, sample products and the Shopify photo cache. Batch folders contain private file paths, product references, full-resolution cutouts and review decisions. Keep them private. Export approved images to make a separate set for sharing.

To update, extract the new release separately. Keep the old release if you need to resume an old batch. Resume checks the version, input files, model, settings, and previous output hashes. Keep originals, models and cached store photos in place while reviewing or resuming.

# Local models

Open **Local models**. **Check & use** downloads any missing weights, verifies them and opens the model. Test it on a few representative photos before a large batch. **Save settings** defers loading. Model selection is independent of export standards.

- **BiRefNet Lite 512**: desktop default for product cutouts. [183 MiB download](https://huggingface.co/studioludens/birefnet-lite-512). CPU tests used about 2 GiB of memory. The 512 px model input does not limit the export size.
- **BiRefNet Lite 1024**: try it on small details. [214 MiB download](https://huggingface.co/onnx-community/BiRefNet_lite-ONNX). Allow at least 8 GiB of free memory. Large originals can require more.
- **MODNet**: portrait matting. [Hugging Face export](https://huggingface.co/Xenova/modnet) (~25 MiB).
- **Existing transparency**: trim an existing cutout. **Keep background** preserves opaque photos. Neither needs a model.
- **Your model**: choose a local `.onnx`, a `model.json`, a public Hugging Face ONNX file URL, or `hf://owner/repo@revision/onnx/model.onnx`. Use a commit ID for reproducibility. For gated models, download with your own account and choose the file locally.

Luxor checks pinned or Hub-provided SHA-256 values. Cached downloads work offline. A mutable revision uses the first cached copy until you change the reference or remove the cached file. Hub downloads support single-file ONNX models up to 2 GiB. Luxor does not run Python code from model repositories.

## Describe an ONNX model

Native inference expects one float32 RGB input and a float32 mask. Use `model.json` next to the model to specify its interface. For example:

```json
{
  "name": "Foreground",
  "model": "foreground.onnx",
  "transform": {
    "size": [1024, 1024],
    "resize": "stretch",
    "layout": "nchw",
    "mean": [0.485, 0.456, 0.406],
    "std": [0.229, 0.224, 0.225],
    "bgr": false,
    "output_layout": "nchw",
    "channel": 0,
    "activation": "sigmoid",
    "floor": 0,
    "invert": false
  }
}
```

The model field can also be a Hub reference. Optional `sha256` pins the weights. `size` is width, height. `letterbox` pads proportionally in gray. `nhwc` is supported. Input values are `(channel / 255 - mean) / std`. `output` selects a tensor name; default is the first output. Activations: `probability`, `sigmoid`, `softmax`, `byte`, `auto`. Set these explicitly if known. Multi-channel outputs require an explicit activation. Alpha at or below `floor` (0–255) becomes transparent. A standalone ONNX may embed JSON settings in `product_images.transform` metadata.

## Other frameworks

Choose **Local adapter** to run your own trusted executable. Luxor invokes `program input.png mask.png` once per image, without a shell, with a five-minute timeout. Return a grayscale PNG (white foreground) or an RGBA PNG with the same dimensions and orientation. Rust always uses the original colors. Multi-input networks and other tasks require an adapter that produces this mask. The program runs unsandboxed.

## Acceleration

Standard downloads use CPU inference. CUDA, Core ML and Windows Vitis are experimental and need compatible hardware, drivers and models. Set `ORT_DYLIB_PATH` to a trusted absolute library path (ONNX Runtime API 22 or newer). For XDNA 1 use an INT8 CNN and set `LUXOR_VITIS_XCLBIN` to an authorized local X1 binary. Check for CPU fallback with [product-images profile](cli.md#check-the-inference-device) and the vendor profiler.

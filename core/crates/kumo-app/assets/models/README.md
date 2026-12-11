# Selfie segmentation model

`selfie_segmenter_landscape.onnx` finds the person in a camera frame for Kumo's camera
backgrounds (`src/camera_effect.rs`). It is Google's MediaPipe **Selfie Segmenter (landscape)**,
licensed under the Apache License 2.0 (`LICENSE` here; model card:
<https://storage.googleapis.com/mediapipe-assets/Model%20Card%20MediaPipe%20Selfie%20Segmentation.pdf>).

**Modified** for Kumo on 2026-12-09: converted from TFLite to ONNX, and its `HardSwish` and
MediaPipe's custom `Convolution2DTransposeBias` ops replaced with standard ONNX ops
(`patch_onnx.py`). The weights are unchanged.

- Input `input_1`: `1×144×256×3` float, RGB in 0…1 (NHWC).
- Output `segment_back`: `1×144×256×1` float, how likely each pixel is the person (0…1).

## How it was made

1. Download the float16 TFLite model
   <https://storage.googleapis.com/mediapipe-models/image_segmenter/selfie_segmenter_landscape/float16/latest/selfie_segmenter_landscape.tflite>
   (SHA-256 `490e9ea734313e0de10fa0cd9e3c6133e36ea4db2b7a49bde9ef019f72796b8e`).
2. Convert it with tf2onnx (opset 13):

   ```sh
   uv run --no-project --python 3.11 --with "tf2onnx==1.17.0" --with "tensorflow==2.16.*" \
     --with "numpy<2" --with "onnx==1.16.2" -- \
     python -m tf2onnx.convert --tflite selfie_segmenter_landscape.tflite \
       --output landscape.onnx --opset 13
   ```

3. Replace the two ops tf2onnx leaves unconverted:

   ```sh
   uv run --no-project --python 3.11 --with "numpy<2" --with "onnx==1.16.2" -- \
     python patch_onnx.py landscape.onnx selfie_segmenter_landscape.onnx
   ```

   `HardSwish` becomes `x · HardSigmoid(x, 1/6, 0.5)`; `Convolution2DTransposeBias` (2×2 kernel,
   stride 2) becomes `ConvTranspose` with its weights (OHWI → IOHW) and bias.

Result: SHA-256 `df2e42a22071f6c229c64354a4e12177e6746f55f9dd3b35d955a93727e9e2cc`. On two
portraits it matches MediaPipe's own `ImageSegmenter` (mediapipe 0.10, same TFLite model, same
256×144 input) to within 2.5·10⁻⁵ (largest difference of any pixel's likelihood).

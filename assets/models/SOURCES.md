# Models

The entity and terrain networks come from [PylaAI v0.8.23](https://github.com/PylaAI/PylaAI/tree/1e045bbc3ff6c5c21d964cdd6b2720544f81fa02/models). The objective network comes from [AngelFireLA's model repository](https://github.com/AngelFireLA/BrawlStarsBotMaking/tree/41910d29413bf1e2c47e19235c8be2e5f76cb975/models). The original weights are unchanged. The PylaAI license is included in [menus/LICENSE](../menus/LICENSE).

| Local name | Model | ONNX SHA-256 |
| --- | --- | --- |
| entities | mainInGameModel v16 | 29cd9611b97cc9bcaee19f60c70e8f801b99271ca56e890cfd092de4bb94e683 |
| terrain | tileDetector v16 | 3b4abff6df082583d113079bb26c14e9c89802c5726efb3c300a66e696427622 |
| objectives | PylaGamemodeElementsDetectorV1 | d527c6ffe751f1d709df1b0afa74155519c1aa0612abf4926fe400327b76ce47 |

The optimized graphs read weights from the original ONNX files in this folder. On CPU and Core ML, the Rust engine converts the 60 × 104 terrain logits straight to a byte mask. A cell with the same confident winner at all four corners keeps that winner under bilinear interpolation because its log probability is concave.

On Windows, DirectML accepts BGR pixels through the `*_bgr.onnx` graphs. To reduce temporary GPU memory, it upsamples the terrain in three bands. Each pair shares one row of logits. At 8× scale, trimming four pixels on each side of the join preserves the original interpolation. CUDA uses `terrain_dml.onnx`. Both paths return one mask byte per pixel.

The optional FP16 pose models have FP32 outputs. DirectML can load the same weights with packed BGR inputs. CUDA takes FP32 tensors. The terrain and menu OCR models keep their original precision. To regenerate the graphs, run `python tools/prepare_models.py`. The checked-in files were built with ONNX 1.20.1, ONNX Runtime DirectML 1.24.4 and NumPy 2.3.5 on Windows. The app loads them directly.

The CPU regression test uses the training-area screenshot from the [BrawlStarsBotMaking tutorial](https://github.com/AngelFireLA/BrawlStarsBotMaking/blob/41910d29413bf1e2c47e19235c8be2e5f76cb975/README.md). [Original image reference](https://github.com/user-attachments/assets/bd5ce983-a56f-4e36-8e7f-391bff936685). The fixture is kept under `desktop/tests/fixtures/training-controls.png` and is not included in the portable app.

import hashlib
from pathlib import Path
from tempfile import NamedTemporaryFile

import onnx
from onnx import TensorProto, external_data_helper, helper
from onnxruntime.transformers.float16 import convert_float_to_float16
from onnxruntime.transformers.onnx_model import OnnxModel


def cpu_graph(graph):
    resize = graph.node[-5]
    if resize.op_type != "Resize":
        raise ValueError("Missing terrain upsampling stage")
    head = next(i for i, node in enumerate(graph.node) if resize.input[0] in node.output)
    if graph.node[head].op_type != "Conv":
        raise ValueError("Missing terrain classifier")
    weights = next(t for t in graph.initializer if t.name == graph.node[head].input[1])
    classes = weights.dims[0]
    del graph.node[head + 1:]
    graph.node[head].output[0] = "logits"
    del graph.output[:]
    graph.output.append(helper.make_tensor_value_info("logits", TensorProto.FLOAT, [1, classes, 60, 104]))


def mask_constants(graph):
    graph.initializer.extend([
        helper.make_tensor("threshold", TensorProto.FLOAT, [], [0.55]),
        helper.make_tensor("unknown", TensorProto.UINT8, [], [255]),
    ])


def directml_graph(graph):
    shape = [dimension.dim_value for dimension in graph.output[0].type.tensor_type.shape.dim]
    mask_constants(graph)
    graph.node.extend([
        helper.make_node("GreaterOrEqual", ["confidence", "threshold"], ["confident"]),
        helper.make_node("Where", ["confident", "class_ids", "unknown"], ["mask"]),
    ])
    del graph.output[:]
    graph.output.append(helper.make_tensor_value_info("mask", TensorProto.UINT8, shape))


def tiled_terrain(graph):
    cpu_graph(graph)
    mask_constants(graph)
    graph.initializer.extend([
        helper.make_tensor("upscale", TensorProto.FLOAT, [4], [1, 1, 8, 8]),
        helper.make_tensor("logit_axis", TensorProto.INT64, [1], [2]),
        helper.make_tensor("mask_axis", TensorProto.INT64, [1], [1]),
    ])

    def rows(name, source, start, end, axis):
        bounds = [name + "_start", name + "_end"]
        for label, value in zip(bounds, (start, end)):
            graph.initializer.append(helper.make_tensor(label, TensorProto.INT64, [1], [value]))
        graph.node.append(helper.make_node("Slice", [source, *bounds, axis], [name]))
        return name

    bands = []
    for start in range(0, 60, 20):
        band = f"band_{start}"
        end = min(start + 21, 60)
        logits = rows(band + "_logits", "logits", start, end, "logit_axis")
        resized, scores, confidence, indices, classes, certain, mask = (
            f"{band}_{part}" for part in ("resized", "scores", "confidence", "indices", "classes", "certain", "mask")
        )
        graph.node.extend([
            helper.make_node("Resize", [logits, "", "upscale"], [resized], mode="linear",
                             coordinate_transformation_mode="half_pixel"),
            helper.make_node("Softmax", [resized], [scores], axis=1),
            helper.make_node("ReduceMax", [scores], [confidence], axes=[1], keepdims=0),
            helper.make_node("ArgMax", [scores], [indices], axis=1, keepdims=0),
            helper.make_node("Cast", [indices], [classes], to=TensorProto.UINT8),
            helper.make_node("GreaterOrEqual", [confidence, "threshold"], [certain]),
            helper.make_node("Where", [certain, classes, "unknown"], [mask]),
        ])
        height = (end - start) * 8
        bands.append(rows(band, mask, 4 if start else 0, height - 4 if end < 60 else height, "mask_axis"))
    graph.node.append(helper.make_node("Concat", bands, ["mask"], axis=1))
    graph.output[0].CopyFrom(helper.make_tensor_value_info("mask", TensorProto.UINT8, [1, 480, 832]))


def packed_input(graph):
    original = graph.input[0]
    name = original.name
    _, _, height, width = [axis.dim_value for axis in original.type.tensor_type.shape.dim]
    original.CopyFrom(helper.make_tensor_value_info("bgr_pixels", TensorProto.UINT8, [1, height, width, 3]))
    graph.initializer.extend([
        helper.make_tensor("rgb_order", TensorProto.INT64, [3], [2, 1, 0]),
        helper.make_tensor("pixel_scale", TensorProto.FLOAT, [], [1 / 255]),
    ])
    for index, node in enumerate([
        helper.make_node("Transpose", ["bgr_pixels"], ["bgr_planes"], perm=[0, 3, 1, 2]),
        helper.make_node("Gather", ["bgr_planes", "rgb_order"], ["rgb_bytes"], axis=1),
        helper.make_node("Cast", ["rgb_bytes"], ["rgb_float"], to=TensorProto.FLOAT),
        helper.make_node("Mul", ["rgb_float", "pixel_scale"], [name]),
    ]):
        graph.node.insert(index, node)


def save_variant(target, source_name, source, *transforms):
    model = onnx.load_model_from_string(source)
    for tensor in model.graph.initializer:
        data = tensor.raw_data
        if len(data) < 1024:
            continue
        offset = source.index(data)
        external_data_helper.set_external_data(tensor, source_name, offset, len(data))
        tensor.ClearField("raw_data")
    for transform in transforms:
        transform(model.graph)
    model.metadata_props.add(key="alyp.source_sha256", value=hashlib.sha256(source).hexdigest())
    write_graph(target, model.SerializeToString())


def write_graph(target, data):
    with NamedTemporaryFile(dir=target.parent, suffix=".onnx", delete=False) as stream:
        temporary = Path(stream.name)
    try:
        temporary.write_bytes(data)
        onnx.checker.check_model(str(temporary))
        temporary.replace(target)
    finally:
        temporary.unlink(missing_ok=True)


def main():
    folder = Path(__file__).resolve().parents[1] / "assets" / "models"
    for name, digest in {
        "entities": "29cd9611b97cc9bcaee19f60c70e8f801b99271ca56e890cfd092de4bb94e683",
        "objectives": "d527c6ffe751f1d709df1b0afa74155519c1aa0612abf4926fe400327b76ce47",
        "terrain": "3b4abff6df082583d113079bb26c14e9c89802c5726efb3c300a66e696427622",
    }.items():
        filename = f"{name}.onnx"
        source = (folder / filename).read_bytes()
        if hashlib.sha256(source).hexdigest() != digest:
            raise ValueError(f"Unexpected {name} model revision")
        if name == "terrain":
            save_variant(folder / "terrain_cpu.onnx", filename, source, cpu_graph)
            save_variant(folder / "terrain_dml.onnx", filename, source, directml_graph)
            save_variant(folder / "terrain_bgr.onnx", filename, source, tiled_terrain, packed_input)
        else:
            save_variant(folder / f"{name}_bgr.onnx", filename, source, packed_input)
            model = convert_float_to_float16(onnx.load_model_from_string(source), keep_io_types=True)
            OnnxModel(model).topological_sort()
            half = model.SerializeToString()
            target = folder / f"{name}_fp16.onnx"
            write_graph(target, half)
            save_variant(folder / f"{name}_fp16_bgr.onnx", target.name, half, packed_input)


if __name__ == "__main__":
    main()

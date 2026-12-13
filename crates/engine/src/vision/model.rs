use super::{
    pose::{self, Detection, decode},
    terrain::{self, Terrain},
};
use crate::{
    frame::Rect,
    runtime::{Provider, Runtime, Transfer, cpu_count},
    settings::Settings,
};
use anyhow::{Context, Result, bail, ensure};
use ort::{
    memory::{AllocationDevice, Allocator, AllocatorType, MemoryInfo, MemoryType},
    session::{IoBinding, Session, SessionOutputs},
    value::{Tensor, TensorElementType, TensorRef, TensorValueType},
};
use std::path::PathBuf;

pub const POSE: (usize, usize) = (640, 384);
pub const MAP: (usize, usize) = (832, 480);

#[derive(Clone)]
pub struct Options {
    pub runtime: Runtime,
    pub folder: PathBuf,
    pub provider: Provider,
    pub threads: usize,
    pub low_memory: bool,
    pub half: bool,
    pub packed: bool,
    pub graph: bool,
    pub custom: bool,
    #[cfg(windows)]
    pub worker: Option<super::worker::Launch>,
}

impl Options {
    pub fn new(
        folder: PathBuf,
        runtime: &Runtime,
        settings: &Settings,
        provider: Provider,
    ) -> Self {
        Self {
            runtime: runtime.clone(),
            folder,
            provider,
            threads: settings.threads.min(cpu_count()),
            low_memory: settings.low_memory_cpu,
            half: settings.gpu_fp16 && matches!(provider, Provider::DirectML | Provider::Cuda),
            packed: provider == Provider::DirectML,
            graph: provider == Provider::Cuda,
            custom: false,
            #[cfg(windows)]
            worker: None,
        }
    }
}

#[derive(Default)]
pub struct Input {
    pub bytes: Vec<u8>,
    pub view: Rect,
}

impl Input {
    pub fn to_rgb(&self, tensor: &mut Vec<f32>) {
        if tensor.len() < self.bytes.len() {
            tensor.resize(self.bytes.len(), 0.);
        }
        self.write_rgb(tensor);
    }

    fn write_rgb(&self, tensor: &mut [f32]) {
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2") {
            return unsafe { planar_avx2(&self.bytes, tensor) };
        }
        planar(&self.bytes, tensor);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn planar_avx2(bytes: &[u8], tensor: &mut [f32]) {
    planar(bytes, tensor);
}

#[inline(always)]
fn planar(bytes: &[u8], tensor: &mut [f32]) {
    const SCALE: f32 = 1. / 255.;
    let area = bytes.len() / 3;
    let (red, rest) = tensor[..area * 3].split_at_mut(area);
    let (green, blue) = rest.split_at_mut(area);
    for (((r, g), b), pixel) in red
        .iter_mut()
        .zip(green)
        .zip(blue)
        .zip(bytes.as_chunks::<3>().0)
    {
        *r = pixel[2] as f32 * SCALE;
        *g = pixel[1] as f32 * SCALE;
        *b = pixel[0] as f32 * SCALE;
    }
}

pub struct Upload {
    host: Tensor<f32>,
    device: Transfer,
}

impl Upload {
    fn new(runtime: &Runtime, allocator: &Allocator) -> Result<Self> {
        let shape = [1, 3, POSE.1, POSE.0];
        Ok(Self {
            host: Tensor::new(&Allocator::default(), shape)?,
            device: Transfer::new(runtime, Tensor::new(allocator, shape)?),
        })
    }

    fn update(&mut self, input: &Input) -> Result<()> {
        input.write_rgb(self.host.try_extract_tensor_mut::<f32>()?.1);
        self.device.write(&self.host)
    }

    pub fn tensor(&self) -> &Tensor<f32> {
        &self.device.tensor
    }
}

fn cuda_allocator(session: &Session) -> Result<Allocator> {
    let device = MemoryInfo::new(
        AllocationDevice::CUDA,
        0,
        AllocatorType::Device,
        MemoryType::Default,
    )?;
    Ok(Allocator::new(session, device)?)
}

struct Graph {
    binding: IoBinding,
    readback: Transfer,
    bound: bool,
}

impl Graph {
    fn new(session: &Session, runtime: &Runtime, allocator: &Allocator) -> Result<Self> {
        let output = &session.outputs()[0];
        let shape = output
            .dtype()
            .tensor_shape()
            .context("Missing graph output shape")?;
        let device = Tensor::<f32>::new(allocator, shape.clone())?;
        let host = Tensor::new(&Allocator::default(), shape.clone())?;
        let mut binding = session.create_binding()?;
        binding.bind_output(output.name(), device)?;
        Ok(Self {
            binding,
            readback: Transfer::new(runtime, host),
            bound: false,
        })
    }

    fn run(&mut self, session: &mut Session, input: &Tensor<f32>) -> Result<&[f32]> {
        if !self.bound {
            self.binding.bind_input(session.inputs()[0].name(), input)?;
            self.bound = true;
        }
        let values = session.run_binding(&self.binding)?;
        let output = values[0].view().downcast::<TensorValueType<f32>>()?;
        self.readback.write(&output)?;
        Ok(self.readback.tensor.try_extract_tensor::<f32>()?.1)
    }
}

pub struct Model {
    pub size: (usize, usize),
    labels: Vec<&'static str>,
    pub filename: String,
    pub packed: bool,
    graph: Option<Graph>,
    session: Session,
}

fn matches_source(model: &Session, source: &std::path::Path) -> bool {
    use sha2::{Digest, Sha256};
    let Some(expected) = model
        .metadata()
        .ok()
        .and_then(|meta| meta.custom("alyp.source_sha256"))
    else {
        return false;
    };
    let Ok(mut file) = std::fs::File::open(source) else {
        return false;
    };
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash).is_ok() && format!("{:x}", hash.finalize()) == expected
}

fn input_size(model: &Session, packed: bool) -> Option<(usize, usize)> {
    let [input] = model.inputs() else {
        return None;
    };
    let shape = input.dtype().tensor_shape()?;
    let (h, w) = match (packed, input.dtype().tensor_type()?, &**shape) {
        (true, TensorElementType::Uint8, [1, h, w, 3])
        | (false, TensorElementType::Float32, [1, 3, h, w]) => (*h, *w),
        _ => return None,
    };
    ((1..=8192).contains(&w) && (1..=8192).contains(&h) && w * h <= 16_777_216)
        .then_some((w as usize, h as usize))
}

fn valid_output(model: &Session, size: (usize, usize), labels: usize) -> bool {
    let (w, h) = (size.0 as i64, size.1 as i64);
    if labels == 0 {
        return match model.outputs() {
            [output] if output.name() == "mask" => {
                output.dtype().tensor_type() == Some(TensorElementType::Uint8)
                    && output
                        .dtype()
                        .tensor_shape()
                        .is_some_and(|s| **s == [1, h, w])
            }
            [output] if size == MAP && output.name() == "logits" => {
                output.dtype().tensor_type() == Some(TensorElementType::Float32)
                    && output
                        .dtype()
                        .tensor_shape()
                        .is_some_and(|s| terrain::valid_logits(s))
            }
            [_, _] => [
                ("class_ids", TensorElementType::Uint8),
                ("confidence", TensorElementType::Float32),
            ]
            .into_iter()
            .all(|(name, ty)| {
                model.outputs().iter().any(|out| {
                    out.name() == name
                        && out.dtype().tensor_type() == Some(ty)
                        && out.dtype().tensor_shape().is_some_and(|s| **s == [1, h, w])
                })
            }),
            _ => false,
        };
    }
    let channels = (7 + labels) as i64;
    let [out] = model.outputs() else {
        return false;
    };
    out.dtype().tensor_type() == Some(TensorElementType::Float32)
        && out
            .dtype()
            .tensor_shape()
            .is_some_and(|s| matches!(&**s,[1, n, anchors] if *n == channels && *anchors > 0))
}

impl Model {
    pub fn uses_graph(&self) -> bool {
        self.graph.is_some()
    }

    pub fn load(options: &Options, kind: &str) -> Result<Self> {
        let provider = options.provider;
        let terrain = kind == "terrain";
        let labels = match kind {
            "terrain" => Vec::new(),
            _ if options.custom => pose::labels(&options.folder, kind)?,
            "entities" => pose::ENTITIES.to_vec(),
            _ => pose::OBJECTIVES.to_vec(),
        };
        let threads = if provider == Provider::Cpu && !terrain && options.threads >= 2 {
            if kind == "entities" {
                options.threads.div_ceil(2)
            } else {
                options.threads / 2
            }
        } else {
            options.threads
        };
        let half =
            !terrain && options.half && matches!(provider, Provider::DirectML | Provider::Cuda);
        let mut variants = Vec::new();
        if options.packed && provider == Provider::DirectML {
            if half {
                variants.push((format!("{kind}_fp16_bgr.onnx"), true, false));
            }
            variants.push((format!("{kind}_bgr.onnx"), true, false));
        }
        if terrain {
            if matches!(provider, Provider::Cpu | Provider::CoreML) {
                variants.push(("terrain_cpu.onnx".into(), false, false));
            }
            if matches!(provider, Provider::Cuda | Provider::DirectML) {
                variants.push(("terrain_dml.onnx".into(), false, false));
            }
        }
        for suffix in if half { &["_fp16", ""][..] } else { &[""][..] } {
            if !terrain && provider == Provider::Cuda && options.graph {
                variants.push((format!("{kind}{suffix}.onnx"), false, true));
            }
            variants.push((format!("{kind}{suffix}.onnx"), false, false));
        }
        let mut last = None;
        for (filename, packed, graph) in variants {
            let path = options.folder.join(&filename);
            if !path.is_file() {
                continue;
            }
            match options
                .runtime
                .session(&path, provider, threads, options.low_memory, graph)
            {
                Ok(session) => {
                    let default_size = if terrain { MAP } else { POSE };
                    let Some(size) = input_size(&session, packed).filter(|&size| {
                        (options.custom || size == default_size)
                            && valid_output(&session, size, labels.len())
                    }) else {
                        last = Some(anyhow::anyhow!("Unexpected dimensions for {filename}"));
                        continue;
                    };
                    if options.custom
                        && (packed
                            || filename == "terrain_cpu.onnx"
                            || filename == "terrain_dml.onnx")
                        && !matches_source(&session, &options.folder.join(format!("{kind}.onnx")))
                    {
                        last = Some(anyhow::anyhow!("{filename} does not match {kind}.onnx"));
                        continue;
                    }
                    let graph = if graph {
                        match cuda_allocator(&session).and_then(|allocator| {
                            Graph::new(&session, &options.runtime, &allocator)
                        }) {
                            Ok(graph) => Some(graph),
                            Err(error) => {
                                last = Some(error);
                                continue;
                            }
                        }
                    } else {
                        None
                    };
                    return Ok(Self {
                        size,
                        labels,
                        filename,
                        packed,
                        session,
                        graph,
                    });
                }
                Err(error) => last = Some(error),
            }
        }
        Err(last.unwrap_or_else(|| {
            anyhow::anyhow!("The {kind} model is missing. Extract the entire ZIP.")
        }))
    }

    fn forward<'s>(
        session: &'s mut Session,
        (w, h): (usize, usize),
        packed: bool,
        canvas: &Input,
        tensor: &[f32],
    ) -> Result<SessionOutputs<'s>> {
        if packed {
            let input = TensorRef::from_array_view(([1, h, w, 3], canvas.bytes.as_slice()))?;
            Ok(session.run(ort::inputs![input])?)
        } else {
            ensure!(tensor.len() >= 3 * w * h, "Invalid model input");
            let input = TensorRef::from_array_view(([1, 3, h, w], &tensor[..3 * w * h]))?;
            Ok(session.run(ort::inputs![input])?)
        }
    }

    pub fn upload(
        &self,
        runtime: &Runtime,
        input: &Input,
        buffer: &mut Option<Upload>,
    ) -> Result<()> {
        if buffer.is_none() {
            *buffer = Some(Upload::new(runtime, &cuda_allocator(&self.session)?)?);
        }
        buffer.as_mut().unwrap().update(input)
    }

    pub fn pose(
        &mut self,
        input: &Input,
        tensor: &[f32],
        device: Option<&Tensor<f32>>,
        threshold: f32,
    ) -> Result<Vec<Detection>> {
        if let Some(graph) = &mut self.graph {
            let output = graph.run(
                &mut self.session,
                device.context("Missing CUDA graph input")?,
            )?;
            return decode(output, &self.labels, input.view, threshold);
        }
        let output = if let Some(prepared) = device {
            self.session.run(ort::inputs![prepared])?
        } else {
            Self::forward(&mut self.session, self.size, self.packed, input, tensor)?
        };
        decode(
            output[0].try_extract_tensor::<f32>()?.1,
            &self.labels,
            input.view,
            threshold,
        )
    }

    pub fn terrain(
        &mut self,
        input: &Input,
        tensor: &[f32],
        scratch: &mut Vec<u8>,
    ) -> Result<Terrain> {
        let outputs = Self::forward(&mut self.session, self.size, self.packed, input, tensor)?;
        if let Some(mask) = outputs.get("mask") {
            return Terrain::from_mask(mask.try_extract_tensor::<u8>()?.1, input.view, self.size);
        }
        if let Some(logits) = outputs.get("logits") {
            terrain::project(logits.try_extract_tensor::<f32>()?.1, scratch)?;
        } else if let (Some(class), Some(conf)) =
            (outputs.get("class_ids"), outputs.get("confidence"))
        {
            let ids = class.try_extract_tensor::<u8>()?.1;
            let scores = conf.try_extract_tensor::<f32>()?.1;
            scratch.clear();
            scratch.extend(
                ids.iter()
                    .zip(scores)
                    .map(|(&id, &score)| if score >= 0.55 { id } else { 255 }),
            );
        } else {
            bail!("Unexpected terrain outputs");
        }
        Terrain::from_mask(scratch, input.view, self.size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support;

    #[test]
    fn packed_bgr_and_rgb_planes_match_for_every_color() {
        let mut frame = Input::default();
        let mut output = Vec::new();
        let mut expected = vec![0.; 3 * 65536];
        for r in 0..=u8::MAX {
            frame.bytes.clear();
            for g in 0..=u8::MAX {
                for b in 0..=u8::MAX {
                    frame.bytes.extend_from_slice(&[b, g, r]);
                }
            }
            planar(&frame.bytes, &mut expected);
            frame.to_rgb(&mut output);
            assert!(output == expected);
        }
        let small = Input {
            bytes: vec![255, 0, 0, 0, 0, 255],
            view: Rect::default(),
        };
        small.to_rgb(&mut output);
        assert_eq!(&output[..6], [0., 1., 0., 0., 1., 0.]);
    }

    #[test]
    #[ignore = "requires cargo xtask prepare"]
    fn fixed_bindings_follow_input_updates_without_retaining_stale_values() -> Result<()> {
        let runtime = test_support::runtime()?;
        let path = test_support::source().join("assets/models/entities.onnx");
        let mut session = runtime.session(&path, Provider::Cpu, 2, false, false)?;
        let allocator = Allocator::default();
        let mut graph = Graph::new(&session, &runtime, &allocator)?;
        let shape = [1, 3, POSE.1, POSE.0];
        let mut buffer = Upload::new(&runtime, &allocator)?;
        let mut last = Vec::new();
        for value in [0, 255, 35] {
            let canvas = Input {
                bytes: vec![value; 3 * POSE.1 * POSE.0],
                view: Rect::default(),
            };
            let mut frame = Vec::new();
            canvas.to_rgb(&mut frame);
            let input = TensorRef::from_array_view((shape, frame.as_slice()))?;
            buffer.update(&canvas)?;
            let expected = session.run(ort::inputs![input])?[0]
                .try_extract_tensor::<f32>()?
                .1
                .to_vec();
            let found = graph.run(&mut session, buffer.tensor())?;
            assert!(
                expected == found,
                "Preallocated output differs from direct inference"
            );
            assert!(found != last);
            last = expected;
        }
        Ok(())
    }
}

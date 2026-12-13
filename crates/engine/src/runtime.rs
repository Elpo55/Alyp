use crate::paths::Paths;
use anyhow::{Context, Result, bail, ensure};
use ort::{
    environment::Environment,
    ep::{self, ExecutionProvider, ExecutionProviderDispatch},
    logging::LogLevel,
    session::Session,
};
use parking_lot::Mutex;
use std::path::{Path, PathBuf};
mod probe;
mod selection;
mod transfer;
pub use probe::{available, benchmark, has_cuda, installed, select_runtime};
pub(crate) use transfer::Transfer;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Provider {
    Cpu,
    DirectML,
    Cuda,
    CoreML,
    Migraphx,
    Rocm,
}

impl Provider {
    pub const ORDER: [Self; 6] = [
        Self::Cuda,
        Self::DirectML,
        Self::Migraphx,
        Self::Rocm,
        Self::CoreML,
        Self::Cpu,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::DirectML => "dml",
            Self::Cuda => "cuda",
            Self::CoreML => "coreml",
            Self::Migraphx => "migraphx",
            Self::Rocm => "rocm",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Cpu => ep::CPU::NAME,
            Self::DirectML => ep::DirectML::NAME,
            Self::Cuda => ep::CUDA::NAME,
            Self::CoreML => ep::CoreML::NAME,
            Self::Migraphx => ep::MIGraphX::NAME,
            Self::Rocm => ep::ROCm::NAME,
        }
    }
    fn available(self) -> bool {
        match self {
            Self::Cpu => true,
            Self::DirectML => ep::DirectML::is_available().unwrap_or(false),
            Self::Cuda => ep::CUDA::is_available().unwrap_or(false),
            Self::CoreML => ep::CoreML::is_available().unwrap_or(false),
            Self::Migraphx => ep::MIGraphX::is_available().unwrap_or(false),
            Self::Rocm => ep::ROCm::is_available().unwrap_or(false),
        }
    }

    fn dispatch(self, graph: bool, low_memory: bool) -> ExecutionProviderDispatch {
        match self {
            Self::Cpu => ep::CPU::default().with_arena_allocator(!low_memory).build(),
            Self::DirectML => ep::DirectML::default().with_device_id(0).build(),
            Self::Cuda => ep::CUDA::default().with_cuda_graph(graph).build(),
            Self::CoreML => ep::CoreML::default().build(),
            Self::Migraphx => ep::MIGraphX::default().build(),
            Self::Rocm => ep::ROCm::default().build(),
        }
        .error_on_failure()
    }
}

#[cfg(windows)]
fn prepare_libraries(folder: &Path) -> Result<()> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::System::LibraryLoader::{
        LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LoadLibraryExW,
    };
    let path = folder.join("DirectML.dll");
    if path.is_file() {
        let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let module = unsafe {
            LoadLibraryExW(
                wide.as_ptr(),
                null_mut(),
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
            )
        };
        ensure!(
            !module.is_null(),
            "Could not load DirectML.dll. Extract the entire Alyp ZIP."
        );
    }
    Ok(())
}

pub fn library_name() -> &'static str {
    if cfg!(windows) {
        "onnxruntime.dll"
    } else if cfg!(target_os = "macos") {
        "libonnxruntime.dylib"
    } else {
        "libonnxruntime.so"
    }
}

pub fn cpu_count() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}

pub(crate) fn load_pair<T: Send>(
    provider: Provider,
    parallel: bool,
    first: impl FnOnce() -> Result<T>,
    second: impl Fn() -> Result<T> + Sync,
) -> Result<(T, T)> {
    if !parallel || !matches!(provider, Provider::Cpu | Provider::DirectML) {
        return Ok((first()?, second()?));
    }
    std::thread::scope(|scope| {
        let Ok(task) = std::thread::Builder::new()
            .name("model-setup".into())
            .spawn_scoped(scope, &second)
        else {
            return Ok((first()?, second()?));
        };
        let a = first();
        let b = task
            .join()
            .map_err(|_| anyhow::anyhow!("Model setup failed"))?;
        Ok((a?, b?))
    })
}

#[derive(Clone)]
pub struct Runtime {
    env: Environment,
    pub(crate) models: PathBuf,
    library: PathBuf,
    cuda: bool,
    providers: Vec<Provider>,
    cpu_arena: bool,
}

fn register_cpu_arena(env: &Environment) -> ort::Result<()> {
    use ort::AsPointer;
    use ort::memory::{AllocationDevice, AllocatorType, MemoryInfo, MemoryType};
    let memory = MemoryInfo::new(
        AllocationDevice::CPU,
        0,
        AllocatorType::Arena,
        MemoryType::Default,
    )?;
    let api = ort::api();
    let mut config = std::ptr::null_mut();
    let same_as_requested = 1;
    unsafe {
        ort::Error::result_from_status((api.CreateArenaCfg)(
            0,
            same_as_requested,
            -1,
            -1,
            &mut config,
        ))?;
        let status = (api.CreateAndRegisterAllocator)(env.ptr().cast_mut(), memory.ptr(), config);
        (api.ReleaseArenaCfg)(config);
        ort::Error::result_from_status(status)
    }
}

impl Runtime {
    pub fn load(paths: &Paths, cuda: bool) -> Result<Self> {
        static LOADED: Mutex<Option<Runtime>> = Mutex::new(None);
        let models = dunce::canonicalize(paths.runtime())
            .context("Alyp's runtime folder is missing. Extract the entire ZIP.")?;
        let mut active = LOADED.lock();
        if let Some(runtime) = active.as_ref() {
            ensure!(
                runtime.models == models && runtime.cuda == cuda,
                "A different ONNX runtime is already active."
            );
            return Ok(runtime.clone());
        }
        let load = |folder: &Path| -> Result<_> {
            #[cfg(windows)]
            prepare_libraries(folder)?;
            let library = folder.join(library_name());
            let builder = ort::init_from(&library)?;
            Ok((library, builder))
        };
        let root = if cfg!(target_os = "macos") {
            dunce::canonicalize(paths.libraries()).context("Alyp's library folder is missing.")?
        } else {
            models.clone()
        };
        let alternate = root.join("cuda");
        let (library, builder) = if cuda && alternate.is_dir() {
            load(&alternate)?
        } else {
            match load(&root) {
                Err(error) if !cuda && alternate.join(library_name()).is_file() => {
                    load(&alternate).context(error)?
                }
                result => result?,
            }
        };
        let cpu_only = !cuda && library.starts_with(&alternate);
        let env = builder.with_name("Alyp").build()?;
        env.set_log_level(LogLevel::Error);
        let providers = Provider::ORDER
            .into_iter()
            .filter(|p| *p == Provider::Cpu || !cpu_only && p.available())
            .collect();
        let runtime = Self {
            cpu_arena: register_cpu_arena(&env).is_ok(),
            env,
            models,
            library,
            cuda,
            providers,
        };
        *active = Some(runtime.clone());
        Ok(runtime)
    }

    pub fn version(&self) -> Result<String> {
        unsafe {
            let library = libloading::Library::new(&self.library)?;
            let base = library.get::<unsafe extern "system" fn() -> *const ort::sys::OrtApiBase>(
                b"OrtGetApiBase\0",
            )?;
            let api = base().as_ref().context("ONNX Runtime API not found")?;
            let ptr = (api.GetVersionString)();
            ensure!(!ptr.is_null(), "ONNX Runtime version missing");
            Ok(std::ffi::CStr::from_ptr(ptr).to_str()?.to_owned())
        }
    }
    pub fn providers(&self) -> &[Provider] {
        &self.providers
    }
    pub fn candidates(&self, wanted: &str) -> Result<Vec<Provider>> {
        let selected: Vec<_> = self
            .providers
            .iter()
            .copied()
            .filter(|p| wanted == "auto" || wanted == p.id())
            .collect();
        if selected.is_empty() {
            bail!(
                "{} is unavailable. Select Automatic in Settings under Performance.",
                wanted.to_uppercase()
            );
        }
        Ok(selected)
    }

    pub fn session(
        &self,
        path: &Path,
        provider: Provider,
        threads: usize,
        low_memory: bool,
        graph: bool,
    ) -> Result<Session> {
        ensure!(
            self.providers.contains(&provider),
            "{} is unavailable",
            provider.name()
        );
        let dml = provider == Provider::DirectML;
        let memory_pattern = !dml && (provider != Provider::Cpu || low_memory);
        let build = |shared: bool| -> ort::Result<Session> {
            let mut builder = Session::builder(&self.env)?
                .with_execution_providers([provider.dispatch(graph, low_memory)])?
                .with_intra_threads(if dml { 1 } else { threads.max(1) })?
                .with_parallel_execution(false)?
                .with_memory_pattern(memory_pattern)?
                .with_intra_op_spinning(false)?
                .with_inter_op_spinning(false)?
                .with_log_level(LogLevel::Error)?;
            if shared {
                builder = builder
                    .with_env_allocators()?
                    .with_device_allocated_initializers()?;
            }
            builder.commit_from_file(path)
        };
        if provider == Provider::Cpu
            && self.cpu_arena
            && !low_memory
            && let Ok(session) = build(true)
        {
            return Ok(session);
        }
        build(false).with_context(|| {
            format!(
                "Could not load {} with {}",
                path.file_name().unwrap_or_default().to_string_lossy(),
                provider.name()
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires local inference runtime and models"]
    fn runs_the_bundled_onnx_model() -> Result<()> {
        let runtime = crate::test_support::runtime()?;
        assert!(runtime.version()?.starts_with("1."));
        let second = crate::test_support::runtime()?;
        assert_eq!(runtime.version()?, second.version()?);
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/models/entities.onnx");
        let mut model = runtime.session(&file, Provider::Cpu, 2, false, false)?;
        let input = vec![0f32; 3 * 384 * 640];
        let tensor =
            ort::value::TensorRef::from_array_view(([1usize, 3, 384, 640], input.as_slice()))?;
        let outputs = model.run(ort::inputs![tensor])?;
        assert_eq!(outputs[0].try_extract_tensor::<f32>()?.1.len(), 13 * 5040);
        Ok(())
    }
}

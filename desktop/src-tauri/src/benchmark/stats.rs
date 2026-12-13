use serde_json::Value;

#[derive(Default)]
pub struct Memory {
    pub rss: u64,
    pub peak: u64,
    pub private: Option<u64>,
}

impl Memory {
    pub fn add_to(&self, report: &mut Value, first: u64, sampled: u64) {
        let mib = |n: u64| round(n as f64 / 1048576.);
        for (field, bytes) in [
            ("process_peak_working_set_mib", self.peak),
            ("highest_sampled_rss_mib", sampled),
            ("rss_after_model_load_mib", first),
            ("rss_mib", self.rss),
        ] {
            if bytes > 0 {
                report[field] = mib(bytes).into();
            }
        }
        if let Some(size) = self.private {
            report["process_private_bytes_mib"] = mib(size).into();
        }
    }
}

pub fn round(value: f64) -> f64 {
    (value * 100.).round() / 100.
}

pub fn system() -> &'static str {
    match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "Darwin",
        "linux" => "Linux",
        os => os,
    }
}

#[cfg(windows)]
pub fn process_threads() -> Option<u32> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
    };
    let handle = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut count = None;
    unsafe {
        let mut more = Process32FirstW(handle, &mut entry);
        while more != 0 {
            if entry.th32ProcessID == std::process::id() {
                count = Some(entry.cntThreads);
                break;
            }
            more = Process32NextW(handle, &mut entry);
        }
        CloseHandle(handle);
    }
    count
}

#[cfg(windows)]
pub fn cpu_time() -> f64 {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentProcess, GetProcessTimes},
    };
    let mut time = [FILETIME::default(); 4];
    let [start, end, kernel, user] = &mut time;
    let read =
        |t: FILETIME| ((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)) as f64;
    let ok = unsafe { GetProcessTimes(GetCurrentProcess(), start, end, kernel, user) };
    if ok == 0 {
        return 0.;
    }
    (read(*kernel) + read(*user)) / 10000.
}

#[cfg(windows)]
pub fn memory() -> Memory {
    use windows_sys::Win32::System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::GetCurrentProcess,
    };
    let mut info = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = std::mem::size_of_val(&info) as u32;
    let ok = unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut info as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
            size,
        )
    };
    if ok == 0 {
        return Memory::default();
    }
    Memory {
        rss: info.WorkingSetSize as u64,
        peak: info.PeakWorkingSetSize as u64,
        private: Some(info.PrivateUsage as u64),
    }
}

#[cfg(unix)]
fn usage() -> libc::rusage {
    let mut info = unsafe { std::mem::zeroed() };
    unsafe {
        libc::getrusage(libc::RUSAGE_SELF, &mut info);
    }
    info
}

#[cfg(unix)]
pub fn cpu_time() -> f64 {
    let info = usage();
    let ms = |t: libc::timeval| (t.tv_sec as f64) * 1000. + (t.tv_usec as f64) / 1000.;
    ms(info.ru_utime) + ms(info.ru_stime)
}

#[cfg(unix)]
pub fn memory() -> Memory {
    let peak = usage().ru_maxrss as u64 * if cfg!(target_os = "macos") { 1 } else { 1024 };
    Memory {
        peak,
        rss: resident_size(),
        ..Default::default()
    }
}

#[cfg(target_os = "macos")]
fn task_info() -> Option<libc::proc_taskinfo> {
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::uninit();
    let size = std::mem::size_of_val(&info) as i32;
    unsafe {
        if libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        ) == size
        {
            Some(info.assume_init())
        } else {
            None
        }
    }
}

#[cfg(target_os = "macos")]
fn resident_size() -> u64 {
    task_info().map_or(0, |info| info.pti_resident_size)
}

#[cfg(target_os = "macos")]
pub fn process_threads() -> Option<u32> {
    u32::try_from(task_info()?.pti_threadnum).ok()
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn process_threads() -> Option<u32> {
    std::fs::read_to_string("/proc/self/status")
        .ok()?
        .lines()
        .find_map(|s| s.strip_prefix("Threads:"))?
        .trim()
        .parse()
        .ok()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn resident_size() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|text| {
            let line = text.lines().find_map(|s| s.strip_prefix("VmRSS:"))?;
            line.split_whitespace().next()?.parse::<u64>().ok()
        })
        .unwrap_or(0)
        * 1024
}

pub fn percentile(samples: &[f64], p: f64) -> f64 {
    let index = (samples.len() - 1) as f64 * p;
    let lo = samples[index.floor() as usize];
    let hi = samples[index.ceil() as usize];
    round(lo + (hi - lo) * index.fract())
}

#[cfg(test)]
mod tests {
    #[test]
    fn skips_unavailable_memory_measurements() {
        let mut report = serde_json::json!({});
        super::Memory::default().add_to(&mut report, 0, 0);
        assert_eq!(report, serde_json::json!({}));
        super::memory().add_to(&mut report, 0, 0);
        assert!(report["process_peak_working_set_mib"].as_f64().unwrap() > 0.);
        assert!(super::process_threads().is_some_and(|count| count > 0));
    }

    #[test]
    fn percentile_handles_one_or_even_sample_count() {
        assert_eq!(super::percentile(&[1.23], 0.95), 1.23);
        assert_eq!(super::percentile(&[2., 3., 5., 8.], 0.5), 4.);
        assert_eq!(super::percentile(&[1., 2., 3.], 0.95), 2.9);
    }
}

//! Windows counters return null until the first complete interval.
//! PDH's English counter names work on a localized Windows installation.
use serde_json::{json, Value};
use std::ffi::{c_void, CStr};
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ},
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    },
};

#[repr(C)]
struct CounterValue {
    status: u32,
    value: f64,
}
#[link(name = "pdh")]
extern "system" {
    fn PdhOpenQueryW(src: *const u16, context: usize, out: *mut isize) -> u32;
    fn PdhAddEnglishCounterW(
        query: isize,
        path: *const u16,
        context: usize,
        out: *mut isize,
    ) -> u32;
    fn PdhCollectQueryData(query: isize) -> u32;
    fn PdhGetFormattedCounterValue(
        counter: isize,
        format: u32,
        kind: *mut u32,
        out: *mut CounterValue,
    ) -> u32;
    fn PdhCloseQuery(query: isize) -> u32;
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn cpu_name() -> Option<String> {
    let mut buffer = [0u16; 256];
    let mut bytes = 512u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            wide(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0").as_ptr(),
            wide("ProcessorNameString").as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    (rc == 0).then(|| {
        String::from_utf16_lossy(&buffer)
            .trim_matches('\0')
            .trim()
            .to_owned()
    })
}
struct Pdh {
    query: isize,
    counters: [isize; 3],
}
impl Pdh {
    fn new() -> Self {
        let mut query = 0;
        unsafe {
            PdhOpenQueryW(std::ptr::null(), 0, &mut query);
        }
        let counters = [
            r"\Processor(_Total)\% Processor Time",
            r"\Processor Information(_Total)\Processor Frequency",
            r"\PhysicalDisk(_Total)\% Idle Time",
        ]
        .map(|s| {
            let mut handle = 0;
            if query != 0 {
                unsafe {
                    PdhAddEnglishCounterW(query, wide(s).as_ptr(), 0, &mut handle);
                }
            }
            handle
        });
        Self { query, counters }
    }
    fn values(&self) -> [Option<f64>; 3] {
        if self.query == 0 || unsafe { PdhCollectQueryData(self.query) } != 0 {
            return [None; 3];
        }
        self.counters.map(|c| {
            let mut v = CounterValue {
                status: 0,
                value: 0.,
            };
            (c != 0
                && unsafe { PdhGetFormattedCounterValue(c, 0x200, std::ptr::null_mut(), &mut v) }
                    == 0
                && v.status <= 1
                && v.value.is_finite())
            .then_some(v.value)
        })
    }
}
impl Drop for Pdh {
    fn drop(&mut self) {
        if self.query != 0 {
            unsafe {
                PdhCloseQuery(self.query);
            }
        }
    }
}
#[repr(C)]
#[derive(Default)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}
#[repr(C)]
#[derive(Default)]
struct Utilization {
    gpu: u32,
    memory: u32,
}
type Device = *mut c_void;
struct Nv {
    lib: libloading::Library,
    device: usize,
}
impl Nv {
    fn init() -> Option<Self> {
        unsafe {
            let base = std::env::var_os("SystemRoot")?;
            let lib =
                libloading::Library::new(std::path::PathBuf::from(base).join(r"System32\nvml.dll"))
                    .ok()?;
            let init = lib
                .get::<unsafe extern "C" fn() -> i32>(b"nvmlInit_v2\0")
                .ok()?;
            if init() != 0 {
                return None;
            }
            let get = lib
                .get::<unsafe extern "C" fn(u32, *mut Device) -> i32>(
                    b"nvmlDeviceGetHandleByIndex_v2\0",
                )
                .ok()?;
            let mut device = std::ptr::null_mut();
            if get(0, &mut device) != 0 {
                return None;
            }
            Some(Self {
                lib,
                device: device as usize,
            })
        }
    }
    fn memory(&self) -> Option<Memory> {
        unsafe {
            let get = self
                .lib
                .get::<unsafe extern "C" fn(Device, *mut Memory) -> i32>(
                    b"nvmlDeviceGetMemoryInfo\0",
                )
                .ok()?;
            let mut m = Memory::default();
            (get(self.device as Device, &mut m) == 0).then_some(m)
        }
    }
    fn read(&self, data: &mut Value) {
        unsafe {
            let d = self.device as Device;
            if let Some(m) = self.memory() {
                data["vram"] = json!(m.used);
                data["vramTotal"] = json!(m.total);
                data["vramFree"] = json!(m.free);
            }
            let mut name = [0i8; 128];
            if let Ok(f) = self
                .lib
                .get::<unsafe extern "C" fn(Device, *mut i8, u32) -> i32>(b"nvmlDeviceGetName\0")
            {
                if f(d, name.as_mut_ptr(), 128) == 0 {
                    data["gpuName"] = json!(CStr::from_ptr(name.as_ptr()).to_string_lossy());
                }
            }
            let mut u = Utilization::default();
            if let Ok(f) = self
                .lib
                .get::<unsafe extern "C" fn(Device, *mut Utilization) -> i32>(
                    b"nvmlDeviceGetUtilizationRates\0",
                )
            {
                if f(d, &mut u) == 0 {
                    data["gpu"] = json!(u.gpu);
                }
            }
            for (k, s) in [
                ("gpuTemp", "nvmlDeviceGetTemperature"),
                ("gpuMHz", "nvmlDeviceGetClockInfo"),
            ] {
                let mut v = 0;
                if let Ok(f) = self
                    .lib
                    .get::<unsafe extern "C" fn(Device, u32, *mut u32) -> i32>(s.as_bytes())
                {
                    if f(d, 0, &mut v) == 0 {
                        data[k] = json!(v);
                    }
                }
            }
        }
    }
}
static NVIDIA: LazyLock<Option<Nv>> = LazyLock::new(Nv::init);
static PERF: LazyLock<Mutex<Pdh>> = LazyLock::new(|| Mutex::new(Pdh::new()));
static CPU: LazyLock<Option<String>> = LazyLock::new(cpu_name);
pub fn processor_name() -> Option<String> {
    CPU.clone()
}

pub fn accelerator() -> Value {
    let mut data = json!({});
    if let Some(nv) = &*NVIDIA {
        nv.read(&mut data);
    }
    data
}
pub fn working_set(pid: u32) -> Option<u64> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut counters: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        let ok = K32GetProcessMemoryInfo(
            handle,
            &mut counters,
            size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        );
        CloseHandle(handle);
        (ok != 0).then_some(counters.WorkingSetSize as u64)
    }
}
fn processes() -> Option<Vec<Value>> {
    unsafe {
        let mut list = Vec::new();
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return None;
        }
        let mut p: PROCESSENTRY32W = std::mem::zeroed();
        p.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut p);
        while ok != 0 {
            let name = String::from_utf16_lossy(&p.szExeFile)
                .trim_matches('\0')
                .to_owned();
            if matches!(
                name.to_lowercase().as_str(),
                "llama-server.exe"
                    | "llama.exe"
                    | "ollama.exe"
                    | "ollama_llama_server.exe"
                    | "llmster.exe"
                    | "lm studio.exe"
                    | "llama-cli.exe"
                    | "lms.exe"
            ) {
                let ram = working_set(p.th32ProcessID);
                list.push(json!({"name":name,"pid":p.th32ProcessID,"ram":ram}));
            }
            ok = Process32NextW(snap, &mut p);
        }
        CloseHandle(snap);
        Some(list)
    }
}
// Shared memory exposed by Core Temp, when the user has enabled its sensor service.
// Never substitute a board or ACPI zone temperature for the CPU package.
fn cpu_temp() -> Option<f32> {
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenFileMappingW(access: u32, inherit: i32, name: *const u16) -> *mut c_void;
        fn MapViewOfFile(file: *mut c_void, access: u32, hi: u32, lo: u32, len: usize)
            -> *const u8;
        fn UnmapViewOfFile(ptr: *const u8) -> i32;
    }
    unsafe {
        let h = OpenFileMappingW(4, 0, wide("CoreTempMappingObject").as_ptr());
        if h.is_null() {
            return None;
        }
        let raw = MapViewOfFile(h, 4, 0, 0, 2688);
        CloseHandle(h);
        if raw.is_null() {
            return None;
        }
        let u = |at: usize| raw.add(at).cast::<u32>().read_unaligned();
        let cores = u(1536);
        let cpus = u(1540);
        let mut result: Option<f32> = None;
        if cores > 0 && cpus > 0 && cpus <= 128 && cores.saturating_mul(cpus) <= 256 {
            for i in 0..cores * cpus {
                let mut t = f32::from_bits(u(1544 + 4 * i as usize));
                if raw.add(2685).read() != 0 {
                    t = u(1024 + 4 * (i / cores) as usize) as f32 - t
                }
                if raw.add(2684).read() != 0 {
                    t = (t - 32.) / 1.8
                }
                if (1.0..=125.).contains(&t) {
                    result = Some(result.map_or(t, |prev| prev.max(t)))
                }
            }
        }
        UnmapViewOfFile(raw);
        result
    }
}
pub fn sample() -> Value {
    let [cpu, mhz, idle] = PERF.lock().map(|q| q.values()).unwrap_or_default();
    let mut data = json!({"at":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64,
        "cpu":cpu,"cpuName":&*CPU,"cpuMHz":mhz,"cpuTemp":cpu_temp(),"disk":idle.map(|i|(100.-i).clamp(0.,100.)),
        "processes":processes()});
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut m) != 0 {
            data["ram"] = json!(m.ullTotalPhys - m.ullAvailPhys);
            data["ramTotal"] = json!(m.ullTotalPhys);
            data["ramFree"] = json!(m.ullAvailPhys);
        }
    }
    if let Some(nv) = NVIDIA.as_ref() {
        nv.read(&mut data)
    }
    data
}
#[test]
fn read_live_metrics() {
    sample();
    std::thread::sleep(std::time::Duration::from_millis(1150));
    let now = sample();
    println!("Windows: {now}");
    assert!(now["ramTotal"].as_u64().unwrap_or_default() > 0);
    assert!(now["cpu"]
        .as_f64()
        .is_some_and(|v| (0.0..=100.0).contains(&v)));
}

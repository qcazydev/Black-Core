//! Placement is measured in layers. Tensor offsets give a much better estimate
//! for uneven expert blocks than dividing the whole GGUF by the block count.
use super::*;
use crate::monitor;
use windows_sys::Win32::System::{
    SystemInformation::{GetLogicalProcessorInformationEx, RelationProcessorCore},
    Threading::{GetActiveProcessorCount, ALL_PROCESSOR_GROUPS},
};
const GIB: u64 = 1024 * MIB;

#[derive(Default, Clone)]
pub(super) struct Weights {
    blocks: HashMap<u64, u64>,
    output: u64,
    embedding: u64,
    paged_embedding: u64,
}
impl Weights {
    pub(super) fn combine(&mut self, other: Self) -> Option<()> {
        for (i, n) in other.blocks {
            let slot = self.blocks.entry(i).or_default();
            *slot = slot.checked_add(n)?;
        }
        self.output = self.output.checked_add(other.output)?;
        self.embedding = self.embedding.checked_add(other.embedding)?;
        self.paged_embedding = self.paged_embedding.checked_add(other.paged_embedding)?;
        Some(())
    }
}
impl<R: Read + Seek> Header<R> {
    // Degrade to a proportional estimate for nonstandard tensor naming/layouts.
    pub(super) fn tensor_sizes(
        &mut self,
        count: u64,
        size: u64,
        alignment: u64,
    ) -> Result<Weights> {
        if count > 250_000 || !alignment.is_power_of_two() || alignment > 65536 {
            return Err("layout".into());
        }
        let mut offsets = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let name = self.string()?;
            let dims = self.integer(4)?;
            if !(1..=4).contains(&dims) {
                return Err("shape".into());
            }
            let mut shape = [0u8; 36];
            self.0
                .read_exact(&mut shape[..(8 * dims + 4) as usize])
                .map_err(io_error)?;
            let index = name
                .strip_prefix("blk.")
                .and_then(|s| s.split_once('.'))
                .and_then(|(i, _)| i.parse::<u64>().ok())
                .filter(|&i| i < 8192);
            offsets.push((
                self.integer(8)?,
                index,
                name == "output.weight",
                name == "token_embd.weight",
                name == "per_layer_token_embd.weight",
            ));
        }
        let start = self
            .0
            .stream_position()
            .map_err(io_error)?
            .next_multiple_of(alignment);
        let mut end = size.checked_sub(start).ok_or("size")?;
        offsets.sort_unstable_by_key(|t| t.0);
        let mut weights = Weights::default();
        for (offset, block, output, embedding, paged) in offsets.into_iter().rev() {
            let n = end.checked_sub(offset).ok_or("offset")?;
            if let Some(i) = block {
                *weights.blocks.entry(i).or_default() += n;
            }
            if output {
                weights.output += n;
            }
            if embedding {
                weights.embedding += n;
            }
            if paged {
                weights.paged_embedding += n;
            }
            end = offset;
        }
        Ok(weights)
    }
}

fn quantization(n: Option<u64>) -> String {
    match n {
        Some(0) => "F32",
        Some(1) => "F16",
        Some(2) => "Q4_0",
        Some(3) => "Q4_1",
        Some(7) => "Q8_0",
        Some(8) => "Q5_0",
        Some(9) => "Q5_1",
        Some(10) => "Q2_K",
        Some(11) => "Q3_K_S",
        Some(12) => "Q3_K_M",
        Some(13) => "Q3_K_L",
        Some(14) => "Q4_K_S",
        Some(15) => "Q4_K_M",
        Some(16) => "Q5_K_S",
        Some(17) => "Q5_K_M",
        Some(18) => "Q6_K",
        Some(19) => "IQ2_XXS",
        Some(20) => "IQ2_XS",
        Some(21) => "Q2_K_S",
        Some(22) => "IQ3_XS",
        Some(23) => "IQ3_XXS",
        Some(24) => "IQ1_S",
        Some(25) => "IQ4_NL",
        Some(26) => "IQ3_S",
        Some(27) => "IQ3_M",
        Some(28) => "IQ2_S",
        Some(29) => "IQ2_M",
        Some(30) => "IQ4_XS",
        Some(31) => "IQ1_M",
        Some(32) => "BF16",
        Some(id) => return format!("GGUF file_type {id}"),
        None => "Тип не указан",
    }
    .into()
}

fn physical_cores() -> Option<u32> {
    let mut bytes = 0;
    unsafe {
        GetLogicalProcessorInformationEx(RelationProcessorCore, std::ptr::null_mut(), &mut bytes);
        if bytes == 0 || bytes > 16 * MIB as u32 {
            return None;
        }
        let mut data = vec![0u64; (bytes as usize).div_ceil(8)];
        let ptr = data.as_mut_ptr().cast();
        if GetLogicalProcessorInformationEx(RelationProcessorCore, ptr, &mut bytes) == 0 {
            return None;
        }
        let (mut count, mut pos) = (0, 0usize);
        while pos + 8 <= bytes as usize {
            let record = ptr.byte_add(pos);
            let len = std::ptr::addr_of!((*record).Size).read_unaligned() as usize;
            if len < 8 || pos + len > bytes as usize {
                return None;
            }
            count += 1;
            pos += len;
        }
        (count > 0).then_some(count)
    }
}

fn display_name() -> Option<String> {
    use windows_sys::Win32::Graphics::Gdi::{
        EnumDisplayDevicesW, DISPLAY_DEVICEW, DISPLAY_DEVICE_PRIMARY_DEVICE,
    };
    let mut device = DISPLAY_DEVICEW {
        cb: size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    for index in 0..64 {
        if unsafe { EnumDisplayDevicesW(std::ptr::null(), index, &mut device, 0) } == 0 {
            break;
        }
        if device.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE != 0 {
            let end = device
                .DeviceString
                .iter()
                .position(|&ch| ch == 0)
                .unwrap_or(device.DeviceString.len());
            return Some(String::from_utf16_lossy(&device.DeviceString[..end]));
        }
    }
    None
}

fn cuda_driver() -> Option<bool> {
    unsafe {
        let path = PathBuf::from(std::env::var_os("SystemRoot")?).join(r"System32\nvcuda.dll");
        let lib = libloading::Library::new(path).ok()?;
        let init = lib
            .get::<unsafe extern "system" fn(u32) -> i32>(b"cuInit\0")
            .ok()?;
        let count = lib
            .get::<unsafe extern "system" fn(*mut i32) -> i32>(b"cuDeviceGetCount\0")
            .ok()?;
        let version = lib
            .get::<unsafe extern "system" fn(*mut i32) -> i32>(b"cuDriverGetVersion\0")
            .ok()?;
        let (mut n, mut v) = (0, 0);
        Some(init(0) == 0 && count(&mut n) == 0 && n > 0 && version(&mut v) == 0 && v >= 13000)
    }
}
#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Hardware {
    cpu: Option<String>,
    cores: Option<u32>,
    logical: u32,
    gpu: Option<String>,
    cuda: bool,
    total_ram: u64,
    free_ram: u64,
    total_vram: Option<u64>,
    free_vram: Option<u64>,
    held_ram: u64,
    held_vram: u64,
}
pub(super) fn hardware(runtime: &Path) -> Result<Hardware> {
    static DRIVER: LazyLock<bool> = LazyLock::new(|| cuda_driver() == Some(true));
    static CORES: LazyLock<Option<u32>> = LazyLock::new(physical_cores);
    let gpu = monitor::accelerator();
    let mut mem: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    mem.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut mem) } == 0 {
        return Err("Windows не сообщила объём доступной RAM.".into());
    }
    let mut hw = Hardware {
        cpu: monitor::processor_name(),
        cores: *CORES,
        logical: unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) }.max(1),
        gpu: gpu["gpuName"]
            .as_str()
            .map(str::to_owned)
            .or_else(display_name),
        cuda: gpu["vramFree"].is_number()
            && *DRIVER
            && [
                "llama-server.exe",
                "ggml-cuda.dll",
                "cudart64_13.dll",
                "cublas64_13.dll",
                "cublasLt64_13.dll",
            ]
            .iter()
            .all(|n| runtime.join("cuda").join(n).is_file()),
        total_ram: mem.ullTotalPhys,
        free_ram: mem.ullAvailPhys,
        total_vram: gpu["vramTotal"].as_u64(),
        free_vram: gpu["vramFree"].as_u64(),
        ..Default::default()
    };
    let mut engine = lock(&ENGINE);
    engine.check();
    if let Some(s) = engine.server.as_ref().filter(|s| s.load_ms.is_some()) {
        hw.held_ram = monitor::working_set(s.child.id())
            .unwrap_or_default()
            .min(hw.total_ram - hw.free_ram);
        hw.held_vram = lock(&s.log)
            .gpu_buffers
            .min(gpu["vram"].as_u64().unwrap_or_default());
    }
    Ok(hw)
}

// Hybrid GGUFs keep a fixed recurrent state on some layers instead of
// allocating keys and values for every token on every layer. Count from
// the GPU end. If metadata is incomplete retain the dense estimate.
#[derive(Clone)]
pub(super) struct Hybrid {
    recurrent_suffix: Vec<u64>,
    state: u64,
    index: u64,
}
impl Hybrid {
    pub(super) fn from_metadata(
        flags: &[u64],
        value: impl Fn(&str) -> Option<u64>,
    ) -> Option<Self> {
        if !flags.contains(&0) || !flags.contains(&1) {
            return None;
        }
        let inner = value("ssm.inner_size")?;
        let width = value("ssm.state_size")?;
        let groups = value("ssm.group_count")?;
        let rank = value("ssm.time_step_rank")?;
        let conv = value("ssm.conv_kernel")?.checked_sub(1)?;
        let channels = width
            .checked_mul(2)?
            .checked_mul(groups)?
            .checked_add(inner)?;
        let state = width
            .checked_mul(width)?
            .checked_mul(rank)?
            .checked_add(channels.checked_mul(conv)?)?
            .checked_mul(4)?;
        let index = match (
            value("attention.indexer.key_length"),
            value("attention.indexer.head_count"),
        ) {
            (Some(d), Some(n)) => d.checked_mul(n)?.checked_mul(2)?,
            (None, None) => 0,
            _ => return None,
        };
        let mut recurrent_suffix = vec![0];
        let mut count = 0;
        for flag in flags.iter().rev() {
            count += flag;
            recurrent_suffix.push(count);
        }
        Some(Self {
            recurrent_suffix,
            state,
            index,
        })
    }
    fn bytes(&self, n: u64, per_layer: u64, tokens: u64) -> u64 {
        let fixed = self.recurrent_suffix[n as usize];
        let attention = (n - fixed)
            .saturating_mul(per_layer.saturating_add(self.index))
            .saturating_mul(tokens);
        attention.saturating_add(fixed.saturating_mul(self.state))
    }
}
struct Layout {
    // Suffix sums exclude the output tensor until ALL layers are requested.
    weights: Vec<u64>,
    detailed: bool,
    shared: u64,
}
impl Layout {
    fn new(info: &Info) -> Self {
        let blocks = info.layers.unwrap_or_default();
        let detailed = info
            .weights
            .as_ref()
            .filter(|w| blocks > 0 && (0..blocks).all(|i| w.blocks.contains_key(&i)));
        let mut weights = vec![0];
        let mut sum = 0u64;
        for i in (0..blocks).rev() {
            sum = match detailed {
                Some(w) => sum.saturating_add(w.blocks[&i]),
                None => info.size / (blocks + 1) * (blocks - i),
            };
            weights.push(sum);
        }
        let mut shared = 0;
        if let Some(w) = detailed {
            if w.output == 0 {
                shared = w.embedding;
            }
            weights.push(sum.saturating_add(w.output).saturating_add(shared));
        } else {
            weights.push(info.size);
        }
        Self {
            weights,
            detailed: detailed.is_some(),
            shared,
        }
    }
    // mmap keeps lookup-only token tables file-backed. Budget for a hot
    // working set of 75% and always report the full resident size as well.
    // Never discount transformer weights, KV or the compute buffers.
    fn pageable(&self, info: &Info) -> u64 {
        if self.detailed {
            info.weights.as_ref().map_or(0, |w| w.paged_embedding / 4)
        } else {
            0
        }
    }
    fn memory(&self, info: &Info, ctx: u64, layers: u64) -> (u64, u64, u64) {
        let tokens = ctx.next_multiple_of(256);
        let blocks = info.layers.unwrap_or(1);
        let (kv, gpu_kv) = match (&info.hybrid, info.kv_bytes) {
            (Some(cache), Some(bytes)) => {
                let amount = |n| cache.bytes(n, bytes / blocks, tokens);
                (amount(blocks), amount(layers.min(blocks)))
            }
            _ => {
                let kv = info.kv_bytes.unwrap_or(256 * 1024).saturating_mul(tokens);
                (kv, kv / blocks * layers.min(blocks))
            }
        };
        let weights = self.weights[layers as usize].min(info.size);
        let shared = if layers > blocks { self.shared } else { 0 };
        let work = 384 * MIB + (ctx / 1024).min(128) * 4 * MIB;
        let ram = info
            .size
            .saturating_sub(weights)
            .saturating_sub(self.pageable(info))
            .saturating_add(shared)
            .saturating_add(kv - gpu_kv)
            .saturating_add(work);
        let vram = if layers == 0 {
            0
        } else {
            weights
                .saturating_add(gpu_kv)
                .saturating_add(work + 128 * MIB)
        };
        (ram, vram, kv)
    }
}

impl Hardware {
    fn ram_reserve(&self) -> u64 {
        (self.total_ram / 32).clamp(768 * MIB, 4 * GIB)
    }
    fn vram_reserve(&self) -> u64 {
        (self.total_vram.unwrap_or_default() / 16).clamp(512 * MIB, 2 * GIB)
    }
    fn ram_budget(&self) -> u64 {
        (self.free_ram + self.held_ram)
            .min(self.total_ram)
            .saturating_sub(self.ram_reserve())
    }
    fn vram_budget(&self) -> u64 {
        if !self.cuda {
            return 0;
        }
        (self.free_vram.unwrap_or(0) + self.held_vram)
            .min(self.total_vram.unwrap_or(0))
            .saturating_sub(self.vram_reserve())
    }
    fn max_gpu(&self, info: &Info, layout: &Layout, ctx: u64) -> u64 {
        let Some(blocks) = info.layers.filter(|_| self.cuda) else {
            return 0;
        };
        (1..=blocks + 1)
            .rev()
            .find(|&n| {
                (n <= blocks || info.size <= self.vram_budget())
                    && layout.memory(info, ctx, n).1 <= self.vram_budget()
            })
            .unwrap_or(0)
    }
}
fn mode(n: u64, blocks: u64) -> &'static str {
    if n == 0 {
        "cpu"
    } else if n > blocks {
        "gpu"
    } else {
        "mixed"
    }
}

// The confirmation belongs to this single load, never to the saved profile.
// Re-check the context and device constraints after every UI estimate.
pub(super) fn approved(checked: &Value, input: &Value) -> bool {
    checked["blocked"] == false
        || (checked["canOverride"] == true
            && input["confirmedContext"].as_u64() == Some(context(input)))
}

pub(super) fn assess(info: &Info, hw: &Hardware, input: &Value) -> Json {
    let layout = Layout::new(info);
    let ctx = context(input);
    let blocks = info.layers.unwrap_or(0);
    let max_gpu = hw.max_gpu(info, &layout, ctx);
    let count = input["layers"].as_u64();
    let default_mixed = max_gpu.min(blocks).max(1);
    let layers = match input["backend"].as_str().unwrap_or("auto") {
        "cpu" => 0,
        "gpu" => blocks + 1,
        "mixed" => count.unwrap_or(default_mixed),
        // 1.0.5 profiles may specify a layer count for either legacy mode.
        "cuda" | "auto" => count.unwrap_or(max_gpu),
        _ => return Err("Выберите режим CPU, GPU или RAM + VRAM.".into()),
    };
    if blocks == 0 && input["backend"] == "mixed" {
        return Err("GGUF не сообщает число слоёв. Выберите CPU.".into());
    }
    if layers > blocks + 1 || (input["backend"] == "mixed" && !(1..=blocks).contains(&layers)) {
        return Err(format!(
            "Для смешанного режима выберите от 1 до {blocks} слоёв."
        ));
    }
    let (ram, vram, kv) = layout.memory(info, ctx, layers);
    let mut warnings = Vec::new();
    let mut invalid = false;
    let mut risk = false;
    if !input["context"].is_null() && input["context"].as_u64() != Some(ctx) {
        invalid = true;
        warnings.push(format!(
            "Укажите целое число токенов от 1 до {MAX_CONTEXT}."
        ));
    } else if let Some(max) = info.context.filter(|&max| ctx > max) {
        risk = true;
        warnings.push(format!("В GGUF заявлено {max} токенов. Расширение окна сверх этого размера экспериментальное. Качество ответа может снизиться или модель может не запуститься. Файл модели останется без изменений."));
    }
    if input["threads"].is_number()
        && !input["threads"]
            .as_u64()
            .is_some_and(|n| (1..=256).contains(&n))
    {
        invalid = true;
        warnings.push("Выберите от 1 до 256 потоков CPU.".into());
    }
    if layers > 0 && (!hw.cuda || blocks == 0) {
        invalid = true;
        warnings.push(
            if blocks == 0 {
                "GGUF не сообщает число слоёв. Выберите CPU."
            } else {
                "CUDA 13 или данные о свободной VRAM недоступны. Выберите CPU."
            }
            .into(),
        );
    } else if vram > hw.vram_budget() || (layers > blocks && info.size > hw.vram_budget()) {
        risk = true;
        if layers > blocks && info.size > hw.total_vram.unwrap_or_default() {
            invalid = true;
            let gib = |bytes: u64| format!("{:.2}", bytes as f64 / GIB as f64).replace('.', ",");
            warnings.push(format!(
                "Веса GGUF занимают {} ГиБ. На GPU всего {} ГиБ. Модель целиком не поместится.",
                gib(info.size),
                gib(hw.total_vram.unwrap_or_default())
            ));
        } else {
            warnings.push("Не хватает свободной VRAM с учётом кэша и запаса.".into());
        }
        warnings.push(if max_gpu > 0 {
            format!(
                "Выберите смешанный режим (до {} слоёв на GPU) или CPU.",
                max_gpu.min(blocks)
            )
        } else {
            "Уменьшите контекст или выберите CPU.".into()
        });
    }
    let full_ram = ram.saturating_add(layout.pageable(info));
    if ram > hw.ram_budget() || full_ram > hw.total_ram.saturating_sub(hw.ram_reserve()) {
        risk = true;
        warnings.push("Не хватает доступной RAM с учётом системного запаса. Освободите память, уменьшите контекст или выберите более лёгкую квантованную модель.".into());
    }
    if info.kv_bytes.is_none() {
        warnings.push("В GGUF мало данных о KV. Оценка кэша приблизительная.".into());
    }
    let mut result = serde_json::to_value(hw).map_err(|e| e.to_string())?;
    let fields = json!({
        "ram":ram,"fullRam":full_ram,"vram":vram,"kv":kv,"layers":layers,"backend":mode(layers,blocks),
        "totalLayers":info.layers.map(|b|b+1),"contextMax":info.context,"arch":info.arch,
        "quant":quantization(info.file_type),"size":info.size,"detailed":layout.detailed,"hybrid":info.hybrid.is_some(),
        "mixedLayers":default_mixed,"maxGpu":max_gpu,"blocked":invalid || risk, "canOverride":risk && !invalid,
        "ramReserve":hw.ram_reserve(),"vramReserve":hw.vram_reserve(),
        "warning":(!warnings.is_empty()).then(||warnings.join(" "))
    });
    if let (Value::Object(result), Value::Object(fields)) = (&mut result, fields) {
        result.extend(fields);
    }
    Ok(result)
}
pub(super) fn recommend(info: &Info, hw: &Hardware, requested: Option<u64>) -> Json {
    let layout = Layout::new(info);
    let limit = info.context.unwrap_or(MAX_CONTEXT).min(MAX_CONTEXT);
    let target = requested.unwrap_or_else(|| if info.context.is_some() { 8192 } else { 4096 });
    let max_context = target.min(limit);
    // A larger context can require moving GPU layers back to RAM. Recalculate
    // both pools for each candidate, then verify the exact profile at load.
    let fit = |ctx: u64| {
        let n = hw.max_gpu(info, &layout, ctx);
        let (ram, vram, kv) = layout.memory(info, ctx, n);
        let full_ram = ram.saturating_add(layout.pageable(info));
        (ctx > 0
            && ram <= hw.ram_budget()
            && full_ram <= hw.total_ram.saturating_sub(hw.ram_reserve()))
        .then_some((n, ram, vram, kv, full_ram))
    };
    let target_layers = hw.max_gpu(info, &layout, max_context);
    let (target_ram, _, _) = layout.memory(info, max_context, target_layers);
    let budget = hw.ram_budget().min(
        hw.total_ram
            .saturating_sub(hw.ram_reserve())
            .saturating_sub(layout.pageable(info)),
    );
    let shortfall = target_ram.saturating_sub(budget);
    let mut ctx = max_context;
    if fit(ctx).is_none() {
        let (mut lo, mut hi) = (0, max_context.div_ceil(256));
        while hi > lo + 1 {
            let mid = (lo + hi) / 2;
            if fit(mid * 256).is_some() {
                lo = mid
            } else {
                hi = mid
            }
        }
        ctx = lo * 256;
    }
    let Some((n, ram, vram, kv, full_ram)) = fit(ctx) else {
        return Ok(
            json!({"hardware":hw,"requested":target,"modelLimit":limit,"ramShortfall":shortfall,"warning":"Даже при коротком контексте свободной памяти с запасом недостаточно. Закройте лишние приложения или выберите более лёгкую квантованную модель."}),
        );
    };
    let backend = mode(n, info.layers.unwrap_or_default());
    let cores = hw.cores.unwrap_or(hw.logical).min(hw.logical).clamp(1, 256);
    let threads = if cores == hw.logical && cores >= 4 {
        cores - 1
    } else {
        cores
    };
    Ok(
        json!({"profile":{"backend":backend,"layers":n,"context":ctx,"threads":threads},
        "ram":ram,"fullRam":full_ram,"vram":vram,"kv":kv,"reduced":ctx<target,
        "requested":target,"modelLimit":limit,"ramShortfall":shortfall,"hardware":hw}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn model() -> Info {
        Info {
            size: 23_396_782_368,
            layers: Some(41),
            kv_bytes: Some(41 * 2048),
            context: Some(1048576),
            file_type: Some(19),
            ..Default::default()
        }
    }
    fn pc() -> Hardware {
        Hardware {
            total_ram: 32 * GIB,
            free_ram: 26 * GIB,
            total_vram: Some(8 * GIB),
            free_vram: Some(6 * GIB),
            cuda: true,
            cores: Some(8),
            logical: 16,
            ..Default::default()
        }
    }
    #[tokio::test]
    #[ignore = "Requires BLACK_CORE_TEST_GGUF pointing to a real model larger than VRAM"]
    async fn large_gguf() {
        let path = PathBuf::from(std::env::var_os("BLACK_CORE_TEST_GGUF").unwrap());
        let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("../runtime");
        let info = inspect(&path).unwrap();
        let hw = hardware(&runtime).unwrap();
        let gpu = json!({"path":path,"backend":"gpu","context":4096});
        let full = assess(&info, &hw, &gpu).unwrap();
        eprintln!("GPU {full}");
        assert_eq!(full["blocked"], true);
        assert!(load(runtime.clone(), gpu).await.is_err());
        let target = std::env::var("BLACK_CORE_TEST_CONTEXT")
            .ok()
            .map(|t| t.parse::<u64>().unwrap());
        if let Some(target) = target {
            let check = assess(&info, &hw, &json!({"backend":"auto","context":target})).unwrap();
            eprintln!("Check {check}");
        }
        let rec = recommend(&info, &hw, target).unwrap();
        eprintln!("Requested {target:?} {rec}");
        let mixed = assess(&info, &hw, &json!({"backend":"mixed","context":512})).unwrap();
        eprintln!("Mixed {mixed}");
        if std::env::var("BLACK_CORE_TEST_LOAD").as_deref() == Ok("1") {
            let mut profile = rec["profile"].clone();
            assert!(profile.is_object(), "No safe placement for current memory");
            profile["path"] = json!(path);
            struct Cleanup;
            impl Drop for Cleanup {
                fn drop(&mut self) {
                    shutdown();
                }
            }
            let _cleanup = Cleanup;
            let result = load(runtime.clone(), profile).await;
            if let Ok(status) = &result {
                eprintln!(
                    "Real GPU layers {} load ms {} allocated GPU buffers {} bytes",
                    status["layers"], status["loadMs"], status["gpuBuffers"]
                );
                let (url, key, _) = connection().unwrap();
                crate::providers::live_local(url, key, name(&path)).await;
                eprintln!(
                    "Loaded {}",
                    serde_json::to_value(hardware(&runtime).unwrap()).unwrap()
                );
            }
            shutdown();
            assert_eq!(result.unwrap()["state"], "ready");
            assert!(connection().is_err());
        }
    }

    #[test]
    fn manual_context_requires_matching_one_time_confirmation() {
        let mut info = model();
        info.context = Some(8192);
        let hw = pc();
        for n in [8193_u64, 100000, 250001, 1500000, MAX_CONTEXT] {
            let mut input = json!({"backend":"cpu","context":n});
            let checked = assess(&info, &hw, &input).unwrap();
            assert_eq!(context(&input), n);
            assert_eq!(checked["canOverride"], true);
            assert!(!approved(&checked, &input));
            input["confirmedContext"] = (n - 1).into();
            assert!(!approved(&checked, &input));
            input["confirmedContext"] = n.into();
            assert!(approved(&checked, &input));
            input["threads"] = 0.into();
            assert!(!approved(&assess(&info, &hw, &input).unwrap(), &input));
        }
        for n in [0_u64, MAX_CONTEXT + 1] {
            let input = json!({"context":n,"confirmedContext":context(&json!({"context":n}))});
            assert!(!approved(&assess(&info, &hw, &input).unwrap(), &input));
        }
        let mut low = hw;
        low.free_ram = 128 * MIB;
        let mut input = json!({"context":8192,"backend":"cpu"});
        let checked = assess(&info, &low, &input).unwrap();
        assert!(!approved(&checked, &input));
        input["confirmedContext"] = 8192.into();
        assert!(approved(&checked, &input));
        let input = json!({"context":8192,"backend":"gpu","confirmedContext":8192});
        low.cuda = false;
        assert!(!approved(&assess(&info, &low, &input).unwrap(), &input));
    }

    #[test]
    fn requested_context_preserved_or_explicitly_reduced() {
        let mut info = model();
        info.size = 5 * GIB;
        let mut hw = pc();
        let wanted = 100_000;
        let r = recommend(&info, &hw, Some(wanted)).unwrap();
        assert_eq!(r["profile"]["context"], wanted);
        assert_eq!(r["reduced"], false);
        assert_eq!(assess(&info, &hw, &r["profile"]).unwrap()["blocked"], false);
        info.context = Some(65536);
        let r = recommend(&info, &hw, Some(wanted)).unwrap();
        assert_eq!(r["profile"]["context"], 65536);
        assert_eq!(r["reduced"], true);
        hw.cuda = false;
        hw.free_ram = 9 * GIB;
        let r = recommend(&info, &hw, Some(wanted)).unwrap();
        let actual = r["profile"]["context"].as_u64().unwrap();
        assert!(actual > 8192 && actual < 65536);
        assert!(r["ramShortfall"].as_u64().unwrap() > 0);
        hw.free_ram = 512 * MIB;
        let none = recommend(&info, &hw, Some(wanted)).unwrap();
        assert!(none["profile"].is_null());
        assert!(none["ramShortfall"].as_u64().unwrap() > 0);
        hw.free_ram = 9 * GIB;
        assert_eq!(assess(&info, &hw, &r["profile"]).unwrap()["blocked"], false);
        assert_eq!(
            assess(&info, &hw, &json!({"backend":"cpu","context":actual+256})).unwrap()["blocked"],
            true
        );
    }
    #[test]
    fn hybrid_splits_fixed_state_from_token_cache() {
        let h = Hybrid::from_metadata(&[1, 1, 1, 0], |k| match k {
            "ssm.inner_size" => Some(4096),
            "ssm.state_size" => Some(128),
            "ssm.group_count" => Some(16),
            "ssm.time_step_rank" => Some(32),
            "ssm.conv_kernel" => Some(4),
            _ => None,
        })
        .unwrap();
        assert_eq!(h.bytes(1, 2048, 8192), 2048 * 8192);
        let state = h.bytes(4, 2048, 8192) - 2048 * 8192;
        assert!(state > 0);
        assert_eq!(h.bytes(4, 2048, 100000), state + 2048 * 100000);
        assert!(Hybrid::from_metadata(&[0, 1], |_| None).is_none());
    }
    #[test]
    fn memory_profiles() {
        let info = model();
        let mut hw = pc();
        let r = recommend(&info, &hw, None).unwrap();
        assert_eq!(r["profile"]["backend"], "mixed");
        assert_eq!(r["profile"]["threads"], 8);
        assert!(r["profile"]["context"].as_u64().unwrap() <= 8192);
        let full = assess(&info, &hw, &json!({"backend":"gpu"})).unwrap();
        assert_eq!(full["blocked"], true);
        assert!(full["warning"].as_str().unwrap().contains("смешанный"));
        let cpu = assess(&info, &hw, &json!({"backend":"cpu","layers":32})).unwrap();
        assert_eq!(cpu["vram"], 0);
        assert_eq!(cpu["layers"], 0);
        hw.cuda = false;
        assert_eq!(
            recommend(&info, &hw, None).unwrap()["profile"]["backend"],
            "cpu"
        );
        assert!(
            assess(&info, &hw, &json!({"backend":"mixed","layers":1})).unwrap()["blocked"] == true
        );
        hw.total_ram = 12 * GIB;
        hw.free_ram = 9 * GIB;
        assert!(recommend(&info, &hw, None).unwrap()["profile"].is_null());
        hw.cuda = true;
        hw.total_vram = Some(32 * GIB);
        hw.free_vram = Some(29 * GIB);
        assert_eq!(
            recommend(&info, &hw, None).unwrap()["profile"]["backend"],
            "gpu"
        );
        hw.free_vram = Some(3 * GIB);
        assert!(recommend(&info, &hw, None).unwrap()["profile"].is_null());
        hw.held_vram = 25 * GIB;
        assert_eq!(
            recommend(&info, &hw, None).unwrap()["profile"]["backend"],
            "gpu"
        );
    }
    #[test]
    fn reduce_context_and_credit_only_own_memory() {
        let mut hw = pc();
        hw.cuda = false;
        hw.free_ram = 2 * GIB;
        hw.held_ram = 22 * GIB;
        let mut info = model();
        info.kv_bytes = Some(256 * 1024);
        let rec = recommend(&info, &hw, None).unwrap();
        assert_eq!(rec["reduced"], true);
        assert_eq!(
            assess(&info, &hw, &rec["profile"]).unwrap()["blocked"],
            false
        );
        assert_eq!(
            assess(&info, &hw, &json!({"backend":"cpu","context":250000})).unwrap()["blocked"],
            true
        );
        hw.held_ram = 0;
        assert!(recommend(&info, &hw, None).unwrap()["profile"].is_null());
    }
    #[test]
    fn only_lookup_table_is_pageable() {
        let info = Info {
            size: 12 * GIB,
            layers: Some(1),
            kv_bytes: Some(4096),
            weights: Some(Weights {
                blocks: HashMap::from([(0, 3 * GIB)]),
                paged_embedding: 8 * GIB,
                ..Default::default()
            }),
            ..Default::default()
        };
        let hw = Hardware {
            cuda: false,
            free_ram: 12 * GIB,
            ..pc()
        };
        let r = recommend(&info, &hw, None).unwrap();
        assert_eq!(
            r["fullRam"].as_u64().unwrap() - r["ram"].as_u64().unwrap(),
            2 * GIB
        );
        let small = Hardware {
            total_ram: 12 * GIB,
            ..hw
        };
        assert!(recommend(&info, &small, None).unwrap()["profile"].is_null());
    }
    #[test]
    fn partial_layers_exclude_output() {
        let info = Info {
            size: 9 * GIB,
            layers: Some(2),
            weights: Some(Weights {
                blocks: HashMap::from([(0, 2 * GIB), (1, 4 * GIB)]),
                embedding: GIB,
                output: 2 * GIB,
                paged_embedding: 0,
            }),
            ..Default::default()
        };
        assert_eq!(
            Layout::new(&info).weights,
            vec![0, 4 * GIB, 6 * GIB, 8 * GIB]
        );
    }
}

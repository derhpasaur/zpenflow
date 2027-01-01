//! Media routes: how a display is captured and on which GPU.
//!
//! A route is a capture method (desktop duplication or
//! Windows.Graphics.Capture) on a GPU. The engine builds the list of
//! routes that can work for a display from a few facts, tries them in
//! order, and keeps the first one that delivers an encoded frame
//! (`EngineBuilder::start`). Every try is logged on one line.
//!
//! The facts we need:
//! - the adapter DXGI lists the display under, in this process. Desktop
//!   duplication only works on that adapter;
//! - the adapter that really drives the display, from the display
//!   configuration. On a laptop with two GPUs, a process on the dedicated
//!   GPU sees the laptop panel listed under the dedicated GPU, but the
//!   panel is driven by the integrated one. Duplication is then refused in
//!   this process, so desktop duplication in the media worker on the driving
//!   GPU is tried first (preserving DDA's lower latency and DWM touch
//!   indicators), with Windows.Graphics.Capture on the driving GPU and
//!   duplication on the listed adapter kept as fallbacks. Likewise, when
//!   a virtual display (or a display directly driven by another GPU) is
//!   listed under a GPU other than this process's, duplication runs in the
//!   media worker on that adapter first so the GUI can stay on the
//!   integrated GPU and only wake the discrete GPU during a session;
//! - the GPU this process renders on, for the log.
//!
//! A route that fails while streaming (desktop duplication that keeps
//! losing access, as in a Hyper-V VM with a GPU partition), or a cross-GPU
//! route that fails at capture startup (`EngineBuilder::start`), is demoted
//! for that display setup: later sessions try it last. Other routes that
//! failed to start are tried again next time.

use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;

use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter1, IDXGIFactory6, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND,
    DXGI_GPU_PREFERENCE, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, DXGI_GPU_PREFERENCE_MINIMUM_POWER,
};

use crate::error::{EngineError, EngineResult};
use crate::monitors::MonitorInfo;
use crate::worker::GpuPreference;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CaptureMethod {
    /// DXGI desktop duplication: lowest latency, cursor reported apart.
    Dda,
    /// Windows.Graphics.Capture: works across GPUs and in VMs where
    /// duplication doesn't; the cursor is drawn into the frames.
    Wgc,
}

impl fmt::Display for CaptureMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Dda => "desktop duplication",
            Self::Wgc => "Windows.Graphics.Capture",
        })
    }
}

/// A hardware GPU as DXGI reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gpu {
    pub luid: i64,
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    /// Video memory of its own: a few hundred MB at most for an
    /// integrated GPU, gigabytes for a dedicated one.
    pub dedicated_memory: u64,
}

impl Gpu {
    fn id(&self) -> String {
        format!("{:04x}:{:04x}", self.vendor_id, self.device_id)
    }
}

/// Hardware adapter class inferred from DXGI metadata without creating a D3D
/// device (so enumerating GPUs never wakes a sleeping discrete GPU).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuKind {
    Integrated,
    Discrete,
    Unknown,
}

/// Hardware GPU adapter metadata exposed to the GUI for VDD GPU affinity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpuAdapterInfo {
    /// Exact `DXGI_ADAPTER_DESC1::Description` string expected by MttVDD's
    /// `<gpu><friendlyname>` setting.
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub dedicated_vram_bytes: u64,
    pub kind: GpuKind,
}

const MICROSOFT_VENDOR_ID: u32 = 0x1414;
const INTEGRATED_VRAM_MAX_BYTES: u64 = 512 * 1024 * 1024;
const DISCRETE_VRAM_MIN_BYTES: u64 = 2 * 1024 * 1024 * 1024;

fn is_software_adapter(desc: &windows::Win32::Graphics::Dxgi::DXGI_ADAPTER_DESC1) -> bool {
    let sw_flag = DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32;
    (desc.Flags & sw_flag) != 0 || desc.VendorId == MICROSOFT_VENDOR_ID
}

fn first_hardware_luid_for_preference(
    factory: &IDXGIFactory6,
    preference: DXGI_GPU_PREFERENCE,
) -> Option<i64> {
    for i in 0.. {
        let adapter: IDXGIAdapter1 =
            match unsafe { factory.EnumAdapterByGpuPreference(i, preference) } {
                Ok(a) => a,
                Err(_) => break,
            };
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if is_software_adapter(&desc) {
            continue;
        }
        return Some(crate::display_config::luid_to_i64(desc.AdapterLuid));
    }
    None
}

fn classify_gpu_kind(
    luid: i64,
    dedicated_vram_bytes: u64,
    min_power_first: Option<i64>,
    high_perf_first: Option<i64>,
) -> GpuKind {
    // When Windows distinguishes minimum-power vs high-performance adapters,
    // trust that directly (handles APUs with large BIOS UMA carveouts).
    if let (Some(min_luid), Some(high_luid)) = (min_power_first, high_perf_first) {
        if min_luid != high_luid {
            if luid == min_luid {
                return GpuKind::Integrated;
            }
            if luid == high_luid {
                return GpuKind::Discrete;
            }
        }
    }

    // Fallback for single-GPU systems or processes pinned to the dGPU by
    // Windows graphics settings.
    if dedicated_vram_bytes <= INTEGRATED_VRAM_MAX_BYTES {
        GpuKind::Integrated
    } else if dedicated_vram_bytes >= DISCRETE_VRAM_MIN_BYTES {
        GpuKind::Discrete
    } else {
        GpuKind::Unknown
    }
}

/// Enumerate hardware GPU adapters without creating any D3D device.
/// Filters out software adapters (including Microsoft Basic Render Driver)
/// and deduplicates by adapter LUID.
pub fn list_gpu_adapters() -> EngineResult<Vec<GpuAdapterInfo>> {
    let factory = crate::d3d11::create_dxgi_factory()?;
    list_gpu_adapters_with_factory(&factory)
}

pub(crate) fn list_gpu_adapters_with_factory(
    factory: &IDXGIFactory6,
) -> EngineResult<Vec<GpuAdapterInfo>> {
    let min_power_first =
        first_hardware_luid_for_preference(factory, DXGI_GPU_PREFERENCE_MINIMUM_POWER);
    let high_perf_first =
        first_hardware_luid_for_preference(factory, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE);

    let mut seen_luids = Vec::new();
    let mut out = Vec::new();

    for (_, desc) in adapters(factory)? {
        if is_software_adapter(&desc) {
            continue;
        }
        let luid = crate::display_config::luid_to_i64(desc.AdapterLuid);
        if seen_luids.contains(&luid) {
            continue;
        }
        seen_luids.push(luid);

        let n = desc.Description.iter().position(|&c| c == 0).unwrap_or(128);
        let name = String::from_utf16_lossy(&desc.Description[..n]);
        if name.trim().is_empty() {
            continue;
        }
        let dedicated_vram_bytes = desc.DedicatedVideoMemory as u64;
        let kind = classify_gpu_kind(luid, dedicated_vram_bytes, min_power_first, high_perf_first);
        out.push(GpuAdapterInfo {
            name,
            vendor_id: desc.VendorId,
            device_id: desc.DeviceId,
            dedicated_vram_bytes,
            kind,
        });
    }

    Ok(out)
}

/// Hardware (non-software) adapters in DXGI order. The first is the one
/// this process renders on.
pub fn hardware_gpus(factory: &IDXGIFactory6) -> EngineResult<Vec<Gpu>> {
    let mut gpus = Vec::new();
    for (_, desc) in adapters(factory)? {
        // DXGI_ADAPTER_FLAG_SOFTWARE = 2.
        if desc.Flags & 2 != 0 {
            continue;
        }
        let luid = crate::display_config::luid_to_i64(desc.AdapterLuid);
        // A GPU can be listed more than once (e.g. with a GPU partition).
        if gpus.iter().any(|g: &Gpu| g.luid == luid) {
            continue;
        }
        let n = desc.Description.iter().position(|&c| c == 0).unwrap_or(128);
        gpus.push(Gpu {
            luid,
            name: String::from_utf16_lossy(&desc.Description[..n]),
            vendor_id: desc.VendorId,
            device_id: desc.DeviceId,
            dedicated_memory: desc.DedicatedVideoMemory as u64,
        });
    }
    Ok(gpus)
}

/// The adapter with this LUID.
pub fn adapter_by_luid(factory: &IDXGIFactory6, luid: i64) -> EngineResult<IDXGIAdapter1> {
    adapters(factory)?
        .into_iter()
        .find(|(_, d)| crate::display_config::luid_to_i64(d.AdapterLuid) == luid)
        .map(|(a, _)| a)
        .ok_or(EngineError::NoAdapter)
}

fn adapters(
    factory: &IDXGIFactory6,
) -> EngineResult<
    Vec<(
        IDXGIAdapter1,
        windows::Win32::Graphics::Dxgi::DXGI_ADAPTER_DESC1,
    )>,
> {
    let mut out = Vec::new();
    for i in 0.. {
        let adapter = match unsafe { factory.EnumAdapters1(i) } {
            Ok(a) => a,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(e) => return Err(e.into()),
        };
        let desc = unsafe { adapter.GetDesc1()? };
        out.push((adapter, desc));
    }
    Ok(out)
}

/// What the route choice depends on.
#[derive(Clone, Debug)]
pub struct Facts {
    /// The display, e.g. `\\.\DISPLAY1`.
    pub display: String,
    /// The adapter DXGI lists the display under, in this process.
    pub listed: Gpu,
    /// The hardware GPU that drives the display, if the display
    /// configuration names one DXGI knows. `None` for a virtual display,
    /// whose driver has its own adapter.
    pub driving: Option<Gpu>,
    /// The GPU this process renders on.
    pub process: Option<Gpu>,
}

impl Facts {
    pub fn gather(factory: &IDXGIFactory6, monitor: &MonitorInfo) -> Self {
        let gpus = hardware_gpus(factory).unwrap_or_default();
        let listed = gpus
            .iter()
            .find(|g| g.luid == monitor.adapter_luid)
            .cloned()
            .unwrap_or_else(|| Gpu {
                luid: monitor.adapter_luid,
                name: monitor.adapter_name.clone(),
                vendor_id: monitor.adapter_vendor_id,
                device_id: monitor.adapter_device_id,
                dedicated_memory: 0,
            });
        let driving = if crate::display_config::is_indirect_display(&monitor.device_name) {
            None
        } else {
            crate::display_config::driving_adapter_luid(&monitor.device_name)
                .and_then(|luid| gpus.iter().find(|g| g.luid == luid).cloned())
        };
        Self {
            display: monitor.device_name.clone(),
            listed,
            driving,
            process: gpus.first().cloned(),
        }
    }

    /// Identifies the display setup across sessions of this process:
    /// the display, and the GPUs involved. Not the LUIDs, which change
    /// when a driver restarts.
    pub fn setup_key(&self) -> String {
        format!(
            "{} listed={} driving={}",
            self.display,
            self.listed.id(),
            self.driving.as_ref().map_or("-".into(), Gpu::id)
        )
    }

    /// One line for the log.
    pub fn describe(&self) -> String {
        let driving = match &self.driving {
            Some(g) if g.luid == self.listed.luid => "the same GPU".to_string(),
            Some(g) => format!("{} ({:#x})", g.name, g.luid),
            None => "a virtual display".to_string(),
        };
        format!(
            "{}: listed under {} ({:#x}), driven by {}; this process renders on {}",
            self.display,
            self.listed.name,
            self.listed.luid,
            driving,
            self.process.as_ref().map_or("?", |g| g.name.as_str())
        )
    }
}

/// Where capture and encode run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Placement {
    /// In this process.
    InProcess,
    /// In the media worker process, started with this GPU preference
    /// (`crate::worker`).
    Worker(GpuPreference),
}

/// One way to capture: a method on a GPU, here or in the worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub placement: Placement,
    pub method: CaptureMethod,
    pub gpu: Gpu,
}

impl Candidate {
    fn key(&self) -> RouteKey {
        (self.placement, self.method, self.gpu.luid)
    }
}

impl fmt::Display for Candidate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} on {}", self.method, self.gpu.name)?;
        if let Placement::Worker(pref) = self.placement {
            write!(f, " in the media worker ({pref})")?;
        }
        Ok(())
    }
}

/// The routes to try, best first:
/// 1. when no other GPU drives the display and it is on this process's GPU
///    (single-GPU, MUX-wired, or a virtual display on the same GPU): desktop
///    duplication on the listed adapter;
/// 2. when another GPU drives the display (hybrid laptop):
///    a. desktop duplication in the media worker, started on the driving
///    GPU (and, in case Windows placed it elsewhere, with the other
///    preference). Gives native DDA (and DWM touch indicators) on the
///    driving GPU and avoids Windows 10 refusing WGC across GPUs (#47);
///    skipped with `with_worker` false (in the worker itself);
///    b. Windows.Graphics.Capture on the driving GPU (no copy between GPUs),
///    with desktop duplication on the listed adapter as fallback;
/// 3. when the display (virtual or directly wired) is listed on a GPU
///    other than the one this process renders on (e.g. MttVDD or an external
///    monitor on the dGPU while `penflow-gui` stays on the iGPU):
///    a. desktop duplication in the media worker on the listed GPU (so
///    hardware encoder MFTs like NVENC run natively on that GPU and release
///    it as soon as the session stops); skipped with `with_worker` false;
///    b. in-process desktop duplication on the listed adapter as fallback;
/// 4. when the display is on this process's own GPU (single-GPU, laptop
///    panel on iGPU, or VDD on the same GPU): desktop duplication on the
///    listed adapter (or worker-only if `PENFLOW_PLACEMENT=worker` is set);
/// 5. Windows.Graphics.Capture on the listed adapter (DWM copies each
///    frame across GPUs if it doesn't drive the display).
///
/// `forced` keeps only one method (`PENFLOW_CAPTURE`, for testing);
/// `PENFLOW_PLACEMENT=worker` keeps only the worker routes. Routes demoted
/// for this setup go last.
pub fn candidates(
    facts: &Facts,
    forced: Option<CaptureMethod>,
    with_worker: bool,
) -> Vec<Candidate> {
    let here = |method, gpu: &Gpu| Candidate {
        placement: Placement::InProcess,
        method,
        gpu: gpu.clone(),
    };
    let other_driving = facts
        .driving
        .as_ref()
        .filter(|d| d.luid != facts.listed.luid);
    let other_process_gpu = facts
        .process
        .as_ref()
        .is_some_and(|p| p.luid != facts.listed.luid);
    let worker_only = with_worker && worker_forced();
    let push_workers = |list: &mut Vec<Candidate>, target: &Gpu| {
        // Asking Windows which GPU "power saving" means doesn't work from
        // a process that was itself placed on the dedicated GPU: it
        // answers with that GPU. Dedicated video memory tells them apart.
        let process_memory = facts.process.as_ref().map_or(0, |p| p.dedicated_memory);
        let first = if target.dedicated_memory > process_memory {
            GpuPreference::HighPerformance
        } else {
            GpuPreference::PowerSaving
        };
        for pref in [first, first.other()] {
            list.push(Candidate {
                placement: Placement::Worker(pref),
                method: CaptureMethod::Dda,
                gpu: target.clone(),
            });
        }
    };
    let mut list = Vec::new();
    if let Some(d) = other_driving {
        // Hybrid laptop (e.g. Intel UHD driving the panel, process on RTX):
        // run DDA in the media worker on the driving GPU first so we keep
        // native DDA latency and DWM touch indicators, falling back to
        // in-process WGC on the driving GPU and then listed-adapter DDA.
        if with_worker {
            push_workers(&mut list, d);
        }
        list.push(here(CaptureMethod::Wgc, d));
        list.push(here(CaptureMethod::Dda, &facts.listed));
    } else if other_process_gpu {
        // Virtual display or directly-wired monitor listed on a different GPU
        // than this process (e.g. VDD/monitor on the dGPU while the GUI stays
        // on the iGPU so the dGPU can sleep when idle). Run DDA + encode in a
        // short-lived media worker on the listed GPU so hardware encoder MFTs
        // (e.g. NVENC, which fails with 0x8000FFFF from an iGPU process) run
        // natively and release the dGPU as soon as the session stops.
        if with_worker {
            push_workers(&mut list, &facts.listed);
        }
        list.push(here(CaptureMethod::Dda, &facts.listed));
    } else {
        // Single-GPU, MUX-wired output, or VDD on our own GPU: DDA is fastest.
        list.push(here(CaptureMethod::Dda, &facts.listed));
        if worker_only {
            push_workers(&mut list, &facts.listed);
        }
    }
    list.push(here(CaptureMethod::Wgc, &facts.listed));
    if let Some(f) = forced {
        list.retain(|c| c.method == f);
    }
    if worker_only {
        list.retain(|c| c.placement != Placement::InProcess);
    }
    let demoted = DEMOTED
        .lock()
        .ok()
        .and_then(|d| d.as_ref()?.get(&facts.setup_key()).cloned())
        .unwrap_or_default();
    // Stable: the order among demoted (and among kept) routes stays.
    list.sort_by_key(|c| demoted.contains(&c.key()));
    list
}

/// A placement and capture method on a GPU (by LUID).
type RouteKey = (Placement, CaptureMethod, i64);

/// Routes that failed while streaming (or at cross-GPU capture startup),
/// per display setup.
static DEMOTED: Mutex<Option<HashMap<String, Vec<RouteKey>>>> = Mutex::new(None);

/// Try `method` on `gpu_luid` in this process last for this setup from now
/// on.
pub fn demote(setup_key: &str, method: CaptureMethod, gpu_luid: i64) {
    let key = (Placement::InProcess, method, gpu_luid);
    if let Ok(mut d) = DEMOTED.lock() {
        let list = d
            .get_or_insert_with(HashMap::new)
            .entry(setup_key.to_string())
            .or_default();
        if !list.contains(&key) {
            list.push(key);
            eprintln!("[route] {setup_key}: {method} will be tried last from now on");
        }
    }
}

/// `PENFLOW_PLACEMENT=worker`: only routes in the media worker (for
/// testing it on a machine with one GPU).
fn worker_forced() -> bool {
    std::env::var("PENFLOW_PLACEMENT").is_ok_and(|v| v.eq_ignore_ascii_case("worker"))
}

/// `PENFLOW_CAPTURE=dda` or `=wgc` (for testing).
pub fn forced_method() -> Option<CaptureMethod> {
    match std::env::var("PENFLOW_CAPTURE")
        .ok()?
        .to_ascii_lowercase()
        .as_str()
    {
        "wgc" => Some(CaptureMethod::Wgc),
        "dda" | "dxgi" => Some(CaptureMethod::Dda),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "dGPU" has 4 GB of its own memory, anything else 128 MB.
    fn gpu(luid: i64, name: &str) -> Gpu {
        Gpu {
            luid,
            name: name.into(),
            vendor_id: luid as u32,
            device_id: 1,
            dedicated_memory: if name == "dGPU" { 4 << 30 } else { 128 << 20 },
        }
    }

    fn facts(display: &str, listed: Gpu, driving: Option<Gpu>) -> Facts {
        Facts {
            display: display.into(),
            process: Some(listed.clone()),
            listed,
            driving,
        }
    }

    fn facts_on_process(display: &str, process: Gpu, listed: Gpu, driving: Option<Gpu>) -> Facts {
        Facts {
            display: display.into(),
            process: Some(process),
            listed,
            driving,
        }
    }

    fn methods(list: &[Candidate]) -> Vec<(CaptureMethod, i64)> {
        list.iter()
            .filter(|c| c.placement == Placement::InProcess)
            .map(|c| (c.method, c.gpu.luid))
            .collect()
    }

    fn workers(list: &[Candidate]) -> Vec<GpuPreference> {
        list.iter()
            .filter_map(|c| match c.placement {
                Placement::Worker(p) => Some(p),
                Placement::InProcess => None,
            })
            .collect()
    }

    #[test]
    fn classify_gpu_kind_prefers_distinct_dxgi_preferences_over_vram() {
        // E.g. Ryzen APU with 2 GiB BIOS UMA carveout + 8 GiB dGPU.
        assert_eq!(
            classify_gpu_kind(1, 2 << 30, Some(1), Some(2)),
            GpuKind::Integrated
        );
        assert_eq!(
            classify_gpu_kind(2, 8 << 30, Some(1), Some(2)),
            GpuKind::Discrete
        );
    }

    #[test]
    fn classify_gpu_kind_falls_back_to_vram_when_preferences_match() {
        // Optimus pinned process or single-GPU host: both preferences point to LUID 2.
        assert_eq!(
            classify_gpu_kind(1, 128 << 20, Some(2), Some(2)),
            GpuKind::Integrated
        );
        assert_eq!(
            classify_gpu_kind(2, 8 << 30, Some(2), Some(2)),
            GpuKind::Discrete
        );
        assert_eq!(
            classify_gpu_kind(3, 1 << 30, Some(2), Some(2)),
            GpuKind::Unknown
        );
    }

    #[test]
    fn a_display_on_the_process_gpu_tries_duplication_first() {
        let f = facts("\\\\.\\DISPLAY_A", gpu(1, "dGPU"), Some(gpu(1, "dGPU")));
        assert_eq!(
            methods(&candidates(&f, None, true)),
            [(CaptureMethod::Dda, 1), (CaptureMethod::Wgc, 1)]
        );
    }

    #[test]
    fn a_panel_driven_by_the_other_gpu_falls_back_to_wgc_there_first() {
        // #47: the panel is listed under the dGPU but driven by the iGPU.
        let f = facts("\\\\.\\DISPLAY_B", gpu(1, "dGPU"), Some(gpu(2, "iGPU")));
        assert_eq!(
            methods(&candidates(&f, None, true)),
            [
                (CaptureMethod::Wgc, 2),
                (CaptureMethod::Dda, 1),
                (CaptureMethod::Wgc, 1)
            ]
        );
    }

    #[test]
    fn a_panel_driven_by_the_other_gpu_tries_worker_dda_before_wgc() {
        let f = facts("\\\\.\\DISPLAY_F", gpu(1, "dGPU"), Some(gpu(2, "iGPU")));
        let list = candidates(&f, None, true);
        let order: Vec<_> = list.iter().map(|c| (c.placement, c.method)).collect();
        assert_eq!(
            order,
            [
                (
                    Placement::Worker(GpuPreference::PowerSaving),
                    CaptureMethod::Dda
                ),
                (
                    Placement::Worker(GpuPreference::HighPerformance),
                    CaptureMethod::Dda
                ),
                (Placement::InProcess, CaptureMethod::Wgc),
                (Placement::InProcess, CaptureMethod::Dda),
                (Placement::InProcess, CaptureMethod::Wgc),
            ]
        );
        assert!(list[0..2].iter().all(|c| c.gpu.luid == 2));
        assert_eq!(list[2].gpu.luid, 2);
        assert_eq!(list[3].gpu.luid, 1);
        assert_eq!(list[4].gpu.luid, 1);
        // The other way round (a process on the iGPU, a display driven by
        // the dGPU), the worker asks for high performance first.
        let g = facts("DISPLAY_H", gpu(2, "iGPU"), Some(gpu(1, "dGPU")));
        assert_eq!(
            workers(&candidates(&g, None, true)),
            [GpuPreference::HighPerformance, GpuPreference::PowerSaving]
        );
        // Not in the worker itself, nor where one GPU does everything.
        assert!(workers(&candidates(&f, None, false)).is_empty());
        let single = facts("\\\\.\\DISPLAY_G", gpu(1, "GPU"), Some(gpu(1, "GPU")));
        assert!(workers(&candidates(&single, None, true)).is_empty());
    }

    #[test]
    fn forcing_a_method_keeps_only_it() {
        let f = facts("\\\\.\\DISPLAY_C", gpu(1, "dGPU"), Some(gpu(2, "iGPU")));
        assert_eq!(
            methods(&candidates(&f, Some(CaptureMethod::Wgc), true)),
            [(CaptureMethod::Wgc, 2), (CaptureMethod::Wgc, 1)]
        );
    }

    #[test]
    fn demotion_applies_to_its_own_setup_only() {
        let vm = facts("\\\\.\\DISPLAY_D", gpu(1, "GPU-P"), Some(gpu(1, "GPU-P")));
        let other = facts("\\\\.\\DISPLAY_E", gpu(1, "GPU-P"), Some(gpu(1, "GPU-P")));
        demote(&vm.setup_key(), CaptureMethod::Dda, 1);
        assert_eq!(
            methods(&candidates(&vm, None, true)),
            [(CaptureMethod::Wgc, 1), (CaptureMethod::Dda, 1)]
        );
        // E.g. the virtual display after duplicate mode demoted the panel.
        assert_eq!(
            methods(&candidates(&other, None, true)),
            [(CaptureMethod::Dda, 1), (CaptureMethod::Wgc, 1)]
        );
    }

    #[test]
    fn virtual_display_with_no_driving_gpu_tries_duplication_first() {
        let vdd = facts("\\\\.\\DISPLAY_I", gpu(1, "dGPU"), None);
        let list = candidates(&vdd, None, true);
        assert_eq!(
            methods(&list),
            [(CaptureMethod::Dda, 1), (CaptureMethod::Wgc, 1)]
        );
        assert!(workers(&list).is_empty());
    }

    #[test]
    fn virtual_display_on_dgpu_from_igpu_process_prefers_high_perf_worker() {
        let vdd = facts_on_process("\\\\.\\DISPLAY_K", gpu(2, "iGPU"), gpu(1, "dGPU"), None);
        let list = candidates(&vdd, None, true);
        let summary: Vec<_> = list
            .iter()
            .map(|c| (c.placement, c.method, c.gpu.luid))
            .collect();
        assert_eq!(
            summary,
            [
                (
                    Placement::Worker(GpuPreference::HighPerformance),
                    CaptureMethod::Dda,
                    1
                ),
                (
                    Placement::Worker(GpuPreference::PowerSaving),
                    CaptureMethod::Dda,
                    1
                ),
                (Placement::InProcess, CaptureMethod::Dda, 1),
                (Placement::InProcess, CaptureMethod::Wgc, 1),
            ]
        );
        // Inside the worker itself, never spawn nested workers.
        let in_worker = candidates(&vdd, None, false);
        assert!(workers(&in_worker).is_empty());
        assert_eq!(
            methods(&in_worker),
            [(CaptureMethod::Dda, 1), (CaptureMethod::Wgc, 1)]
        );
    }

    #[test]
    fn virtual_display_on_igpu_from_dgpu_process_prefers_power_saving_worker() {
        let vdd = facts_on_process("\\\\.\\DISPLAY_L", gpu(1, "dGPU"), gpu(2, "iGPU"), None);
        let list = candidates(&vdd, None, true);
        assert_eq!(
            workers(&list),
            [GpuPreference::PowerSaving, GpuPreference::HighPerformance]
        );
        assert!(list.iter().all(|c| c.gpu.luid == 2));
        assert_eq!(
            methods(&list),
            [(CaptureMethod::Dda, 2), (CaptureMethod::Wgc, 2)]
        );
    }

    #[test]
    fn direct_dgpu_monitor_from_igpu_process_prefers_high_perf_worker() {
        let ext = facts_on_process(
            "\\\\.\\DISPLAY_M",
            gpu(2, "iGPU"),
            gpu(1, "dGPU"),
            Some(gpu(1, "dGPU")),
        );
        let list = candidates(&ext, None, true);
        assert_eq!(
            workers(&list),
            [GpuPreference::HighPerformance, GpuPreference::PowerSaving]
        );
        assert_eq!(
            methods(&list),
            [(CaptureMethod::Dda, 1), (CaptureMethod::Wgc, 1)]
        );
    }

    #[test]
    fn virtual_display_on_same_igpu_as_process_runs_in_process() {
        let vdd = facts_on_process("\\\\.\\DISPLAY_N", gpu(2, "iGPU"), gpu(2, "iGPU"), None);
        let list = candidates(&vdd, None, true);
        assert!(workers(&list).is_empty());
        assert_eq!(
            methods(&list),
            [(CaptureMethod::Dda, 2), (CaptureMethod::Wgc, 2)]
        );
    }

    #[test]
    fn demoting_cross_gpu_wgc_moves_only_driving_gpu_last() {
        let f = facts("\\\\.\\DISPLAY_J", gpu(1, "dGPU"), Some(gpu(2, "iGPU")));
        demote(&f.setup_key(), CaptureMethod::Wgc, 2);
        let list = candidates(&f, None, true);
        let summary: Vec<_> = list
            .iter()
            .map(|c| (c.placement, c.method, c.gpu.luid))
            .collect();
        assert_eq!(
            summary,
            [
                (
                    Placement::Worker(GpuPreference::PowerSaving),
                    CaptureMethod::Dda,
                    2
                ),
                (
                    Placement::Worker(GpuPreference::HighPerformance),
                    CaptureMethod::Dda,
                    2
                ),
                (Placement::InProcess, CaptureMethod::Dda, 1),
                (Placement::InProcess, CaptureMethod::Wgc, 1),
                (Placement::InProcess, CaptureMethod::Wgc, 2),
            ]
        );
    }

    #[test]
    fn this_machine_has_facts_for_every_attached_display() {
        let factory = crate::d3d11::create_dxgi_factory().expect("factory");
        for m in crate::monitors::enumerate(&factory).expect("enumerate") {
            if m.attached_to_desktop && !m.adapter_is_software {
                let f = Facts::gather(&factory, &m);
                assert!(!candidates(&f, None, true).is_empty());
                eprintln!("{}", f.describe());
            }
        }
    }
}

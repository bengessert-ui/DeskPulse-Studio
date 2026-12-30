use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysinfo::{
    CpuRefreshKind, Disks, MemoryRefreshKind, Networks, Pid, ProcessRefreshKind,
    ProcessesToUpdate, RefreshKind, Signal, System,
};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

const BYTES_PER_GB: f64 = 1024.0 * 1024.0 * 1024.0;
const BYTES_PER_MB: f64 = 1024.0 * 1024.0;

const PROTECTED_PROCESS_NAMES: &[&str] = &[
    "system",
    "idle",
    "system idle process",
    "registry",
    "smss",
    "csrss",
    "wininit",
    "services",
    "lsass",
    "winlogon",
    "dwm",
    "svchost",
    "memory compression",
    "fontdrvhost",
];

struct NetSample {
    ts: Instant,
    rx: u64,
    tx: u64,
    down_bps: u64,
    up_bps: u64,
}

struct GpuCache {
    ts: Instant,
    data: Option<Value>,
    binary_missing: bool,
}

struct TelemetryCache {
    last_cpu_refresh: Instant,
    last_disk_refresh: Instant,
    last_proc_refresh: Instant,
    net_sample: Option<NetSample>,
    gpu_cache: Option<GpuCache>,
    last_net_ping: Option<(Instant, Value)>,
    ping_loss_window: VecDeque<bool>,
    ping_ms_window: VecDeque<u64>,
}

/// High-performance native Rust telemetry engine (< 1ms CPU/RAM/Disk/Net/Tasks updates,
/// zero PowerShell spawns).
pub struct TelemetryEngine {
    system: Mutex<System>,
    networks: Mutex<Networks>,
    disks: Mutex<Disks>,
    cache: Arc<Mutex<TelemetryCache>>,
    gpu_refreshing: Arc<AtomicBool>,
}

impl Default for TelemetryEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl TelemetryEngine {
    pub fn new() -> Self {
        let mut system = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::everything())
                .with_memory(MemoryRefreshKind::everything()),
        );
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );

        let networks = Networks::new_with_refreshed_list();
        let disks = Disks::new_with_refreshed_list();

        let (rx, tx, _nic_name) = sample_network_totals(&networks);
        let now = Instant::now();

        let cache = Arc::new(Mutex::new(TelemetryCache {
            last_cpu_refresh: now,
            last_disk_refresh: now,
            last_proc_refresh: now,
            net_sample: Some(NetSample {
                ts: now,
                rx,
                tx,
                down_bps: 0,
                up_bps: 0,
            }),
            gpu_cache: None,
            last_net_ping: None,
            ping_loss_window: VecDeque::with_capacity(20),
            ping_ms_window: VecDeque::with_capacity(10),
        }));
        let gpu_refreshing = Arc::new(AtomicBool::new(false));

        // Pre-warm GPU stats asynchronously so the very first /api/telemetry call has GPU data ready
        spawn_gpu_refresh(Arc::clone(&cache), Arc::clone(&gpu_refreshing));

        Self {
            system: Mutex::new(system),
            networks: Mutex::new(networks),
            disks: Mutex::new(disks),
            cache,
            gpu_refreshing,
        }
    }

    /// Fast (< 1ms) CPU, RAM, Uptime, User, and System Drive snapshot matching `src/system-utils.js`.
    pub fn get_system_stats(&self) -> Value {
        let now = Instant::now();
        let should_refresh_cpu = {
            let mut cache = self.cache.lock();
            if now.duration_since(cache.last_cpu_refresh) >= Duration::from_millis(250) {
                cache.last_cpu_refresh = now;
                true
            } else {
                false
            }
        };

        let (cpu_percent, cpu_cores, total_mem, used_mem, free_mem) = {
            let mut sys = self.system.lock();
            if should_refresh_cpu {
                sys.refresh_cpu_usage();
            }
            sys.refresh_memory();
            let pct = sys.global_cpu_usage().round().clamp(0.0, 100.0) as u32;
            let cores = sys.cpus().len().max(1);
            let total = sys.total_memory();
            let used = sys.used_memory().min(total);
            let free = total.saturating_sub(used);
            (pct, cores, total, used, free)
        };

        let mem_percent = if total_mem > 0 {
            ((used_mem as f64 / total_mem as f64) * 100.0)
                .round()
                .clamp(0.0, 100.0) as u32
        } else {
            0
        };

        let used_gb_f = round1(used_mem as f64 / BYTES_PER_GB);
        let free_gb_f = round1(free_mem as f64 / BYTES_PER_GB);
        let total_gb_f = round1(total_mem as f64 / BYTES_PER_GB);

        let disk = self.system_drive_snapshot();
        let uptime = format_uptime(System::uptime());
        let username = std::env::var("USERNAME")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Windows".to_string());

        json!({
            "cpuPercent": cpu_percent,
            "cpuCores": cpu_cores,
            "memPercent": mem_percent,
            "usedMemGb": format!("{:.1}", used_gb_f),
            "freeMemGb": format!("{:.1}", free_gb_f),
            "totalMemGb": format!("{:.1}", total_gb_f),
            "memory": {
                "usedGb": used_gb_f,
                "freeGb": free_gb_f,
                "totalGb": total_gb_f,
                "percent": mem_percent
            },
            "uptime": uptime,
            "username": username,
            "disk": disk
        })
    }

    /// Extended telemetry with CPU model/GHz, NVIDIA GPU metrics (cached 900ms), live network
    /// throughput, and process count.
    pub fn get_pro_telemetry(&self) -> Value {
        let mut base = self.get_system_stats();

        let (cpu_model, cpu_speed_ghz, proc_count) = {
            let now = Instant::now();
            let refresh_procs = {
                let mut cache = self.cache.lock();
                if now.duration_since(cache.last_proc_refresh) >= Duration::from_millis(900) {
                    cache.last_proc_refresh = now;
                    true
                } else {
                    false
                }
            };

            let mut sys = self.system.lock();
            if refresh_procs {
                sys.refresh_processes_specifics(
                    ProcessesToUpdate::All,
                    true,
                    ProcessRefreshKind::nothing(),
                );
            }
            let cpus = sys.cpus();
            let raw_model = cpus
                .first()
                .map(|c| c.brand().to_string())
                .unwrap_or_else(|| "CPU".to_string());
            let model = clean_cpu_model(&raw_model);

            // Average or primary frequency in MHz -> GHz
            let freq_mhz = cpus.first().map(|c| c.frequency()).unwrap_or(0);
            let ghz = if freq_mhz > 0 {
                format!("{:.2}", freq_mhz as f64 / 1000.0)
            } else {
                "--".to_string()
            };
            let count = sys.processes().len();
            (model, ghz, count)
        };

        let gpu = self.get_gpu_stats_cached();
        let (nic_name, down_bps, up_bps) = self.sample_net_throughput();

        if let Some(obj) = base.as_object_mut() {
            obj.insert("cpuModel".to_string(), Value::String(cpu_model));
            obj.insert("cpuSpeedGhz".to_string(), Value::String(cpu_speed_ghz));
            obj.insert("gpu".to_string(), gpu.unwrap_or(Value::Null));
            obj.insert(
                "net".to_string(),
                json!({
                    "name": nic_name,
                    "nicName": nic_name,
                    "downBps": down_bps,
                    "upBps": up_bps
                }),
            );
            obj.insert("procCount".to_string(), json!(proc_count));
        }

        base
    }

    /// Returns all mounted local drives (`letter`, `mount`, `label`, `usedGb`, `totalGb`, `freeGb`, `percent`).
    pub fn get_disk_stats(&self) -> Value {
        self.get_disk_stats_with_force(false)
    }

    pub fn get_disk_stats_with_force(&self, force: bool) -> Value {
        let now = Instant::now();
        let should_refresh = {
            let mut cache = self.cache.lock();
            if force || now.duration_since(cache.last_disk_refresh) >= Duration::from_secs(5) {
                cache.last_disk_refresh = now;
                true
            } else {
                false
            }
        };

        let mut disks = self.disks.lock();
        if should_refresh {
            disks.refresh(true);
        }

        let mut seen = HashMap::<String, Value>::new();
        for d in disks.list() {
            if d.is_removable() {
                continue;
            }
            let total = d.total_space();
            if total == 0 {
                continue;
            }
            let free = d.available_space().min(total);
            let used = total.saturating_sub(free);

            let mount_raw = d.mount_point().to_string_lossy().to_string();
            let letter = mount_raw.trim_end_matches(['\\', '/']).to_uppercase();
            if letter.is_empty() {
                continue;
            }
            let mount = if mount_raw.ends_with('\\') || mount_raw.ends_with('/') {
                mount_raw.clone()
            } else {
                format!("{letter}\\")
            };

            let raw_label = d.name().to_string_lossy().trim().to_string();
            let label = if raw_label.is_empty() {
                "Lokaler Datenträger".to_string()
            } else {
                raw_label
            };

            let percent = ((used as f64 / total as f64) * 100.0)
                .round()
                .clamp(0.0, 100.0) as u32;

            seen.entry(letter.clone()).or_insert_with(|| {
                json!({
                    "letter": letter,
                    "mount": mount,
                    "label": label,
                    "usedGb": round1(used as f64 / BYTES_PER_GB),
                    "totalGb": round1(total as f64 / BYTES_PER_GB),
                    "freeGb": round1(free as f64 / BYTES_PER_GB),
                    "percent": percent
                })
            });
        }

        let mut list: Vec<(String, Value)> = seen.into_iter().collect();
        list.sort_by(|a, b| a.0.cmp(&b.0));
        Value::Array(list.into_iter().map(|(_, v)| v).collect())
    }

    /// Fast parallel TCP ping to `1.1.1.1:53` & `8.8.8.8:53` + live network throughput,
    /// rolling packet loss %, and jitter ms (zero PowerShell spawns).
    pub fn get_net_ping_stats(&self) -> Value {
        let now = Instant::now();
        {
            let cache = self.cache.lock();
            if let Some((ts, ref cached_val)) = cache.last_net_ping {
                if now.duration_since(ts) < Duration::from_millis(1500) {
                    return cached_val.clone();
                }
            }
        }

        let (nic_name, down_bps, up_bps) = self.sample_net_throughput();

        // Probe Cloudflare (1.1.1.1:53) and Google (8.8.8.8:53) concurrently
        let cf_handle = std::thread::spawn(|| tcp_ping_ms("1.1.1.1:53", Duration::from_millis(850)));
        let gg_handle = std::thread::spawn(|| tcp_ping_ms("8.8.8.8:53", Duration::from_millis(850)));

        let cloudflare_ms = cf_handle.join().ok().flatten();
        let google_ms = gg_handle.join().ok().flatten();
        let ping_ms = cloudflare_ms.or(google_ms);

        let (packet_loss_pct, jitter_ms) = {
            let mut cache = self.cache.lock();
            cache.ping_loss_window.push_back(ping_ms.is_some());
            while cache.ping_loss_window.len() > 20 {
                cache.ping_loss_window.pop_front();
            }
            let lost = cache.ping_loss_window.iter().filter(|ok| !**ok).count();
            let loss_pct = if !cache.ping_loss_window.is_empty() {
                ((lost as f64 / cache.ping_loss_window.len() as f64) * 100.0).round() as u32
            } else {
                0
            };

            if let Some(ms) = ping_ms {
                cache.ping_ms_window.push_back(ms);
                while cache.ping_ms_window.len() > 10 {
                    cache.ping_ms_window.pop_front();
                }
            }

            let jitter = if cache.ping_ms_window.len() >= 2 {
                let mut diff_sum: u64 = 0;
                for i in 1..cache.ping_ms_window.len() {
                    diff_sum += cache.ping_ms_window[i].abs_diff(cache.ping_ms_window[i - 1]);
                }
                (diff_sum as f64 / (cache.ping_ms_window.len() - 1) as f64).round() as u64
            } else {
                0
            };

            (loss_pct, jitter)
        };

        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        let data = json!({
            "nicName": if nic_name.is_empty() { "Netzwerk" } else { &nic_name },
            "downBps": down_bps,
            "upBps": up_bps,
            "cloudflareMs": cloudflare_ms,
            "googleMs": google_ms,
            "pingMs": ping_ms,
            "packetLossPct": packet_loss_pct,
            "jitterMs": jitter_ms,
            "online": ping_ms.is_some(),
            "ts": ts_ms
        });

        {
            let mut cache = self.cache.lock();
            cache.last_net_ping = Some((Instant::now(), data.clone()));
        }

        data
    }

    /// Native `sysinfo` process list with accurate CPU %, RAM MB, PID, name, window info,
    /// and `isProtected` flag (zero PowerShell spawns).
    pub fn get_tasks(&self, sort: &str, limit: usize, q: &str) -> Value {
        let sort_by = sort.trim().to_lowercase();
        let clamped_limit = if limit == 0 {
            50
        } else {
            limit.clamp(5, 200)
        };
        let query = q.trim().to_lowercase();
        let self_pid = std::process::id();

        let window_map = collect_pid_windows();

        let (cpu_cores, total_mem_mb, used_mem_mb, mut procs) = {
            let now = Instant::now();
            let should_refresh = {
                let mut cache = self.cache.lock();
                if now.duration_since(cache.last_proc_refresh) >= Duration::from_millis(250) {
                    cache.last_proc_refresh = now;
                    true
                } else {
                    false
                }
            };

            let mut sys = self.system.lock();
            if should_refresh {
                sys.refresh_processes_specifics(
                    ProcessesToUpdate::All,
                    true,
                    ProcessRefreshKind::nothing().with_cpu().with_memory(),
                );
            }
            sys.refresh_memory();

            let cores = sys.cpus().len().max(1);
            let total_mb = (sys.total_memory() as f64 / BYTES_PER_MB).round() as u64;
            let used_mb = (sys.used_memory() as f64 / BYTES_PER_MB).round() as u64;

            let mut list: Vec<TaskEntry> = Vec::with_capacity(sys.processes().len());
            for (pid, proc_) in sys.processes() {
                let pid_u32 = pid.as_u32();
                let raw_name = proc_.name().to_string_lossy().to_string();
                let clean_name = strip_exe_suffix(&raw_name);
                let (hwnd, title) = window_map
                    .get(&pid_u32)
                    .cloned()
                    .unwrap_or((0, String::new()));

                if !query.is_empty()
                    && !clean_name.to_lowercase().contains(&query)
                    && !title.to_lowercase().contains(&query)
                {
                    continue;
                }

                let ram_mb = round1(proc_.memory() as f64 / BYTES_PER_MB);
                let cpu_pct = round1(
                    ((proc_.cpu_usage() as f64) / (cores as f64)).clamp(0.0, 100.0),
                );
                let is_protected = is_protected_process(pid_u32, self_pid, &clean_name);

                list.push(TaskEntry {
                    pid: pid_u32,
                    name: clean_name,
                    title,
                    hwnd,
                    ram_mb,
                    cpu_percent: cpu_pct,
                    is_protected,
                });
            }

            (cores, total_mb, used_mb, list)
        };

        match sort_by.as_str() {
            "ram" => procs.sort_by(|a, b| {
                b.ram_mb
                    .total_cmp(&a.ram_mb)
                    .then_with(|| b.cpu_percent.total_cmp(&a.cpu_percent))
            }),
            "name" => procs.sort_by(|a, b| {
                a.name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then_with(|| a.pid.cmp(&b.pid))
            }),
            _ => procs.sort_by(|a, b| {
                b.cpu_percent
                    .total_cmp(&a.cpu_percent)
                    .then_with(|| b.ram_mb.total_cmp(&a.ram_mb))
            }),
        }

        procs.truncate(clamped_limit);

        let processes_json: Vec<Value> = procs
            .into_iter()
            .map(|p| {
                json!({
                    "pid": p.pid,
                    "name": p.name,
                    "title": p.title,
                    "hwnd": p.hwnd,
                    "ramMb": p.ram_mb,
                    "cpuPercent": p.cpu_percent,
                    "hasWindow": p.hwnd > 0,
                    "isProtected": p.is_protected
                })
            })
            .collect();

        json!({
            "cpuCores": cpu_cores,
            "totalMemMb": total_mem_mb,
            "usedMemMb": used_mem_mb,
            "processes": processes_json
        })
    }

    /// Terminates a process by PID using native `sysinfo` with `taskkill.exe` fallback,
    /// protecting critical Windows system processes and DeskPulse itself.
    pub fn kill_task(&self, pid: u32, force: bool) -> Value {
        let self_pid = std::process::id();
        if pid <= 4 || pid == self_pid {
            return json!({
                "ok": false,
                "error": "Systemprozess geschützt."
            });
        }

        // Check process name protection and attempt native sysinfo termination first
        let mut killed_natively = false;
        {
            let mut sys = self.system.lock();
            let spid = Pid::from_u32(pid);
            sys.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[spid]),
                false,
                ProcessRefreshKind::nothing(),
            );
            if let Some(proc_) = sys.process(spid) {
                let clean = strip_exe_suffix(&proc_.name().to_string_lossy());
                if is_protected_process(pid, self_pid, &clean) {
                    return json!({
                        "ok": false,
                        "error": "Systemprozess geschützt."
                    });
                }
                if !force {
                    // Try graceful signal first if not forcing tree kill
                    killed_natively = proc_.kill_with(Signal::Term).unwrap_or(false);
                }
            }
        }

        if killed_natively {
            return json!({ "ok": true });
        }

        // Use taskkill.exe /PID <pid> /T [/F] with CREATE_NO_WINDOW so child process trees terminate cleanly
        let mut cmd = Command::new("taskkill.exe");
        cmd.args(["/PID", &pid.to_string(), "/T"]);
        if force {
            cmd.arg("/F");
        }
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        match cmd.output() {
            Ok(out) if out.status.success() => return json!({ "ok": true }),
            Ok(out) => {
                // Final fallback: direct sysinfo kill
                let sys = self.system.lock();
                if let Some(proc_) = sys.process(Pid::from_u32(pid)) {
                    if proc_.kill() {
                        return json!({ "ok": true });
                    }
                }
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let msg = if !stderr.is_empty() {
                    stderr
                } else if !stdout.is_empty() {
                    stdout
                } else {
                    format!("Prozess {pid} konnte nicht beendet werden.")
                };
                json!({ "ok": false, "error": msg })
            }
            Err(e) => {
                let sys = self.system.lock();
                if let Some(proc_) = sys.process(Pid::from_u32(pid)) {
                    if proc_.kill() {
                        return json!({ "ok": true });
                    }
                }
                json!({ "ok": false, "error": e.to_string() })
            }
        }
    }

    // -------------------------------------------------------------------------
    // Internal helpers
    // -------------------------------------------------------------------------

    fn system_drive_snapshot(&self) -> Value {
        let now = Instant::now();
        let should_refresh = {
            let mut cache = self.cache.lock();
            if now.duration_since(cache.last_disk_refresh) >= Duration::from_secs(15) {
                cache.last_disk_refresh = now;
                true
            } else {
                false
            }
        };

        let sys_drive = std::env::var("SystemDrive")
            .unwrap_or_else(|_| "C:".to_string())
            .to_uppercase();

        let mut disks = self.disks.lock();
        if should_refresh {
            disks.refresh(true);
        }

        let target = disks.list().iter().find(|d| {
            d.mount_point()
                .to_string_lossy()
                .trim_end_matches(['\\', '/'])
                .eq_ignore_ascii_case(&sys_drive)
        });

        if let Some(d) = target.or_else(|| disks.list().first()) {
            let total = d.total_space();
            if total > 0 {
                let free = d.available_space().min(total);
                let used = total.saturating_sub(free);
                let pct = ((used as f64 / total as f64) * 100.0)
                    .round()
                    .clamp(0.0, 100.0) as u32;
                let drive = d
                    .mount_point()
                    .to_string_lossy()
                    .trim_end_matches(['\\', '/'])
                    .to_uppercase();
                return json!({
                    "drive": if drive.is_empty() { sys_drive } else { drive },
                    "usedGb": format!("{:.1}", used as f64 / BYTES_PER_GB),
                    "freeGb": format!("{:.1}", free as f64 / BYTES_PER_GB),
                    "totalGb": format!("{:.1}", total as f64 / BYTES_PER_GB),
                    "usedPercent": pct
                });
            }
        }

        json!({
            "drive": sys_drive,
            "usedGb": "--",
            "freeGb": "--",
            "totalGb": "--",
            "usedPercent": 0
        })
    }

    fn sample_net_throughput(&self) -> (String, u64, u64) {
        let now = Instant::now();

        let (rx, tx, nic_name) = {
            let mut nets = self.networks.lock();
            nets.refresh(true);
            sample_network_totals(&nets)
        };

        let mut cache = self.cache.lock();
        let (down_bps, up_bps) = if let Some(prev) = &cache.net_sample {
            let dt = now.duration_since(prev.ts).as_secs_f64();
            if dt >= 0.15 {
                let d_rx = rx.saturating_sub(prev.rx) as f64;
                let d_tx = tx.saturating_sub(prev.tx) as f64;
                let down = (d_rx / dt).round() as u64;
                let up = (d_tx / dt).round() as u64;
                cache.net_sample = Some(NetSample {
                    ts: now,
                    rx,
                    tx,
                    down_bps: down,
                    up_bps: up,
                });
                (down, up)
            } else {
                (prev.down_bps, prev.up_bps)
            }
        } else {
            cache.net_sample = Some(NetSample {
                ts: now,
                rx,
                tx,
                down_bps: 0,
                up_bps: 0,
            });
            (0, 0)
        };

        (nic_name, down_bps, up_bps)
    }

    fn get_gpu_stats_cached(&self) -> Option<Value> {
        let now = Instant::now();
        let cached_snapshot = {
            let cache = self.cache.lock();
            cache.gpu_cache.as_ref().map(|g| {
                let ttl = if g.binary_missing {
                    Duration::from_secs(30)
                } else {
                    Duration::from_millis(900)
                };
                (
                    g.data.clone(),
                    now.duration_since(g.ts) < ttl,
                    g.binary_missing,
                )
            })
        };

        if let Some((data, fresh, binary_missing)) = cached_snapshot {
            if fresh {
                return data;
            }
            // Stale-while-revalidate: trigger background refresh and return last known good data immediately
            if data.is_some() {
                spawn_gpu_refresh(Arc::clone(&self.cache), Arc::clone(&self.gpu_refreshing));
                return data;
            }
            if binary_missing {
                spawn_gpu_refresh(Arc::clone(&self.cache), Arc::clone(&self.gpu_refreshing));
                return None;
            }
        }

        // Startup / cold cache: if pre-warm thread is already running, wait briefly for it
        if self.gpu_refreshing.load(Ordering::Acquire) {
            for _ in 0..40 {
                std::thread::sleep(Duration::from_millis(30));
                let cache = self.cache.lock();
                if let Some(ref g) = cache.gpu_cache {
                    if g.data.is_some() || g.binary_missing || !self.gpu_refreshing.load(Ordering::Acquire) {
                        return g.data.clone();
                    }
                }
            }
        }

        // Still unpopulated: run one synchronous query so first call doesn't return null unnecessarily
        let (data, missing) = query_nvidia_smi();
        {
            let mut cache = self.cache.lock();
            let keep_prev = cache
                .gpu_cache
                .as_ref()
                .and_then(|g| g.data.clone());
            let final_data = data.clone().or(if missing { None } else { keep_prev });
            cache.gpu_cache = Some(GpuCache {
                ts: Instant::now(),
                data: final_data.clone(),
                binary_missing: missing,
            });
            return final_data;
        }
    }
}

struct TaskEntry {
    pid: u32,
    name: String,
    title: String,
    hwnd: i64,
    ram_mb: f64,
    cpu_percent: f64,
    is_protected: bool,
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn format_uptime(seconds: u64) -> String {
    let hrs = seconds / 3600;
    let mins = (seconds % 3600) / 60;
    if hrs > 0 {
        format!("{hrs}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

fn clean_cpu_model(raw: &str) -> String {
    let mut s = raw.to_string();
    for token in ["(R)", "(r)", "(TM)", "(tm)", "CPU", "Processor"] {
        s = s.replace(token, "");
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_exe_suffix(name: &str) -> String {
    let trimmed = name.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() > 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".exe") {
        trimmed[..bytes.len() - 4].to_string()
    } else {
        trimmed.to_string()
    }
}

fn is_protected_process(pid: u32, self_pid: u32, clean_name: &str) -> bool {
    if pid <= 4 || pid == self_pid {
        return true;
    }
    let lower = clean_name.to_lowercase();
    PROTECTED_PROCESS_NAMES.iter().any(|p| *p == lower)
}

fn is_virtual_or_loopback_nic(name: &str) -> bool {
    let lower = name.to_lowercase();
    const IGNORED: &[&str] = &[
        "loopback",
        "hyper-v",
        "vethernet",
        "wsl",
        "vmware",
        "virtualbox",
        "bluetooth",
        "tap-",
        "isatap",
        "teredo",
        "pseudo",
    ];
    IGNORED.iter().any(|k| lower.contains(k))
}

fn sample_network_totals(networks: &Networks) -> (u64, u64, String) {
    let mut total_rx: u64 = 0;
    let mut total_tx: u64 = 0;
    let mut best_sum: u64 = 0;
    let mut best_name = String::new();

    for (iface_name, data) in networks.iter() {
        if is_virtual_or_loopback_nic(iface_name) {
            continue;
        }
        let rx = data.total_received();
        let tx = data.total_transmitted();
        total_rx = total_rx.saturating_add(rx);
        total_tx = total_tx.saturating_add(tx);
        let sum = rx.saturating_add(tx);
        if sum > best_sum || best_name.is_empty() {
            best_sum = sum;
            best_name = iface_name.clone();
        }
    }

    (total_rx, total_tx, best_name)
}

fn spawn_gpu_refresh(cache: Arc<Mutex<TelemetryCache>>, refreshing: Arc<AtomicBool>) {
    if refreshing
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("deskpulse-gpu-poll".into())
        .spawn(move || {
            let (data, missing) = query_nvidia_smi();
            {
                let mut guard = cache.lock();
                let prev_data = guard.gpu_cache.as_ref().and_then(|g| g.data.clone());
                // Never overwrite a valid cached GPU snapshot with None on a transient failure
                let final_data = data.or(if missing { None } else { prev_data });
                guard.gpu_cache = Some(GpuCache {
                    ts: Instant::now(),
                    data: final_data,
                    binary_missing: missing,
                });
            }
            refreshing.store(false, Ordering::Release);
        });
}

fn resolve_nvidia_smi_binary() -> &'static str {
    const CANDIDATES: &[&str] = &[
        r"C:\Windows\System32\nvidia-smi.exe",
        r"C:\Program Files\NVIDIA Corporation\NVSMI\nvidia-smi.exe",
    ];
    for path in CANDIDATES {
        if Path::new(path).is_file() {
            return path;
        }
    }
    "nvidia-smi"
}

fn query_nvidia_smi() -> (Option<Value>, bool) {
    let bin = resolve_nvidia_smi_binary();
    let mut cmd = Command::new(bin);
    cmd.args([
        "--query-gpu=name,utilization.gpu,temperature.gpu,memory.used,memory.total,power.draw,fan.speed",
        "--format=csv,noheader,nounits",
    ]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = match cmd.output() {
        Ok(out) => out,
        Err(e) => {
            let missing = e.kind() == std::io::ErrorKind::NotFound;
            return (None, missing);
        }
    };

    if !output.status.success() {
        return (None, false);
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let Some(first_line) = stdout.lines().find(|l| !l.trim().is_empty()) else {
        return (None, false);
    };

    let parts: Vec<&str> = first_line.split(',').map(str::trim).collect();
    if parts.len() < 5 {
        return (None, false);
    }

    let load_opt = parts[1].parse::<f64>().ok().filter(|v| v.is_finite());
    let temp_c = parts[2]
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(|v| v.round() as i64);
    let vram_used_opt = parts[3]
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(|v| v.max(0.0));
    let vram_total_opt = parts[4]
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(|v| v.max(0.0));

    // Require at least one valid numeric metric so we never emit a bogus GPU object
    if load_opt.is_none() && temp_c.is_none() && vram_total_opt.is_none() {
        return (None, false);
    }

    let load_f = load_opt.unwrap_or(0.0);
    let vram_used_mb = vram_used_opt.unwrap_or(0.0);
    let vram_total_mb = vram_total_opt.unwrap_or(0.0);
    let power_w = parts
        .get(5)
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .map(round1);
    let fan_pct = parts
        .get(6)
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .map(|v| v.round() as i64);

    let raw_name = parts[0];
    let clean_name = strip_nvidia_geforce_prefix(raw_name);
    let vram_used_gb = round1(vram_used_mb / 1024.0);
    let vram_total_gb = if vram_total_mb > 0.0 {
        round1(vram_total_mb / 1024.0)
    } else {
        0.0
    };
    let vram_percent = if vram_total_mb > 0.0 {
        ((vram_used_mb / vram_total_mb) * 100.0)
            .round()
            .clamp(0.0, 100.0) as u32
    } else {
        0
    };

    let gpu = json!({
        "name": if clean_name.is_empty() { "GPU" } else { &clean_name },
        "load": load_f.round().clamp(0.0, 100.0) as u32,
        "tempC": temp_c,
        "vramUsedGb": vram_used_gb,
        "vramTotalGb": vram_total_gb,
        "vramPercent": vram_percent,
        "powerW": power_w,
        "fanPct": fan_pct
    });

    (Some(gpu), false)
}

fn strip_nvidia_geforce_prefix(name: &str) -> String {
    let trimmed = name.trim();
    let prefix = b"nvidia geforce ";
    if trimmed.len() >= prefix.len()
        && trimmed.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix)
    {
        trimmed[prefix.len()..].trim().to_string()
    } else {
        trimmed.to_string()
    }
}

fn tcp_ping_ms(addr_str: &str, timeout: Duration) -> Option<u64> {
    let addr: SocketAddr = addr_str.parse().ok()?;
    let start = Instant::now();
    match TcpStream::connect_timeout(&addr, timeout) {
        Ok(_stream) => Some(start.elapsed().as_millis().max(1) as u64),
        Err(_) => None,
    }
}

/// Collects primary visible top-level window `(hwnd, title)` per PID using native Win32 `EnumWindows`
/// (< 0.2ms, zero PowerShell spawns).
#[cfg(windows)]
fn collect_pid_windows() -> HashMap<u32, (i64, String)> {
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
        IsWindowVisible,
    };

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return BOOL(1);
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return BOOL(1);
        }

        let map = &mut *(lparam.0 as *mut HashMap<u32, (i64, String)>);
        if map.contains_key(&pid) {
            return BOOL(1);
        }

        let mut buf = vec![0u16; (len as usize) + 1];
        let copied = GetWindowTextW(hwnd, &mut buf);
        if copied > 0 {
            let title = String::from_utf16_lossy(&buf[..copied as usize]);
            map.insert(pid, (hwnd.0 as isize as i64, title));
        }
        BOOL(1)
    }

    let mut map: HashMap<u32, (i64, String)> = HashMap::new();
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut map as *mut _ as isize));
    }
    map
}

#[cfg(not(windows))]
fn collect_pid_windows() -> HashMap<u32, (i64, String)> {
    HashMap::new()
}

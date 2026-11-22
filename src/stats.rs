//! System stats sampled from /proc, for wallpapers that ask for the "stats" feed.
//! Reuses scratch buffers across ticks to keep per-second allocations near zero.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Read;

#[derive(Default)]
pub struct Sampler {
    prev_cpu: Vec<(u64, u64)>, // (total, idle); [0] is the aggregate line
    cur_cpu: Vec<(u64, u64)>,
    prev_proc: HashMap<u32, u64>,
    ticks_now: HashMap<u32, u64>,
    procs: Vec<(u32, String, f64, f64)>,
    read_buf: String,
    path_buf: String,
    prev_net: Option<(u64, u64)>,
    temp_path: Option<String>,
    ident: Option<(String, String)>,
}

fn read_into(path: &str, buf: &mut String) -> bool {
    buf.clear();
    File::open(path).and_then(|mut f| f.read_to_string(buf)).is_ok()
}

fn find_cpu_temp() -> Option<String> {
    const WANTED: [&str; 4] = ["coretemp", "k10temp", "zenpower", "cpu_thermal"];
    for entry in fs::read_dir("/sys/class/hwmon").ok()?.flatten() {
        let base = entry.path();
        let name = fs::read_to_string(base.join("name")).unwrap_or_default();
        let input = base.join("temp1_input");
        if WANTED.contains(&name.trim()) && input.exists() {
            return Some(input.to_string_lossy().into());
        }
    }
    None
}

impl Sampler {
    pub fn new() -> Self {
        Self {
            read_buf: String::with_capacity(4096),
            path_buf: String::with_capacity(32),
            prev_proc: HashMap::with_capacity(256),
            ticks_now: HashMap::with_capacity(256),
            procs: Vec::with_capacity(256),
            temp_path: find_cpu_temp(),
            ..Default::default()
        }
    }

    /// Forget previous readings, so the next sample only primes the deltas.
    pub fn reset(&mut self) {
        self.prev_cpu.clear();
        self.prev_proc.clear();
        self.prev_net = None;
    }

    /// Returns `None` for the first call after a reset, when there is nothing to diff against.
    pub fn sample(&mut self) -> Option<Value> {
        // --- CPU ---------------------------------------------------------
        self.cur_cpu.clear();
        if read_into("/proc/stat", &mut self.read_buf) {
            for line in self.read_buf.lines().take_while(|l| l.starts_with("cpu")) {
                let mut total = 0u64;
                let mut idle = 0u64;
                let mut count = 0usize;
                for (idx, tok) in line.split_whitespace().skip(1).take(8).enumerate() {
                    let Ok(v) = tok.parse::<u64>() else { break };
                    total += v;
                    if idx == 3 || idx == 4 {
                        idle += v;
                    }
                    count += 1;
                }
                if count == 8 {
                    self.cur_cpu.push((total, idle));
                }
            }
        }
        let have_cpu = !self.cur_cpu.is_empty() && self.cur_cpu.len() == self.prev_cpu.len();
        let mut total_use = 0.0;
        let mut cores = Vec::with_capacity(self.cur_cpu.len().saturating_sub(1));
        let mut jiffies_per_core = 0u64;
        if have_cpu {
            for (i, (&(total, idle), &(ptotal, pidle))) in self.cur_cpu.iter().zip(&self.prev_cpu).enumerate() {
                let dt = total.saturating_sub(ptotal);
                let di = idle.saturating_sub(pidle);
                let usage = if dt > 0 { 1.0 - di as f64 / dt as f64 } else { 0.0 };
                if i == 0 {
                    total_use = usage;
                    jiffies_per_core = dt / (self.cur_cpu.len() as u64 - 1).max(1);
                } else {
                    cores.push(usage);
                }
            }
        }
        std::mem::swap(&mut self.prev_cpu, &mut self.cur_cpu);

        // --- Memory (kB) — zero-allocation scan for the 4 needed fields ---
        let (mut mem_total, mut mem_avail, mut swap_total, mut swap_free) = (0.0, 0.0, 0.0, 0.0);
        if read_into("/proc/meminfo", &mut self.read_buf) {
            let mut found = 0u8;
            for line in self.read_buf.lines() {
                let target = if let Some(r) = line.strip_prefix("MemTotal:") {
                    Some((&mut mem_total, r))
                } else if let Some(r) = line.strip_prefix("MemAvailable:") {
                    Some((&mut mem_avail, r))
                } else if let Some(r) = line.strip_prefix("SwapTotal:") {
                    Some((&mut swap_total, r))
                } else if let Some(r) = line.strip_prefix("SwapFree:") {
                    Some((&mut swap_free, r))
                } else {
                    None
                };
                if let Some((slot, rest)) = target {
                    if let Some(v) = rest.split_whitespace().next().and_then(|s| s.parse::<f64>().ok()) {
                        *slot = v;
                    }
                    found += 1;
                    if found == 4 {
                        break;
                    }
                }
            }
        }

        // --- Network (bytes/s, everything except lo) ---------------------
        let (mut rx, mut tx) = (0u64, 0u64);
        if read_into("/proc/net/dev", &mut self.read_buf) {
            for line in self.read_buf.lines().skip(2) {
                let Some((iface, rest)) = line.split_once(':') else { continue };
                if iface.trim() == "lo" {
                    continue;
                }
                let mut it = rest.split_whitespace();
                let Some(rx_v) = it.next().and_then(|x| x.parse::<u64>().ok()) else { continue };
                let Some(tx_v) = it.nth(7).and_then(|x| x.parse::<u64>().ok()) else { continue };
                rx += rx_v;
                tx += tx_v;
            }
        }
        let (drx, dtx) = match self.prev_net {
            Some((prx, ptx)) => (rx.saturating_sub(prx), tx.saturating_sub(ptx)),
            None => (0, 0),
        };
        self.prev_net = Some((rx, tx));

        // --- Top processes -----------------------------------------------
        let page_kb = 4.0;
        self.procs.clear();
        self.ticks_now.clear();
        if let Ok(dir) = fs::read_dir("/proc") {
            for entry in dir.flatten() {
                let fname = entry.file_name();
                let Some(pid) = fname.to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
                self.path_buf.clear();
                let _ = write!(&mut self.path_buf, "/proc/{pid}/stat");
                if !read_into(&self.path_buf, &mut self.read_buf) {
                    continue;
                }
                let (Some(open), Some(close)) = (self.read_buf.find('('), self.read_buf.rfind(')')) else {
                    continue;
                };
                let mut fields = self.read_buf[close + 1..].split_whitespace();
                // Skip fields 0..=10 -> read utime (11), stime (12), skip 13..=20 -> read rss (21)
                let Some(utime) = fields.nth(11).and_then(|s| s.parse::<u64>().ok()) else { continue };
                let Some(stime) = fields.next().and_then(|s| s.parse::<u64>().ok()) else { continue };
                let Some(rss_pages) = fields.nth(8).and_then(|s| s.parse::<f64>().ok()) else { continue };

                let ticks = utime + stime;
                self.ticks_now.insert(pid, ticks);
                let cpu = match self.prev_proc.get(&pid) {
                    Some(&prev) if jiffies_per_core > 0 && ticks >= prev => {
                        100.0 * (ticks - prev) as f64 / jiffies_per_core as f64
                    }
                    _ => 0.0,
                };
                let rss = rss_pages * page_kb;
                self.procs.push((pid, self.read_buf[open + 1..close].to_string(), cpu, rss));
            }
        }
        std::mem::swap(&mut self.prev_proc, &mut self.ticks_now);
        let nprocs = self.procs.len();
        let cmp = |a: &(u32, String, f64, f64), b: &(u32, String, f64, f64)| {
            b.2.total_cmp(&a.2).then(b.3.total_cmp(&a.3))
        };
        if self.procs.len() > 10 {
            self.procs.select_nth_unstable_by(10, cmp);
            self.procs.truncate(10);
        }
        self.procs.sort_by(cmp);

        // --- Load, uptime, temp, host ------------------------------------
        let mut load = [0.0f64; 3];
        let mut load_len = 0usize;
        if read_into("/proc/loadavg", &mut self.read_buf) {
            for tok in self.read_buf.split_whitespace().take(3) {
                if let Ok(v) = tok.parse::<f64>() {
                    load[load_len] = v;
                    load_len += 1;
                }
            }
        }
        let uptime: f64 = if read_into("/proc/uptime", &mut self.read_buf) {
            self.read_buf.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(0.0)
        } else {
            0.0
        };
        let temp = self.temp_path.as_deref().and_then(|p| {
            read_into(p, &mut self.read_buf)
                .then(|| self.read_buf.trim().parse::<f64>().ok().map(|t| t / 1000.0))
                .flatten()
        });
        let (host, kernel) = self.ident.get_or_insert_with(|| {
            (
                fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_string(),
                fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default().trim().to_string(),
            )
        });

        if !have_cpu {
            return None;
        }
        Some(json!({
            "cpu": { "total": total_use, "cores": cores },
            "mem": {
                "total": mem_total, "used": mem_total - mem_avail,
                "swapTotal": swap_total, "swapUsed": swap_total - swap_free,
            },
            "net": { "rx": drx, "tx": dtx },
            "load": &load[..load_len], "uptime": uptime, "temp": temp,
            "host": host, "kernel": kernel, "nprocs": nprocs,
            "procs": self.procs.iter().map(|(pid, name, cpu, mem)| json!({
                "pid": pid, "name": name, "cpu": cpu, "mem": mem,
            })).collect::<Vec<_>>(),
        }))
    }
}

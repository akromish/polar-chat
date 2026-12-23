use std::thread;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

const GIGABYTE: u64 = 1 << 30;
const MEMORY_OF_A_CHAT: u64 = 2 * GIGABYTE;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Load {
    pub cores: u32,
    pub busy_cores: f32,
    pub memory: u64,
    pub free_memory: u64,
}

impl Load {
    pub fn read() -> Result<Self> {
        let cores = thread::available_parallelism().map_or(1, |cores| cores.get() as u32);
        let (busy_share, memory, free_memory) = measured()?;
        Ok(Self {
            cores,
            busy_cores: busy_share * cores as f32,
            memory,
            free_memory,
        })
    }

    pub fn room(&self, working_chats: usize) -> f32 {
        let busy = self.busy_cores.max(working_chats as f32);
        let cores = self.cores as f32 - busy;
        let memory = self.free_memory as f32 / MEMORY_OF_A_CHAT as f32;
        cores.min(memory)
    }

    pub fn describe(&self) -> String {
        let busy = (self.busy_cores.round().max(0.) as u32).min(self.cores);
        let free = self.free_memory as f64 / GIGABYTE as f64;
        let free = match free < 9.5 {
            true => format!("{free:.1}"),
            false => format!("{free:.0}"),
        };
        format!(
            "{busy} of {} cores busy, {free} GB of memory free.",
            self.cores
        )
    }
}

pub fn most_room(machines: &[(Option<Load>, usize)]) -> Option<usize> {
    let room = |(load, working): &(Option<Load>, usize)| load.map(|load| load.room(*working));
    let mut best: Option<usize> = None;
    for (index, machine) in machines.iter().enumerate() {
        let is_better = best.is_none_or(|best| {
            let (ours, theirs) = (room(machine), room(&machines[best]));
            match (ours, theirs) {
                (Some(ours), Some(theirs)) => ours > theirs,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (None, None) => machine.1 < machines[best].1,
            }
        });
        if is_better {
            best = Some(index);
        }
    }
    best
}

#[cfg(any(target_os = "linux", test))]
fn busy_share_of_linux(before: &str, after: &str) -> Option<f32> {
    let ticks = |stat: &str| {
        let line = stat.lines().find_map(|line| line.strip_prefix("cpu "))?;
        let ticks: Option<Vec<u64>> = line
            .split_whitespace()
            .take(8)
            .map(|word| word.parse().ok())
            .collect();
        let ticks = ticks?;
        let idle = ticks.get(3)? + ticks.get(4)?;
        Some((ticks.iter().sum::<u64>(), idle))
    };
    let ((all_before, idle_before), (all_after, idle_after)) = (ticks(before)?, ticks(after)?);
    let all = all_after.checked_sub(all_before).filter(|all| *all > 0)?;
    let idle = idle_after.saturating_sub(idle_before).min(all);
    Some((all - idle) as f32 / all as f32)
}

#[cfg(any(target_os = "linux", test))]
fn memory_of_linux(meminfo: &str) -> Option<(u64, u64)> {
    let kilobytes = |name: &str| {
        let line = meminfo.lines().find_map(|line| line.strip_prefix(name))?;
        let number = line.split_whitespace().next()?;
        Some(number.parse::<u64>().ok()? * 1024)
    };
    Some((kilobytes("MemTotal:")?, kilobytes("MemAvailable:")?))
}

#[cfg(any(target_os = "macos", test))]
const IOSTAT_ARGS: [&str; 6] = ["-n", "0", "-c", "2", "-w", "1"];

#[cfg(any(target_os = "macos", test))]
const SYSCTL_NAMES: [&str; 2] = ["hw.memsize", "kern.memorystatus_level"];

#[cfg(any(target_os = "macos", test))]
fn busy_share_of_macos(iostat: &str) -> Option<f32> {
    let is_number = |line: &&str| line.trim_start().starts_with(|c: char| c.is_ascii_digit());
    let last = iostat.lines().filter(is_number).nth(1)?;
    let idle: f32 = last.split_whitespace().nth(2)?.parse().ok()?;
    Some((1. - idle / 100.).clamp(0., 1.))
}

#[cfg(any(target_os = "macos", test))]
fn memory_of_macos(sysctl: &str) -> Option<(u64, u64)> {
    let mut lines = sysctl.lines();
    let memory = lines.next()?.trim().parse::<u64>().ok()?;
    let free_percent = lines.next()?.trim().parse::<u64>().ok()?.min(100);
    Some((memory, memory / 100 * free_percent))
}

#[cfg(target_os = "linux")]
fn measured() -> Result<(f32, u64, u64)> {
    let stat = || std::fs::read_to_string("/proc/stat").context("reading /proc/stat");
    let before = stat()?;
    thread::sleep(std::time::Duration::from_secs(1));
    let busy = busy_share_of_linux(&before, &stat()?)
        .context("/proc/stat did not say how busy this machine is")?;
    let meminfo = std::fs::read_to_string("/proc/meminfo").context("reading /proc/meminfo")?;
    let (memory, free) =
        memory_of_linux(&meminfo).context("/proc/meminfo did not say how much memory is free")?;
    Ok((busy, memory, free))
}

#[cfg(target_os = "macos")]
fn measured() -> Result<(f32, u64, u64)> {
    let output_of = |program: &str, args: &[&str]| {
        let output = std::process::Command::new(program)
            .args(args)
            .output()
            .with_context(|| format!("running {program}"))?;
        anyhow::Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    };
    let busy = busy_share_of_macos(&output_of("/usr/sbin/iostat", &IOSTAT_ARGS)?)
        .context("iostat did not say how busy this Mac is")?;
    let [memsize, free] = SYSCTL_NAMES;
    let (memory, free) = memory_of_macos(&output_of("/usr/sbin/sysctl", &["-n", memsize, free])?)
        .context("sysctl did not say how much memory is free")?;
    Ok((busy, memory, free))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn measured() -> Result<(f32, u64, u64)> {
    None::<(f32, u64, u64)>.context("how busy this machine is cannot be read on this system")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(cores: u32, busy_cores: f32, free_gigabytes: u64) -> Load {
        Load {
            cores,
            busy_cores,
            memory: 64 * GIGABYTE,
            free_memory: free_gigabytes * GIGABYTE,
        }
    }

    #[test]
    fn this_machine_says_how_busy_it_is() {
        let load = Load::read().unwrap();
        assert!(load.cores >= 1);
        assert!((0. ..=load.cores as f32).contains(&load.busy_cores));
        assert!(load.memory > 0);
        assert!(load.free_memory <= load.memory);
    }

    #[test]
    fn linux_is_read_from_proc() {
        let meminfo = "MemTotal:       65756460 kB\nMemFree:         1203948 kB\n\
                       MemAvailable:   52428800 kB\nBuffers:          812340 kB\n";
        let read = memory_of_linux(meminfo);
        assert_eq!(read, Some((65_756_460 * 1024, 50 * GIGABYTE)));
        assert_eq!(memory_of_linux("MemTotal: 1 kB\n"), None);
        let before = "cpu  1000 10 500 8000 200 0 5 0 300 0\ncpu0 1 1 1 1 1 1 1 1 0 0\n";
        let after = "cpu  1150 10 545 8700 300 0 10 0 400 0\ncpu0 9 9 9 9 9 9 9 9 0 0\n";
        assert_eq!(busy_share_of_linux(before, after), Some(0.2));
        assert_eq!(busy_share_of_linux(before, before), None);
        assert_eq!(busy_share_of_linux("", after), None);
    }

    #[test]
    fn a_mac_is_read_from_iostat_and_sysctl() {
        let read = memory_of_macos("17179869184\n71\n");
        assert_eq!(read, Some((16 * GIGABYTE, 171_798_691 * 71)));
        assert_eq!(memory_of_macos("17179869184\n"), None);
    }

    #[test]
    fn a_mac_with_a_high_load_average_and_idle_cores_is_not_busy() {
        let since_start = "      cpu    load average\n us sy id   1m   5m   15m\n \
                           14  6 79  6.62 5.97 5.23\n";
        let iostat = format!("{since_start}  8  5 87  6.62 5.97 5.23\n");
        let busy = busy_share_of_macos(&iostat).unwrap();
        assert!((busy - 0.13).abs() < 0.001);
        assert_eq!(busy_share_of_macos(since_start), None);
    }

    #[test]
    fn room_is_what_runs_out_first() {
        assert_eq!(load(16, 1., 60).room(0), 15.);
        assert_eq!(load(16, 1., 6).room(0), 3.);
        assert_eq!(load(8, 11., 60).room(0), -3.);
    }

    #[test]
    fn a_working_chat_counts_as_a_busy_core_before_the_load_shows_it() {
        assert_eq!(load(16, 0.5, 60).room(4), 12.);
        assert_eq!(load(16, 9., 60).room(4), 7.);
    }

    #[test]
    fn the_machine_with_the_most_room_is_picked() {
        let small = load(8, 2., 10);
        let large = load(16, 2., 50);
        assert_eq!(most_room(&[(Some(small), 0), (Some(large), 0)]), Some(1));
        assert_eq!(most_room(&[(Some(small), 0), (Some(large), 12)]), Some(0));
        assert_eq!(most_room(&[(Some(small), 0), (Some(small), 0)]), Some(0));
        assert_eq!(most_room(&[]), None);
    }

    #[test]
    fn a_machine_that_did_not_say_comes_after_every_one_that_did() {
        let full = load(8, 30., 1);
        assert_eq!(most_room(&[(None, 0), (Some(full), 9)]), Some(1));
        assert_eq!(most_room(&[(None, 3), (None, 1), (None, 1)]), Some(1));
    }

    #[test]
    fn a_load_is_said_in_whole_cores_and_gigabytes() {
        assert_eq!(
            load(8, 2.52, 12).describe(),
            "3 of 8 cores busy, 12 GB of memory free."
        );
        let short = Load {
            free_memory: GIGABYTE / 2,
            ..load(8, 11., 0)
        };
        assert_eq!(
            short.describe(),
            "8 of 8 cores busy, 0.5 GB of memory free."
        );
    }
}

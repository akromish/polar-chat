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
        let (busy_cores, memory, free_memory) = measured()?;
        Ok(Self {
            cores,
            busy_cores,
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

fn first_number(text: &str) -> Option<f32> {
    text.split_whitespace().find_map(|word| word.parse().ok())
}

#[cfg(any(target_os = "linux", test))]
fn of_linux(loadavg: &str, meminfo: &str) -> Option<(f32, u64, u64)> {
    let kilobytes = |name: &str| {
        let line = meminfo.lines().find_map(|line| line.strip_prefix(name))?;
        let number = line.split_whitespace().next()?;
        Some(number.parse::<u64>().ok()? * 1024)
    };
    Some((
        first_number(loadavg)?,
        kilobytes("MemTotal:")?,
        kilobytes("MemAvailable:")?,
    ))
}

#[cfg(any(target_os = "macos", test))]
const SYSCTL_NAMES: [&str; 3] = ["vm.loadavg", "hw.memsize", "kern.memorystatus_level"];

#[cfg(any(target_os = "macos", test))]
fn of_macos(sysctl: &str) -> Option<(f32, u64, u64)> {
    let mut lines = sysctl.lines();
    let busy = first_number(lines.next()?)?;
    let memory = lines.next()?.trim().parse::<u64>().ok()?;
    let free_percent = lines.next()?.trim().parse::<u64>().ok()?.min(100);
    Some((busy, memory, memory / 100 * free_percent))
}

#[cfg(target_os = "linux")]
fn measured() -> Result<(f32, u64, u64)> {
    let loadavg = std::fs::read_to_string("/proc/loadavg").context("reading /proc/loadavg")?;
    let meminfo = std::fs::read_to_string("/proc/meminfo").context("reading /proc/meminfo")?;
    of_linux(&loadavg, &meminfo).context("/proc did not say how busy this machine is")
}

#[cfg(target_os = "macos")]
fn measured() -> Result<(f32, u64, u64)> {
    let output = std::process::Command::new("/usr/sbin/sysctl")
        .arg("-n")
        .args(SYSCTL_NAMES)
        .output()
        .context("running sysctl")?;
    of_macos(&String::from_utf8_lossy(&output.stdout))
        .context("sysctl did not say how busy this Mac is")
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
        assert!(load.busy_cores >= 0.);
        assert!(load.memory > 0);
        assert!(load.free_memory <= load.memory);
    }

    #[test]
    fn linux_is_read_from_proc() {
        let meminfo = "MemTotal:       65756460 kB\nMemFree:         1203948 kB\n\
                       MemAvailable:   52428800 kB\nBuffers:          812340 kB\n";
        let read = of_linux("0.52 0.58 0.59 1/467 12345\n", meminfo);
        assert_eq!(read, Some((0.52, 65_756_460 * 1024, 50 * GIGABYTE)));
        assert_eq!(of_linux("", meminfo), None);
        assert_eq!(of_linux("0.52 0.58 0.59", "MemTotal: 1 kB\n"), None);
    }

    #[test]
    fn a_mac_is_read_from_sysctl() {
        let read = of_macos("{ 2.52 2.57 2.60 }\n17179869184\n71\n");
        assert_eq!(read, Some((2.52, 16 * GIGABYTE, 171_798_691 * 71)));
        assert_eq!(of_macos("{ 2.52 2.57 2.60 }\n17179869184\n"), None);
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

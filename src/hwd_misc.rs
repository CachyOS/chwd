// Copyright (C) 2023-2026 Vladislav Nepogodin
//
// This program is free software; you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation; either version 2 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License along
// with this program; if not, write to the Free Software Foundation, Inc.,
// 51 Franklin Street, Fifth Floor, Boston, MA 02110-1301 USA.

use std::path::Path;

pub struct CpuInfo {
    pub vendor: String,
    pub family: String,
    pub model: String,
}

#[must_use]
pub fn get_cpu_info() -> Option<CpuInfo> {
    get_cpu_info_from(Path::new("/proc/cpuinfo"))
}

#[must_use]
pub(crate) fn get_cpu_info_from(path: &Path) -> Option<CpuInfo> {
    let content = std::fs::read_to_string(path).ok()?;
    parse_cpu_info(&content)
}

fn parse_cpu_info(content: &str) -> Option<CpuInfo> {
    let mut vendor = None;
    let mut family = None;
    let mut model = None;

    for line in content.lines() {
        if let Some((key, value)) = line.split_once(':') {
            let key = key.trim();
            let value = value.trim();
            match key {
                "vendor_id" if vendor.is_none() => vendor = Some(value.to_owned()),
                "cpu family" if family.is_none() => family = Some(value.to_owned()),
                "model" if model.is_none() => model = Some(value.to_owned()),
                _ => {},
            }
        }
        if vendor.is_some() && family.is_some() && model.is_some() {
            break;
        }
    }

    Some(CpuInfo { vendor: vendor?, family: family?, model: model? })
}

/// Checks whether the CPU is hybrid, i.e. has E-cores.
///
/// The kernel registers the Atom (E-core) perf PMU under `/sys/devices/cpu_atom` on hybrid CPUs.
/// Non-hybrid dies of hybrid SoCs (e.g. Alder Lake-S without E-cores) still expose the PMU, but
/// without any Atom CPU in its `cpus` list, so the file has to contain a CPU number.
#[must_use]
pub(crate) fn is_hybrid_cpu_at(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|s| s.bytes().any(|b| b.is_ascii_digit()))
}

#[must_use]
pub fn get_sysfs_busid_from_amdgpu_path(amdgpu_path: &str) -> &str {
    amdgpu_path.split('/')
        // Extract the 7th element (amdgpu id)
        .nth(6)
        .unwrap_or_default()
}

// returns Vec of ( sysfs busid, formatted GC version )
pub fn get_gc_versions() -> Option<Vec<(String, String)>> {
    get_gc_versions_in(Path::new("/sys/bus/pci/drivers/amdgpu"))
}

pub(crate) fn get_gc_versions_in(amdgpu_dir: &Path) -> Option<Vec<(String, String)>> {
    use std::fs;

    let mut gc_versions = Vec::new();
    let device_entries = fs::read_dir(amdgpu_dir).ok()?;

    for device_entry in device_entries.filter_map(Result::ok) {
        let Some(sysfs_busid) = device_entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let die_dir = device_entry.path().join("ip_discovery/die");
        let Ok(die_entries) = fs::read_dir(die_dir) else {
            continue;
        };
        for die_entry in die_entries.filter_map(Result::ok) {
            let gc_dir = die_entry.path().join("GC");
            let Ok(gc_entries) = fs::read_dir(gc_dir) else {
                continue;
            };
            for gc_entry in gc_entries.filter_map(Result::ok) {
                let gc_path = gc_entry.path();
                if !gc_path.is_dir() {
                    continue;
                }
                let (Ok(major), Ok(minor), Ok(revision)) = (
                    fs::read_to_string(gc_path.join("major")),
                    fs::read_to_string(gc_path.join("minor")),
                    fs::read_to_string(gc_path.join("revision")),
                ) else {
                    continue;
                };
                gc_versions.push((
                    sysfs_busid.clone(),
                    format!("{}.{}.{}", major.trim(), minor.trim(), revision.trim()),
                ));
            }
        }
    }

    if gc_versions.is_empty() { None } else { Some(gc_versions) }
}

#[cfg(test)]
mod tests {
    use crate::hwd_misc;

    #[test]
    fn gpu_from_amdgpu_path() {
        assert_eq!(
            hwd_misc::get_sysfs_busid_from_amdgpu_path(
                "/sys/bus/pci/drivers/amdgpu/0000:c2:00.0/ip_discovery/die/0/GC/0/"
            ),
            "0000:c2:00.0"
        );
        assert_eq!(
            hwd_misc::get_sysfs_busid_from_amdgpu_path(
                "/sys/bus/pci/drivers/amdgpu/0000:c2:00.0/ip_discovery/die//"
            ),
            "0000:c2:00.0"
        );
        assert_eq!(
            hwd_misc::get_sysfs_busid_from_amdgpu_path("/sys/bus/pci/drivers/amdgpu/0000:c2:00.0/"),
            "0000:c2:00.0"
        );
        assert_eq!(
            hwd_misc::get_sysfs_busid_from_amdgpu_path(
                "/sys/bus/pci/drivers/amdgpu/0000:30:00.0/ip_discovery/die/0/GC/0"
            ),
            "0000:30:00.0"
        );
        assert_eq!(
            hwd_misc::get_sysfs_busid_from_amdgpu_path(
                "/sys/bus/pci/drivers/amdgpu/0000:30:00.0/ip_discovery/die//"
            ),
            "0000:30:00.0"
        );
        assert_eq!(
            hwd_misc::get_sysfs_busid_from_amdgpu_path("/sys/bus/pci/drivers/amdgpu/0000:30:00.0/"),
            "0000:30:00.0"
        );
        assert_eq!(
            hwd_misc::get_sysfs_busid_from_amdgpu_path(
                "/sys/bus/pci/drivers/amdgpu/0000:04:00.0/ip_discovery/die/0/GC/0"
            ),
            "0000:04:00.0"
        );
        assert_eq!(
            hwd_misc::get_sysfs_busid_from_amdgpu_path(
                "/sys/bus/pci/drivers/amdgpu/0000:04:00.0/ip_discovery/die//"
            ),
            "0000:04:00.0"
        );
        assert_eq!(
            hwd_misc::get_sysfs_busid_from_amdgpu_path("/sys/bus/pci/drivers/amdgpu/0000:04:00.0/"),
            "0000:04:00.0"
        );

        assert_eq!(hwd_misc::get_sysfs_busid_from_amdgpu_path("/sys/bus/pci/drivers/amdgpu/"), "");
    }

    #[test]
    fn parse_cpu_info_intel() {
        let cpuinfo = "\
processor\t: 0
vendor_id\t: GenuineIntel
cpu family\t: 6
model\t\t: 154
model name\t: 12th Gen Intel(R) Core(TM) i7-1260P
stepping\t: 4
microcode\t: 0x432
";
        let info = super::parse_cpu_info(cpuinfo).unwrap();
        assert_eq!(info.vendor, "GenuineIntel");
        assert_eq!(info.family, "6");
        assert_eq!(info.model, "154");
    }

    #[test]
    fn parse_cpu_info_amd() {
        let cpuinfo = "\
processor\t: 0
vendor_id\t: AuthenticAMD
cpu family\t: 25
model\t\t: 80
model name\t: AMD Ryzen 7 5800X 8-Core Processor
stepping\t: 2
";
        let info = super::parse_cpu_info(cpuinfo).unwrap();
        assert_eq!(info.vendor, "AuthenticAMD");
        assert_eq!(info.family, "25");
        assert_eq!(info.model, "80");
    }

    #[test]
    fn parse_cpu_info_empty() {
        assert!(super::parse_cpu_info("").is_none());
    }

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static COUNTER: AtomicU64 = AtomicU64::new(0);

            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("chwd-hwd-misc-test-{label}-{}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn hybrid_cpu_detects_atom_cpus_file() {
        let dir = TempDir::new("hybrid");
        let cpus_file = dir.0.join("cpus");

        assert!(!super::is_hybrid_cpu_at(&cpus_file));

        std::fs::write(&cpus_file, "\n").unwrap();
        assert!(!super::is_hybrid_cpu_at(&cpus_file));

        std::fs::write(&cpus_file, "12-19\n").unwrap();
        assert!(super::is_hybrid_cpu_at(&cpus_file));
    }

    #[test]
    fn gc_versions_reads_amdgpu_sysfs_tree() {
        let dir = TempDir::new("gc");
        let gpu_a = dir.0.join("0000:03:00.0/ip_discovery/die/0/GC/0");
        let gpu_b = dir.0.join("0000:08:00.0/ip_discovery/die/0/GC/0");
        let incomplete = dir.0.join("0000:09:00.0/ip_discovery/die/0/GC/0");
        std::fs::create_dir_all(&gpu_a).unwrap();
        std::fs::create_dir_all(&gpu_b).unwrap();
        std::fs::create_dir_all(&incomplete).unwrap();

        std::fs::write(gpu_a.join("major"), "10\n").unwrap();
        std::fs::write(gpu_a.join("minor"), "1\n").unwrap();
        std::fs::write(gpu_a.join("revision"), "1\n").unwrap();

        std::fs::write(gpu_b.join("major"), "9\n").unwrap();
        std::fs::write(gpu_b.join("minor"), "3\n").unwrap();
        std::fs::write(gpu_b.join("revision"), "0\n").unwrap();

        std::fs::write(incomplete.join("major"), "11\n").unwrap();

        let mut versions = super::get_gc_versions_in(&dir.0).unwrap();
        versions.sort();
        assert_eq!(
            versions,
            vec![
                ("0000:03:00.0".to_owned(), "10.1.1".to_owned()),
                ("0000:08:00.0".to_owned(), "9.3.0".to_owned()),
            ]
        );
    }

    #[test]
    fn gc_versions_returns_none_for_missing_or_empty_dir() {
        let dir = TempDir::new("gc-empty");
        assert!(super::get_gc_versions_in(&dir.0).is_none());
        assert!(super::get_gc_versions_in(&dir.0.join("nonexistent")).is_none());
    }
}

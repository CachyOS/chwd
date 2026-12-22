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

use crate::device::Device;
use crate::profile::Profile;

use regex::Regex;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use subprocess::Exec;

pub type ListOfProfilesT = Vec<Profile>;
pub type ListOfDevicesT = Vec<Device>;

#[derive(Debug, Default)]
pub struct Data {
    pub sync_package_manager_database: bool,
    pub is_ai_sdk_target: bool,
    pub pci_devices: ListOfDevicesT,
    pub usb_devices: ListOfDevicesT,
    pub installed_pci_profiles: ListOfProfilesT,
    pub installed_usb_profiles: ListOfProfilesT,
    pub all_pci_profiles: ListOfProfilesT,
    pub all_usb_profiles: ListOfProfilesT,
    pub invalid_profiles: Vec<String>,
}

impl Data {
    #[must_use]
    pub fn new(is_ai_sdk: bool) -> Self {
        let mut res = Self {
            pci_devices: fill_devices().expect("Failed to init"),
            usb_devices: fill_usb_devices(),
            sync_package_manager_database: true,
            is_ai_sdk_target: is_ai_sdk,
            ..Default::default()
        };

        res.update_profiles_data();
        res
    }

    /// Returns combined list of all installed profiles (PCI + USB).
    #[must_use]
    pub fn installed_profiles(&self) -> Vec<Profile> {
        self.installed_pci_profiles
            .iter()
            .chain(self.installed_usb_profiles.iter())
            .cloned()
            .collect()
    }

    /// Returns combined list of all available profiles (PCI + USB).
    #[must_use]
    pub fn all_profiles(&self) -> Vec<Profile> {
        self.all_pci_profiles.iter().chain(self.all_usb_profiles.iter()).cloned().collect()
    }

    pub fn update_installed_profile_data(&mut self) {
        // Clear profile Vec's in each device element
        for pci_device in &mut self.pci_devices {
            pci_device.installed_profiles.clear();
        }
        for usb_device in &mut self.usb_devices {
            usb_device.installed_profiles.clear();
        }

        self.installed_pci_profiles.clear();
        self.installed_usb_profiles.clear();

        // Refill data
        self.fill_installed_profiles();

        set_matching_profiles(&mut self.pci_devices, &self.installed_pci_profiles, true);
        set_matching_profiles(&mut self.usb_devices, &self.installed_usb_profiles, true);
    }

    fn fill_installed_profiles(&mut self) {
        fill_profiles(
            &mut self.installed_pci_profiles,
            &mut self.invalid_profiles,
            crate::consts::CHWD_PCI_DATABASE_DIR,
            self.is_ai_sdk_target,
        );
        fill_profiles(
            &mut self.installed_usb_profiles,
            &mut self.invalid_profiles,
            crate::consts::CHWD_USB_DATABASE_DIR,
            self.is_ai_sdk_target,
        );
    }

    fn fill_all_profiles(&mut self) {
        fill_profiles(
            &mut self.all_pci_profiles,
            &mut self.invalid_profiles,
            crate::consts::CHWD_PCI_CONFIG_DIR,
            self.is_ai_sdk_target,
        );
        fill_profiles(
            &mut self.all_usb_profiles,
            &mut self.invalid_profiles,
            crate::consts::CHWD_USB_CONFIG_DIR,
            self.is_ai_sdk_target,
        );
    }

    fn update_profiles_data(&mut self) {
        for pci_device in &mut self.pci_devices {
            pci_device.available_profiles.clear();
        }
        for usb_device in &mut self.usb_devices {
            usb_device.available_profiles.clear();
        }

        self.all_pci_profiles.clear();
        self.all_usb_profiles.clear();

        self.fill_all_profiles();

        set_matching_profiles(&mut self.pci_devices, &self.all_pci_profiles, false);
        set_matching_profiles(&mut self.usb_devices, &self.all_usb_profiles, false);

        self.update_installed_profile_data();
    }
}

fn fill_profiles(
    configs: &mut ListOfProfilesT,
    invalid_profiles: &mut Vec<String>,
    conf_path: &str,
    is_ai_sdk: bool,
) {
    let dir_entries = match fs::read_dir(conf_path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => {
            log::warn!("failed to read profile directory '{conf_path}': {e}");
            return;
        },
    };
    for entry in dir_entries {
        let config_file_path = format!(
            "{}/{}",
            entry.as_ref().unwrap().path().as_os_str().to_str().unwrap(),
            crate::consts::CHWD_CONFIG_FILE
        );
        if !Path::new(&config_file_path).exists() {
            continue;
        }
        let profiles = crate::profile::parse_profiles(&config_file_path)
            .expect("Urgent invalid profiles detected!");
        for profile in profiles {
            if profile.packages.is_empty() {
                continue;
            }
            // if we dont target ai sdk,
            // skip profile marked as ai sdk.
            if !is_ai_sdk && profile.is_ai_sdk {
                continue;
            }
            // if we target ai sdk,
            // skip profile which isn't marked as ai sdk.
            if is_ai_sdk && !profile.is_ai_sdk {
                continue;
            }
            configs.push(profile);
        }
        if let Ok(mut invalid_profile_names) =
            crate::profile::get_invalid_profiles(&config_file_path)
        {
            invalid_profiles.append(&mut invalid_profile_names);
        }
    }

    configs.sort_by_key(|rhs| std::cmp::Reverse(rhs.priority));
}

#[allow(clippy::uninlined_format_args)]
fn from_hex(hex_number: u32, fill: usize) -> String {
    format!("{:01$x}", hex_number, fill)
}

fn fill_devices() -> Option<ListOfDevicesT> {
    // Initialize
    let mut pacc = libpci::PCIAccess::new(true);

    // Get hardware devices
    let pci_devices = pacc.devices()?;
    let mut devices = vec![];

    for mut iter in pci_devices.iter_mut() {
        // fill in header info we need
        iter.fill_info(libpci::Fill::IDENT as u32 | libpci::Fill::CLASS as u32);

        // let item_base_class = &iter.base_class().unwrap();
        // let item_sub_class = &iter.sub_class().unwrap();
        let item_class = iter.class()?;
        let item_vendor = iter.vendor()?;
        let item_device = iter.device()?;

        devices.push(Device {
            class_name: item_class,
            device_name: item_device,
            vendor_name: item_vendor,
            class_id: from_hex(iter.class_id()?.into(), 4),
            device_id: from_hex(iter.device_id()?.into(), 4),
            vendor_id: from_hex(iter.vendor_id()?.into(), 4),
            sysfs_busid: format!(
                "{}:{}:{}.{}",
                from_hex(iter.domain()? as _, 4),
                from_hex(iter.bus()?.into(), 2),
                from_hex(iter.dev()?.into(), 2),
                iter.func()?,
            ),
            sysfs_id: String::new(),
            available_profiles: vec![],
            installed_profiles: vec![],
        });
    }

    Some(devices)
}

fn fill_usb_devices() -> ListOfDevicesT {
    let ctx = match libusb::USBContext::try_new() {
        Some(ctx) => ctx,
        None => return vec![],
    };
    let device_list = match ctx.get_device_list() {
        Some(list) => list,
        None => return vec![],
    };

    let usb_ids = libusb::usb_ids::UsbIds::load();

    let mut devices = vec![];

    for usb_dev in device_list.iter() {
        let desc = match usb_dev.device_descriptor() {
            Some(d) => d,
            None => continue,
        };

        // Skip USB Linux root hubs
        if desc.idVendor == 0x1d6b {
            continue;
        }

        devices.push(Device {
            class_name: String::new(),
            device_name: usb_dev.resolved_product_name(&desc, usb_ids.as_ref()),
            vendor_name: usb_dev.resolved_vendor_name(&desc, usb_ids.as_ref()),
            class_id: from_hex(u32::from(desc.bDeviceClass), 2),
            device_id: from_hex(u32::from(desc.idProduct), 4),
            vendor_id: from_hex(u32::from(desc.idVendor), 4),
            sysfs_busid: usb_dev.sysfs_busid(),
            sysfs_id: String::new(),
            available_profiles: vec![],
            installed_profiles: vec![],
        });
    }

    devices
}

fn set_matching_profile(profile: &Profile, devices: &mut ListOfDevicesT, set_as_installed: bool) {
    let found_indices: Vec<usize> = get_all_devices_of_profile(devices, profile);

    // Set config to all matching devices
    for found_index in found_indices {
        let found_device = devices.get_mut(found_index).unwrap();
        let to_be_added = if set_as_installed {
            &mut found_device.installed_profiles
        } else {
            &mut found_device.available_profiles
        };
        add_profile_sorted(to_be_added, profile);
    }
}

fn set_matching_profiles(
    devices: &mut ListOfDevicesT,
    profiles: &ListOfProfilesT,
    set_as_installed: bool,
) {
    for profile in profiles {
        set_matching_profile(profile, devices, set_as_installed);
    }
}

fn get_all_devices_from_gc_versions(
    devices: &ListOfDevicesT,
    hwd_gc_versions: &[(String, String)],
    profile_gc_versions: &[String],
) -> Vec<usize> {
    let mut found_indices = vec![];
    for (sysfs_busid, gc_version) in hwd_gc_versions {
        if !profile_gc_versions.iter().any(|x| x == gc_version) {
            continue;
        }
        if let Some(device_index) =
            devices.iter().position(|device| &device.sysfs_busid == sysfs_busid)
        {
            found_indices.push(device_index);
        }
    }
    found_indices
}

trait SystemProbe {
    fn product_name(&self) -> Option<String>;
    fn board_name(&self) -> Option<String>;
    fn chassis_type(&self) -> Option<String>;
    fn cpu_info(&self) -> Option<crate::hwd_misc::CpuInfo>;
    fn is_hybrid_cpu(&self) -> bool;
    fn gc_versions(&self) -> Option<Vec<(String, String)>>;
    fn environment_type(&self) -> Option<String>;
}

struct SysfsProbe<'a> {
    dmi_dir: &'a Path,
    cpuinfo_path: &'a Path,
    cpu_atom_path: &'a Path,
    amdgpu_dir: &'a Path,
    environment_override: Option<Option<&'a str>>,
}

impl SysfsProbe<'static> {
    fn host() -> Self {
        Self {
            dmi_dir: Path::new("/sys/devices/virtual/dmi/id"),
            cpuinfo_path: Path::new("/proc/cpuinfo"),
            cpu_atom_path: Path::new("/sys/devices/cpu_atom/cpus"),
            amdgpu_dir: Path::new("/sys/bus/pci/drivers/amdgpu"),
            environment_override: None,
        }
    }
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_owned())
}

impl SystemProbe for SysfsProbe<'_> {
    fn product_name(&self) -> Option<String> {
        read_trimmed(&self.dmi_dir.join("product_name"))
    }

    fn board_name(&self) -> Option<String> {
        read_trimmed(&self.dmi_dir.join("board_name"))
    }

    fn chassis_type(&self) -> Option<String> {
        read_trimmed(&self.dmi_dir.join("chassis_type"))
    }

    fn cpu_info(&self) -> Option<crate::hwd_misc::CpuInfo> {
        crate::hwd_misc::get_cpu_info_from(self.cpuinfo_path)
    }

    fn is_hybrid_cpu(&self) -> bool {
        crate::hwd_misc::is_hybrid_cpu_at(self.cpu_atom_path)
    }

    fn gc_versions(&self) -> Option<Vec<(String, String)>> {
        crate::hwd_misc::get_gc_versions_in(self.amdgpu_dir)
    }

    fn environment_type(&self) -> Option<String> {
        if let Some(env_override) = self.environment_override {
            return env_override.map(str::to_owned);
        }
        Exec::cmd("systemd-detect-virt")
            .arg("--vm")
            .capture()
            .ok()
            .map(|out| out.stdout_str().trim().to_owned())
    }
}

#[must_use]
pub fn get_all_devices_of_profile(devices: &ListOfDevicesT, profile: &Profile) -> Vec<usize> {
    get_all_devices_of_profile_with_probe(devices, profile, &SysfsProbe::host())
}

fn get_all_devices_of_profile_with_probe(
    devices: &ListOfDevicesT,
    profile: &Profile,
    probe: &impl SystemProbe,
) -> Vec<usize> {
    let mut found_indices = vec![];

    let dev_name_re: Option<Regex> = profile
        .device_name_pattern
        .as_ref()
        .map(|dev_pattern| Regex::new(dev_pattern).expect("Failed to initialize regex"));

    let product_name_re: Option<Regex> = profile
        .hwd_product_name_pattern
        .as_ref()
        .map(|product_pattern| Regex::new(product_pattern).expect("Failed to initialize regex"));

    let board_name_re: Option<Regex> = profile
        .board_name_pattern
        .as_ref()
        .map(|board_pattern| Regex::new(board_pattern).expect("Failed to initialize regex"));

    if let Some(product_name_re) = &product_name_re {
        let Some(product_name) = probe.product_name() else {
            return vec![];
        };
        if !product_name_re.is_match(&product_name) {
            return vec![];
        }
    }

    if let Some(board_name_re) = &board_name_re {
        let Some(board_name) = probe.board_name() else {
            // Safely skip if the DMI file is missing (e.g., default QEMU/Proxmox VMs)
            return vec![];
        };
        if !board_name_re.is_match(&board_name) {
            return vec![];
        }
    }

    if profile.cpu_family.is_some() {
        match probe.cpu_info() {
            Some(cpu_info) if matches_cpu_filter(profile, &cpu_info) => {},
            _ => return vec![],
        }
    }

    if let Some(cpu_hybrid) = profile.cpu_hybrid
        && cpu_hybrid != probe.is_hybrid_cpu()
    {
        return vec![];
    }

    if let Some(gc_versions) = &profile.gc_versions {
        if let Some(hwd_gc_versions) = probe.gc_versions() {
            return get_all_devices_from_gc_versions(devices, &hwd_gc_versions, gc_versions);
        }
        return vec![];
    }

    if let Some(chassis_types) = &profile.chassis_types {
        let Some(chassis_type) = probe.chassis_type() else {
            return vec![];
        };
        if !chassis_types.iter().any(|x| x == &chassis_type) {
            return vec![];
        }
    }

    if let Some(environment_types) = &profile.environment_types {
        let Some(environment_type) = probe.environment_type() else {
            return vec![];
        };
        if !environment_types.contains(&environment_type) {
            return vec![];
        }
    }

    for hwd_id in &profile.hwd_ids {
        let mut found_device = false;

        // Check all devices
        for (i_device_index, i_device) in devices.iter().enumerate() {
            // Check class ids
            let mut found = hwd_id
                .class_ids
                .iter()
                .any(|x| x == "*" || x.eq_ignore_ascii_case(&i_device.class_id));
            if found {
                // Check blacklisted class ids
                found = hwd_id
                    .blacklisted_class_ids
                    .iter()
                    .any(|x| x.eq_ignore_ascii_case(&i_device.class_id));
                if !found {
                    // Check vendor ids
                    found = hwd_id
                        .vendor_ids
                        .iter()
                        .any(|x| x == "*" || x.eq_ignore_ascii_case(&i_device.vendor_id));
                    if found {
                        // Check blacklisted vendor ids
                        found = hwd_id
                            .blacklisted_vendor_ids
                            .iter()
                            .any(|x| x.eq_ignore_ascii_case(&i_device.vendor_id));
                        if !found {
                            // Check device ids
                            found = if let Some(dev_name_re) = &dev_name_re {
                                dev_name_re.is_match(&i_device.device_name)
                            } else {
                                hwd_id.device_ids.iter().any(|x| {
                                    x == "*" || x.eq_ignore_ascii_case(&i_device.device_id)
                                })
                            };
                            if found {
                                // Check blacklisted device ids
                                found = hwd_id
                                    .blacklisted_device_ids
                                    .iter()
                                    .any(|x| x.eq_ignore_ascii_case(&i_device.device_id));
                                if !found {
                                    found_device = true;
                                    found_indices.push(i_device_index);
                                }
                            }
                        }
                    }
                }
            }
        }

        if !found_device {
            found_indices.clear();
            return found_indices;
        }
    }

    found_indices
}

fn matches_cpu_filter(profile: &Profile, cpu_info: &crate::hwd_misc::CpuInfo) -> bool {
    if let Some(cpu_family) = &profile.cpu_family
        && cpu_info.family != *cpu_family
    {
        return false;
    }
    if let Some(cpu_models) = &profile.cpu_models
        && !cpu_models.contains(&cpu_info.model)
    {
        return false;
    }
    true
}

fn add_profile_sorted(profiles: &mut Vec<Arc<Profile>>, new_profile: &Profile) {
    if profiles.iter().any(|x| new_profile.name == x.name) {
        return;
    }

    profiles.push(Arc::new(new_profile.clone()));
    profiles.sort_by_key(|rhs| std::cmp::Reverse(rhs.priority));
}

/// Result of conflict group resolution for a set of devices.
#[derive(Debug, Default)]
pub struct ConflictResolution {
    /// Map from device `sysfs_busid` → profile name to install.
    pub device_profile_map: Vec<(String, String)>,
    /// Device bus IDs that were skipped due to incompatibility.
    pub skipped_devices: Vec<String>,
    /// Human-readable warnings for skipped devices.
    pub warnings: Vec<String>,
}

/// Resolves conflict groups across all devices.
///
/// For each conflict group, finds a single profile that matches ALL devices
/// needing a profile from that group. If no single profile covers all devices,
/// picks the primary (highest-priority) device's profile and skips the rest.
#[must_use]
pub fn resolve_conflict_groups(devices: &[Device]) -> ConflictResolution {
    let mut result = ConflictResolution::default();
    let groups = group_by_conflict(devices);

    for (group_name, indices) in &groups {
        if indices.len() == 1 {
            let device = &devices[indices[0]];
            let profile = &device.available_profiles[0];
            result.device_profile_map.push((device.sysfs_busid.clone(), profile.name.clone()));
            continue;
        }

        if let Some(name) = find_common_profile(devices, indices, group_name) {
            for &idx in indices {
                result.device_profile_map.push((devices[idx].sysfs_busid.clone(), name.clone()));
            }
        } else {
            resolve_incompatible(&mut result, devices, indices, group_name);
        }
    }

    result
}

fn group_by_conflict(devices: &[Device]) -> HashMap<String, Vec<usize>> {
    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, device) in devices.iter().enumerate() {
        if let Some(group) =
            device.available_profiles.first().and_then(|p| p.driver_conflict_group.clone())
        {
            groups.entry(group).or_default().push(idx);
        }
    }
    groups
}

/// Walks the first device's `available_profiles` (already priority-sorted desc),
/// returning the first profile that also appears in every other device's list.
fn find_common_profile(devices: &[Device], indices: &[usize], group_name: &str) -> Option<String> {
    let first = &devices[indices[0]];
    for candidate in &first.available_profiles {
        if candidate.driver_conflict_group.as_deref() != Some(group_name) {
            continue;
        }
        let all_match = indices[1..]
            .iter()
            .all(|&idx| devices[idx].available_profiles.iter().any(|p| p.name == candidate.name));
        if all_match {
            return Some(candidate.name.clone());
        }
    }
    None
}

fn resolve_incompatible(
    result: &mut ConflictResolution,
    devices: &[Device],
    indices: &[usize],
    group_name: &str,
) {
    let primary_idx = indices
        .iter()
        .copied()
        .max_by_key(|i| devices[*i].available_profiles.first().map_or(0, |p| p.priority))
        .unwrap();

    let primary = &devices[primary_idx];
    let primary_profile = &primary.available_profiles[0];
    result.device_profile_map.push((primary.sysfs_busid.clone(), primary_profile.name.clone()));

    for &idx in indices {
        if idx == primary_idx {
            continue;
        }
        let secondary = &devices[idx];
        let secondary_profile = &secondary.available_profiles[0];
        result.skipped_devices.push(secondary.sysfs_busid.clone());
        result.warnings.push(format!(
            "Skipping {} ({}): no single '{}' driver covers both this device and {} ({}). Primary \
             uses '{}', secondary requires '{}'.",
            secondary.device_info(),
            secondary.sysfs_busid,
            group_name,
            primary.device_info(),
            primary.sysfs_busid,
            primary_profile.name,
            secondary_profile.name,
        ));
    }
}

#[cfg(test)]
mod tests {
    use crate::data;
    use crate::device::Device;

    fn test_data() -> Vec<Device> {
        vec![
            Device {
                class_name: "Host bridge".to_string(),
                device_name: "Cezanne Data Fabric; Function 5".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0600".to_string(),
                device_id: "166f".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:18.5".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Audio device".to_string(),
                device_name: "Family 17h/19h HD Audio Controller".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0403".to_string(),
                device_id: "15e3".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:08:00.6".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "SMBus".to_string(),
                device_name: "FCH SMBus Controller".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0c05".to_string(),
                device_id: "790b".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:14.0".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Host bridge".to_string(),
                device_name: "Cezanne Data Fabric; Function 7".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0600".to_string(),
                device_id: "1671".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:18.7".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Host bridge".to_string(),
                device_name: "Renoir PCIe Dummy Host Bridge".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0600".to_string(),
                device_id: "1632".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:02.0".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Ethernet controller".to_string(),
                device_name: "RTL8111/8168/8211/8411 PCI Express Gigabit Ethernet Controller"
                    .to_string(),
                vendor_name: "Realtek Semiconductor Co., Ltd.".to_string(),
                class_id: "0200".to_string(),
                device_id: "8168".to_string(),
                vendor_id: "10ec".to_string(),
                sysfs_busid: "0000:04:00.0".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "PCI bridge".to_string(),
                device_name: "Renoir/Cezanne PCIe GPP Bridge".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0604".to_string(),
                device_id: "1634".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:02.2".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Host bridge".to_string(),
                device_name: "Cezanne Data Fabric; Function 0".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0600".to_string(),
                device_id: "166a".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:18.0".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Network controller".to_string(),
                device_name: "RTL8852AE 802.11ax PCIe Wireless Network Adapter".to_string(),
                vendor_name: "Realtek Semiconductor Co., Ltd.".to_string(),
                class_id: "0280".to_string(),
                device_id: "8852".to_string(),
                vendor_id: "10ec".to_string(),
                sysfs_busid: "0000:05:00.0".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Audio device".to_string(),
                device_name: "Renoir Radeon High Definition Audio Controller".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD/ATI]".to_string(),
                class_id: "0403".to_string(),
                device_id: "1637".to_string(),
                vendor_id: "1002".to_string(),
                sysfs_busid: "0000:08:00.1".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "PCI bridge".to_string(),
                device_name: "Renoir PCIe GPP Bridge".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0604".to_string(),
                device_id: "1633".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:01.1".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Host bridge".to_string(),
                device_name: "Cezanne Data Fabric; Function 2".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0600".to_string(),
                device_id: "166c".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:18.2".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "USB controller".to_string(),
                device_name: "Renoir/Cezanne USB 3.1".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0c03".to_string(),
                device_id: "1639".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:08:00.3".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "SD Host controller".to_string(),
                device_name: "GL9750 SD Host Controller".to_string(),
                vendor_name: "Genesys Logic, Inc".to_string(),
                class_id: "0805".to_string(),
                device_id: "9750".to_string(),
                vendor_id: "17a0".to_string(),
                sysfs_busid: "0000:06:00.0".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Host bridge".to_string(),
                device_name: "Cezanne Data Fabric; Function 4".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0600".to_string(),
                device_id: "166e".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:18.4".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "PCI bridge".to_string(),
                device_name: "Renoir Internal PCIe GPP Bridge to Bus".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0604".to_string(),
                device_id: "1635".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:08.1".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Multimedia controller".to_string(),
                device_name: "ACP/ACP3X/ACP6x Audio Coprocessor".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0480".to_string(),
                device_id: "15e2".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:08:00.5".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Host bridge".to_string(),
                device_name: "Renoir/Cezanne Root Complex".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0600".to_string(),
                device_id: "1630".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:00.0".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Audio device".to_string(),
                device_name: "Navi 10 HDMI Audio".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD/ATI]".to_string(),
                class_id: "0403".to_string(),
                device_id: "ab38".to_string(),
                vendor_id: "1002".to_string(),
                sysfs_busid: "0000:03:00.1".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Host bridge".to_string(),
                device_name: "Cezanne Data Fabric; Function 6".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0600".to_string(),
                device_id: "1670".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:18.6".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "IOMMU".to_string(),
                device_name: "Renoir/Cezanne IOMMU".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0806".to_string(),
                device_id: "1631".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:00.2".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Non-Volatile memory controller".to_string(),
                device_name: "3400 NVMe SSD [Hendrix]".to_string(),
                vendor_name: "Micron Technology Inc".to_string(),
                class_id: "0108".to_string(),
                device_id: "5407".to_string(),
                vendor_id: "1344".to_string(),
                sysfs_busid: "0000:07:00.0".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "PCI bridge".to_string(),
                device_name: "Renoir/Cezanne PCIe GPP Bridge".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0604".to_string(),
                device_id: "1634".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:02.1".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "PCI bridge".to_string(),
                device_name: "Navi 10 XL Upstream Port of PCI Express Switch".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD/ATI]".to_string(),
                class_id: "0604".to_string(),
                device_id: "1478".to_string(),
                vendor_id: "1002".to_string(),
                sysfs_busid: "0000:01:00.0".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "ISA bridge".to_string(),
                device_name: "FCH LPC Bridge".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0601".to_string(),
                device_id: "790e".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:14.3".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "PCI bridge".to_string(),
                device_name: "Renoir/Cezanne PCIe GPP Bridge".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0604".to_string(),
                device_id: "1634".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:02.3".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "VGA compatible controller".to_string(),
                device_name: "Cezanne [Radeon Vega Series / Radeon Vega Mobile Series]".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD/ATI]".to_string(),
                class_id: "0300".to_string(),
                device_id: "1638".to_string(),
                vendor_id: "1002".to_string(),
                sysfs_busid: "0000:08:00.0".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Host bridge".to_string(),
                device_name: "Renoir PCIe Dummy Host Bridge".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0600".to_string(),
                device_id: "1632".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:01.0".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "PCI bridge".to_string(),
                device_name: "Navi 10 XL Downstream Port of PCI Express Switch".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD/ATI]".to_string(),
                class_id: "0604".to_string(),
                device_id: "1479".to_string(),
                vendor_id: "1002".to_string(),
                sysfs_busid: "0000:02:00.0".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Host bridge".to_string(),
                device_name: "Cezanne Data Fabric; Function 1".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0600".to_string(),
                device_id: "166b".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:18.1".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Encryption controller".to_string(),
                device_name: "Family 17h (Models 10h-1fh) Platform Security Processor".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "1080".to_string(),
                device_id: "15df".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:08:00.2".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "PCI bridge".to_string(),
                device_name: "Renoir/Cezanne PCIe GPP Bridge".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0604".to_string(),
                device_id: "1634".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:01.2".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Host bridge".to_string(),
                device_name: "Cezanne Data Fabric; Function 3".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0600".to_string(),
                device_id: "166d".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:18.3".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Host bridge".to_string(),
                device_name: "Renoir PCIe Dummy Host Bridge".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0600".to_string(),
                device_id: "1632".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:00:08.0".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "USB controller".to_string(),
                device_name: "Renoir/Cezanne USB 3.1".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD]".to_string(),
                class_id: "0c03".to_string(),
                device_id: "1639".to_string(),
                vendor_id: "1022".to_string(),
                sysfs_busid: "0000:08:00.4".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
            Device {
                class_name: "Display controller".to_string(),
                device_name: "Navi 14 [Radeon RX 5500/5500M / Pro 5500M]".to_string(),
                vendor_name: "Advanced Micro Devices, Inc. [AMD/ATI]".to_string(),
                class_id: "0380".to_string(),
                device_id: "7340".to_string(),
                vendor_id: "1002".to_string(),
                sysfs_busid: "0000:03:00.0".to_string(),
                sysfs_id: "".to_string(),
                available_profiles: vec![],
                installed_profiles: vec![],
            },
        ]
    }

    fn cpu_test_profile(
        cpu_family: Option<&str>,
        cpu_models: Option<Vec<&str>>,
    ) -> crate::profile::Profile {
        crate::profile::Profile {
            cpu_family: cpu_family.map(str::to_string),
            cpu_models: cpu_models.map(|v| v.into_iter().map(str::to_string).collect()),
            ..Default::default()
        }
    }

    #[test]
    fn cpu_filter_matches_family_and_model() {
        let cpu_info = crate::hwd_misc::CpuInfo {
            vendor: "GenuineIntel".into(),
            family: "6".into(),
            model: "154".into(),
        };
        let profile = cpu_test_profile(Some("6"), Some(vec!["151", "154", "183"]));

        assert!(data::matches_cpu_filter(&profile, &cpu_info));
    }

    #[test]
    fn cpu_filter_rejects_wrong_family() {
        let cpu_info = crate::hwd_misc::CpuInfo {
            vendor: "AuthenticAMD".into(),
            family: "25".into(),
            model: "80".into(),
        };
        let profile = cpu_test_profile(Some("6"), Some(vec!["151", "154"]));

        assert!(!data::matches_cpu_filter(&profile, &cpu_info));
    }

    #[test]
    fn cpu_filter_rejects_wrong_model() {
        let cpu_info = crate::hwd_misc::CpuInfo {
            vendor: "GenuineIntel".into(),
            family: "6".into(),
            model: "142".into(),
        };
        let profile = cpu_test_profile(Some("6"), Some(vec!["151", "154"]));

        assert!(!data::matches_cpu_filter(&profile, &cpu_info));
    }

    #[test]
    fn cpu_filter_family_only_matches() {
        let cpu_info = crate::hwd_misc::CpuInfo {
            vendor: "GenuineIntel".into(),
            family: "6".into(),
            model: "999".into(),
        };
        let profile = cpu_test_profile(Some("6"), None);
        // any model in family 6 should match
        assert!(data::matches_cpu_filter(&profile, &cpu_info));
    }

    #[test]
    fn cpu_filter_no_filter_matches_all() {
        let cpu_info = crate::hwd_misc::CpuInfo {
            vendor: "AuthenticAMD".into(),
            family: "25".into(),
            model: "80".into(),
        };
        let profile = cpu_test_profile(None, None);
        // no cpu_family, no cpu_models
        assert!(data::matches_cpu_filter(&profile, &cpu_info));
    }

    #[test]
    fn get_devices_from_gc_versions() {
        let devices = test_data();
        let hwd_gc_versions = vec![
            ("0000:03:00.0".to_owned(), "10.1.1".to_owned()),
            ("0000:08:00.0".to_owned(), "9.3.0".to_owned()),
        ];
        let profile_gc_versions =
            vec!["10.1.1".to_owned(), "9.3.0".to_owned(), "10.3.1".to_owned(), "11.0.0".to_owned()];

        assert_eq!(
            data::get_all_devices_from_gc_versions(
                &devices,
                &hwd_gc_versions,
                &profile_gc_versions
            ),
            vec![35, 26]
        );
    }

    fn nvidia_profile(
        name: &str,
        priority: i32,
        conflict_group: Option<&str>,
    ) -> crate::profile::Profile {
        crate::profile::Profile {
            name: name.to_owned(),
            priority,
            packages: "nvidia-utils".to_owned(),
            driver_conflict_group: conflict_group.map(str::to_string),
            hwd_ids: vec![crate::profile::HardwareID {
                class_ids: vec!["0300".to_owned()],
                vendor_ids: vec!["10de".to_owned()],
                device_ids: vec!["*".to_owned()],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn gpu_device(bus_id: &str, profiles: Vec<crate::profile::Profile>) -> Device {
        let profiles: Vec<std::sync::Arc<crate::profile::Profile>> =
            profiles.into_iter().map(std::sync::Arc::new).collect();
        Device {
            class_name: "VGA compatible controller".to_string(),
            device_name: "NVIDIA GPU".to_string(),
            vendor_name: "NVIDIA".to_string(),
            class_id: "0300".to_string(),
            device_id: "1234".to_string(),
            vendor_id: "10de".to_string(),
            sysfs_busid: bus_id.to_string(),
            sysfs_id: String::new(),
            available_profiles: profiles,
            installed_profiles: vec![],
        }
    }

    #[test]
    fn conflict_resolution_single_device_uses_best_profile() {
        let open_profile = nvidia_profile("nvidia-open-dkms", 10, Some("nvidia"));
        let devices = vec![gpu_device("0000:01:00.0", vec![open_profile.clone()])];

        let result = data::resolve_conflict_groups(&devices);

        assert_eq!(result.device_profile_map.len(), 1);
        assert_eq!(
            result.device_profile_map[0],
            ("0000:01:00.0".into(), "nvidia-open-dkms".into())
        );
        assert!(result.skipped_devices.is_empty());
        assert!(result.warnings.is_empty());
    }

    #[test]
    fn conflict_resolution_common_driver_found() {
        // Two GPUs that both support nvidia-580xx
        let open_profile = nvidia_profile("nvidia-open-dkms", 10, Some("nvidia"));
        let closed_profile = nvidia_profile("nvidia-dkms-580xx", 12, Some("nvidia"));

        // GPU A: both profiles match, closed wins (higher priority)
        let gpu_a = gpu_device("0000:01:00.0", vec![closed_profile.clone(), open_profile.clone()]);
        // GPU B: both profiles match, closed wins
        let gpu_b = gpu_device("0000:02:00.0", vec![closed_profile.clone(), open_profile.clone()]);

        let devices = vec![gpu_a, gpu_b];

        let result = data::resolve_conflict_groups(&devices);

        // Common driver: nvidia-dkms-580xx (highest priority that matches both)
        assert_eq!(result.device_profile_map.len(), 2);
        assert_eq!(
            result.device_profile_map[0],
            ("0000:01:00.0".into(), "nvidia-dkms-580xx".into())
        );
        assert_eq!(
            result.device_profile_map[1],
            ("0000:02:00.0".into(), "nvidia-dkms-580xx".into())
        );
        assert!(result.skipped_devices.is_empty());
    }

    #[test]
    fn conflict_resolution_incompatible_skips_secondary() {
        // GPU A only matches closed (580xx), GPU B only matches open — no common driver
        let closed_profile = nvidia_profile("nvidia-dkms-580xx", 12, Some("nvidia"));
        let open_profile = nvidia_profile("nvidia-open-dkms", 10, Some("nvidia"));

        // GPU A: only closed matches (GTX 1080 scenario)
        let gpu_a = gpu_device("0000:01:00.0", vec![closed_profile.clone()]);
        // GPU B: only open matches (RTX 5080 scenario)
        let gpu_b = gpu_device("0000:09:00.0", vec![open_profile.clone()]);

        let devices = vec![gpu_a, gpu_b];

        let result = data::resolve_conflict_groups(&devices);

        // Primary (highest priority) = gpu_a with nvidia-dkms-580xx
        assert_eq!(result.device_profile_map.len(), 1);
        assert_eq!(
            result.device_profile_map[0],
            ("0000:01:00.0".into(), "nvidia-dkms-580xx".into())
        );
        assert_eq!(result.skipped_devices.len(), 1);
        assert_eq!(result.skipped_devices[0], "0000:09:00.0");
        assert_eq!(result.warnings.len(), 1);
        assert!(result.warnings[0].contains("0000:09:00.0"));
    }

    #[test]
    fn conflict_resolution_open_fallback_when_common() {
        // GPU A matches both closed and open; GPU B matches only open.
        // The algorithm walks GPU A's profiles in priority order, rejects closed
        // (GPU B doesn't have it), then accepts open as the common driver.
        let closed_profile = nvidia_profile("nvidia-dkms-580xx", 12, Some("nvidia"));
        let open_profile = nvidia_profile("nvidia-open-dkms", 10, Some("nvidia"));

        let gpu_a = gpu_device("0000:01:00.0", vec![closed_profile, open_profile.clone()]);
        let gpu_b = gpu_device("0000:09:00.0", vec![open_profile.clone()]);

        let devices = vec![gpu_a, gpu_b];

        let result = data::resolve_conflict_groups(&devices);

        assert_eq!(result.device_profile_map.len(), 2);
        assert_eq!(result.device_profile_map[0].1, "nvidia-open-dkms");
        assert_eq!(result.device_profile_map[1].1, "nvidia-open-dkms");
        assert!(result.skipped_devices.is_empty());
    }

    #[test]
    fn conflict_resolution_no_conflict_group_unaffected() {
        let amd_profile = crate::profile::Profile {
            name: "amd".to_owned(),
            priority: 4,
            packages: "mesa".to_owned(),
            driver_conflict_group: None,
            ..Default::default()
        };
        let device = gpu_device("0000:01:00.0", vec![amd_profile]);

        let result = data::resolve_conflict_groups(&[device]);

        assert!(result.device_profile_map.is_empty());
        assert!(result.skipped_devices.is_empty());
    }

    struct FakeSysfs {
        root: std::path::PathBuf,
        dmi_dir: std::path::PathBuf,
        cpuinfo_path: std::path::PathBuf,
        cpu_atom_path: std::path::PathBuf,
        amdgpu_dir: std::path::PathBuf,
    }

    impl FakeSysfs {
        fn new(label: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static COUNTER: AtomicU64 = AtomicU64::new(0);

            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir()
                .join(format!("chwd-data-test-{label}-{}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let dmi_dir = root.join("sys/devices/virtual/dmi/id");
            let cpuinfo_path = root.join("proc/cpuinfo");
            let cpu_atom_path = root.join("sys/devices/cpu_atom/cpus");
            let amdgpu_dir = root.join("sys/bus/pci/drivers/amdgpu");
            std::fs::create_dir_all(&dmi_dir).unwrap();
            std::fs::create_dir_all(cpuinfo_path.parent().unwrap()).unwrap();
            std::fs::create_dir_all(cpu_atom_path.parent().unwrap()).unwrap();
            std::fs::create_dir_all(&amdgpu_dir).unwrap();
            Self { root, dmi_dir, cpuinfo_path, cpu_atom_path, amdgpu_dir }
        }

        fn probe<'a>(&'a self, environment_type: Option<&'a str>) -> data::SysfsProbe<'a> {
            data::SysfsProbe {
                dmi_dir: &self.dmi_dir,
                cpuinfo_path: &self.cpuinfo_path,
                cpu_atom_path: &self.cpu_atom_path,
                amdgpu_dir: &self.amdgpu_dir,
                environment_override: Some(environment_type),
            }
        }
    }

    impl Drop for FakeSysfs {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn amd_display_profile() -> crate::profile::Profile {
        crate::profile::Profile {
            name: "amd".to_owned(),
            hwd_ids: vec![crate::profile::HardwareID {
                class_ids: vec!["0300".to_owned(), "0380".to_owned()],
                vendor_ids: vec!["1002".to_owned()],
                device_ids: vec!["*".to_owned()],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn match_by_pci_ids_case_insensitive_and_blacklists() {
        let devices = test_data();
        let sysfs = FakeSysfs::new("pci");

        let mut profile = amd_display_profile();
        profile.hwd_ids[0].vendor_ids = vec!["1002".to_uppercase()];
        profile.hwd_ids[0].class_ids = vec!["0300".to_owned(), "0380".to_owned()];

        let matched =
            data::get_all_devices_of_profile_with_probe(&devices, &profile, &sysfs.probe(None));
        assert_eq!(matched, vec![26, 35]);

        // Blacklisting device_id 7340 leaves only the Vega iGPU (index 26).
        profile.hwd_ids[0].blacklisted_device_ids = vec!["7340".to_owned()];
        let matched =
            data::get_all_devices_of_profile_with_probe(&devices, &profile, &sysfs.probe(None));
        assert_eq!(matched, vec![26]);

        // Matching by device_name_pattern regex narrows down to Navi 14.
        profile.hwd_ids[0].blacklisted_device_ids.clear();
        profile.device_name_pattern = Some("Navi 14".to_owned());
        let matched =
            data::get_all_devices_of_profile_with_probe(&devices, &profile, &sysfs.probe(None));
        assert_eq!(matched, vec![35]);
    }

    #[test]
    fn match_by_product_board_and_chassis_from_fs() {
        let devices = test_data();
        let sysfs = FakeSysfs::new("dmi");

        let mut profile = amd_display_profile();
        profile.hwd_product_name_pattern = Some("ROG Ally".to_owned());
        profile.board_name_pattern = Some("^RC71L$".to_owned());
        profile.chassis_types = Some(vec!["30".to_owned(), "31".to_owned()]);

        // Missing DMI files must safely return empty instead of panicking.
        assert!(
            data::get_all_devices_of_profile_with_probe(&devices, &profile, &sysfs.probe(None))
                .is_empty()
        );

        std::fs::write(sysfs.dmi_dir.join("product_name"), "ROG Ally RC71L\n").unwrap();
        std::fs::write(sysfs.dmi_dir.join("board_name"), "RC71L\n").unwrap();
        std::fs::write(sysfs.dmi_dir.join("chassis_type"), "30\n").unwrap();

        let matched =
            data::get_all_devices_of_profile_with_probe(&devices, &profile, &sysfs.probe(None));
        assert_eq!(matched, vec![26, 35]);

        // Non-matching chassis_type rejects the profile.
        std::fs::write(sysfs.dmi_dir.join("chassis_type"), "3\n").unwrap();
        assert!(
            data::get_all_devices_of_profile_with_probe(&devices, &profile, &sysfs.probe(None))
                .is_empty()
        );
    }

    #[test]
    fn match_by_gc_versions_from_fs() {
        let devices = test_data();
        let sysfs = FakeSysfs::new("gc");

        let gc_path = sysfs.amdgpu_dir.join("0000:03:00.0/ip_discovery/die/0/GC/0");
        std::fs::create_dir_all(&gc_path).unwrap();
        std::fs::write(gc_path.join("major"), "10\n").unwrap();
        std::fs::write(gc_path.join("minor"), "1\n").unwrap();
        std::fs::write(gc_path.join("revision"), "1\n").unwrap();

        let mut profile = amd_display_profile();
        profile.gc_versions = Some(vec!["10.1.1".to_owned()]);

        let matched =
            data::get_all_devices_of_profile_with_probe(&devices, &profile, &sysfs.probe(None));
        assert_eq!(matched, vec![35]);

        profile.gc_versions = Some(vec!["11.0.0".to_owned()]);
        assert!(
            data::get_all_devices_of_profile_with_probe(&devices, &profile, &sysfs.probe(None))
                .is_empty()
        );
    }

    #[test]
    fn match_by_cpu_and_environment_from_fs() {
        let devices = test_data();
        let sysfs = FakeSysfs::new("cpu-env");

        std::fs::write(
            &sysfs.cpuinfo_path,
            "processor\t: 0\nvendor_id\t: GenuineIntel\ncpu family\t: 6\nmodel\t\t: 154\n",
        )
        .unwrap();
        std::fs::write(&sysfs.cpu_atom_path, "12-19\n").unwrap();

        let mut profile = amd_display_profile();
        profile.cpu_family = Some("6".to_owned());
        profile.cpu_models = Some(vec!["154".to_owned()]);
        profile.cpu_hybrid = Some(true);
        profile.environment_types = Some(vec!["kvm".to_owned()]);

        let matched = data::get_all_devices_of_profile_with_probe(
            &devices,
            &profile,
            &sysfs.probe(Some("kvm")),
        );
        assert_eq!(matched, vec![26, 35]);

        // Non-matching environment rejects the profile.
        assert!(
            data::get_all_devices_of_profile_with_probe(
                &devices,
                &profile,
                &sysfs.probe(Some("none")),
            )
            .is_empty()
        );

        // Non-hybrid CPU file rejects cpu_hybrid = true.
        std::fs::write(&sysfs.cpu_atom_path, "\n").unwrap();
        assert!(
            data::get_all_devices_of_profile_with_probe(
                &devices,
                &profile,
                &sysfs.probe(Some("kvm")),
            )
            .is_empty()
        );
    }
}

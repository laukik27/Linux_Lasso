//! CPU layout from sysfs, and parsing of core lists such as `vcache` or `0-7,16-23`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

pub type CpuSet = BTreeSet<usize>;

/// Size of the kernel's fixed `cpu_set_t`, the most CPUs we can address.
const MAX_CPUS: usize = libc::CPU_SETSIZE as usize;

pub struct Topology {
    pub online: CpuSet,
    /// Named groups of online CPUs, e.g. `ccd0`, `vcache`, `pcores`.
    pub groups: BTreeMap<String, CpuSet>,
    /// L3 domains as (CPUs, size in KiB), ordered by lowest CPU.
    pub l3: Vec<(CpuSet, u64)>,
}

impl Topology {
    pub fn detect() -> Result<Self, String> {
        let root = Path::new("/sys/devices/system/cpu");
        let read = |p: &Path| fs::read_to_string(p).ok();
        let online = read(&root.join("online"))
            .ok_or("cannot read /sys/devices/system/cpu/online")
            .and_then(|s| parse_list(&s).map_err(|_| "cannot parse the online CPU list"))?;

        let mut l3: Vec<(CpuSet, u64)> = Vec::new();
        for cpu in &online {
            if l3.iter().any(|(cpus, _)| cpus.contains(cpu)) {
                continue;
            }
            let dir = root.join(format!("cpu{cpu}/cache/index3"));
            let cpus = read(&dir.join("shared_cpu_list")).and_then(|s| parse_list(&s).ok());
            let size = read(&dir.join("size"))
                .and_then(|s| s.trim().trim_end_matches('K').parse::<u64>().ok());
            if let (Some(cpus), Some(size)) = (cpus, size) {
                l3.push((cpus, size));
            }
        }

        // Intel hybrid CPUs expose their core types as separate PMU devices.
        let core_type = |name: &str| {
            read(Path::new(&format!("/sys/devices/{name}/cpus"))).and_then(|s| parse_list(&s).ok())
        };
        Ok(Self::build(
            online,
            l3,
            core_type("cpu_core"),
            core_type("cpu_atom"),
        ))
    }

    fn build(
        online: CpuSet,
        l3: Vec<(CpuSet, u64)>,
        pcores: Option<CpuSet>,
        ecores: Option<CpuSet>,
    ) -> Self {
        let mut groups = BTreeMap::from([("all".to_string(), online.clone())]);
        if l3.len() > 1 {
            for (i, (cpus, _)) in l3.iter().enumerate() {
                groups.insert(format!("ccd{i}"), cpus.clone());
            }
            // V-Cache shows up as some L3 domains being larger than the rest.
            let max = l3.iter().map(|d| d.1).max().unwrap_or(0);
            if l3.iter().any(|d| d.1 < max) {
                let cpus = l3.iter().filter(|d| d.1 == max).flat_map(|d| &d.0);
                groups.insert("vcache".to_string(), cpus.copied().collect());
            }
        }
        if let (Some(p), Some(e)) = (pcores, ecores) {
            groups.insert("pcores".to_string(), p);
            groups.insert("ecores".to_string(), e);
        }
        Self { online, groups, l3 }
    }

    /// Resolves a comma-separated mix of group names, CPUs and CPU ranges.
    pub fn resolve(&self, spec: &str) -> Result<CpuSet, String> {
        let mut cpus = CpuSet::new();
        for part in spec.split(',').map(str::trim) {
            match self.groups.get(&part.to_ascii_lowercase()) {
                Some(group) => cpus.extend(group),
                None => cpus.extend(parse_list(part).map_err(|e| {
                    let names: Vec<_> = self.groups.keys().map(String::as_str).collect();
                    format!("{e} (groups on this machine: {})", names.join(", "))
                })?),
            }
        }
        let missing: CpuSet = cpus.difference(&self.online).copied().collect();
        if !missing.is_empty() {
            return Err(format!(
                "CPU {} is not online (online: {})",
                format_list(&missing),
                format_list(&self.online)
            ));
        }
        Ok(cpus)
    }
}

/// Parses the kernel's CPU list format, e.g. `0-7,16-23`.
pub fn parse_list(s: &str) -> Result<CpuSet, String> {
    let mut cpus = CpuSet::new();
    for part in s.trim().split(',') {
        let bad = || format!("'{part}' is not a core, range or group");
        let (lo, hi) = part.split_once('-').unwrap_or((part, part));
        let lo: usize = lo.trim().parse().map_err(|_| bad())?;
        let hi: usize = hi.trim().parse().map_err(|_| bad())?;
        if lo > hi || hi >= MAX_CPUS {
            return Err(bad());
        }
        cpus.extend(lo..=hi);
    }
    Ok(cpus)
}

pub fn format_list(cpus: &CpuSet) -> String {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for &cpu in cpus {
        match ranges.last_mut() {
            Some((_, hi)) if *hi + 1 == cpu => *hi = cpu,
            _ => ranges.push((cpu, cpu)),
        }
    }
    let parts: Vec<_> = ranges
        .iter()
        .map(|&(lo, hi)| {
            if lo == hi {
                lo.to_string()
            } else {
                format!("{lo}-{hi}")
            }
        })
        .collect();
    parts.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn x3d() -> Topology {
        let set = |s| parse_list(s).unwrap();
        let l3 = vec![(set("0-7,16-23"), 98304), (set("8-15,24-31"), 32768)];
        Topology::build(set("0-31"), l3, None, None)
    }

    #[test]
    fn list_round_trips() {
        for s in ["0", "0-7,16-23", "1,3,5-6"] {
            assert_eq!(format_list(&parse_list(s).unwrap()), s);
        }
    }

    #[test]
    fn rejects_bad_lists() {
        for s in ["", "a", "3-1", "1,,2", "-1", "0-99999999999"] {
            assert!(parse_list(s).is_err(), "{s:?} should be rejected");
        }
    }

    #[test]
    fn resolves_groups() {
        let t = x3d();
        assert_eq!(format_list(&t.resolve("vcache").unwrap()), "0-7,16-23");
        assert_eq!(format_list(&t.resolve("CCD1, 0").unwrap()), "0,8-15,24-31");
        assert!(t.resolve("ecores").is_err());
        assert!(t.resolve("40").is_err());
    }

    #[test]
    fn equal_l3_domains_have_no_vcache() {
        let set = |s| parse_list(s).unwrap();
        let l3 = vec![(set("0-3"), 32768), (set("4-7"), 32768)];
        let t = Topology::build(set("0-7"), l3, None, None);
        assert!(!t.groups.contains_key("vcache"));
        assert!(t.groups.contains_key("ccd1"));
    }
}

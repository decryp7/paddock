//! What the person chose to measure, and what the agent is asked for because of it.

use dyno_core::bench::disk::{budget_gb_up, refusal};
use dyno_core::bench::estimate::{estimate_run, EstimateRequest, Estimates};
use dyno_core::bench::gpu::GpuAdapter;
use dyno_core::bench::{cpu, BenchKind, BenchPhase, BenchRun, DiskFolder, KindResult, DISK_DEFAULT_MIB};
use dyno_core::disk::volume::{Volume, VolumeLocation};
use dyno_core::protocol::Request;
use gpui::number::{Region, Thousand};

/// What a run is made of, without choosing each part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Preset {
    Quick,
    Full,
    Sustained,
    Custom,
}

impl Preset {
    pub const ALL: [Self; 4] = [Self::Quick, Self::Full, Self::Sustained, Self::Custom];

    pub fn title(self) -> &'static str {
        match self {
            Self::Quick => "Quick",
            Self::Full => "Full",
            Self::Sustained => "Sustained processor",
            Self::Custom => "Custom",
        }
    }

    pub fn says(self) -> &'static str {
        match self {
            Self::Quick => "Processor, memory and the system drive with a small test file",
            Self::Full => "Everything, on the drives you choose, with a 1 GB test file",
            Self::Sustained => "Runs every core flat out for minutes to show throttling",
            Self::Custom => "Choose the kinds, the drives and the sizes yourself",
        }
    }
}

/// What a kind measures.
pub(super) fn measures(kind: BenchKind) -> &'static str {
    match kind {
        BenchKind::Cpu => "Integer, sorting, float and vector work on one core and on all of them",
        BenchKind::Memory => "Bandwidth (STREAM-style) and latency from the caches to main memory",
        BenchKind::Disk => "Reads and writes on a scratch file on each chosen drive, removed afterwards",
        BenchKind::Gpu => "Compute, memory copy, fill rate and geometry on the graphics adapter",
    }
}

/// The write past the fast cache of a drive. It wears the drive, so the person says yes to the amount.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LongWrite {
    pub gib: u32,
    pub sure: bool,
}

/// The drive that a result names. `volumes`: the drives that are there now, when they are known.
///
/// # Errors
/// No drive can be chosen, in words.
pub(super) fn drive_named<'a>(volumes: Option<&'a [Volume]>, name: &str) -> Result<&'a Volume, String> {
    let Some(volumes) = volumes else {
        return Err("Which drives are there is not known. Dyno looks again; try it once more in a moment.".into());
    };
    let mut named = volumes.iter().filter(|v| v.name == name);
    match (named.next(), named.next()) {
        (Some(volume), None) => Ok(volume),
        (Some(_), Some(_)) => Err(format!(
            "More than one drive is called {name}. Choose the drive above and run the test again."
        )),
        (None, _) => Err(format!("{name} is not there any more. Connect it and try again.")),
    }
}

/// A graphics adapter with its name, because the number alone may be another one's in the next list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Adapter {
    pub index: u32,
    pub name: String,
}

impl From<&GpuAdapter> for Adapter {
    fn from(a: &GpuAdapter) -> Self {
        Self {
            index: a.index,
            name: a.name.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Picked {
    pub preset: Preset,
    /// The kinds of [`Preset::Custom`].
    pub own: Vec<BenchKind>,
    /// The ids of the drives.
    pub drives: Vec<String>,
    pub network: bool,
    /// None is the one that the agent prefers.
    pub adapter: Option<Adapter>,
    pub mib: u32,
    pub minutes: u32,
    pub long_write: Option<LongWrite>,
}

impl Default for Picked {
    fn default() -> Self {
        Self {
            preset: Preset::Quick,
            own: vec![BenchKind::Cpu, BenchKind::Memory],
            drives: Vec::new(),
            network: false,
            adapter: None,
            mib: DISK_DEFAULT_MIB,
            minutes: cpu::DEFAULT_SUSTAINED_MINUTES,
            long_write: None,
        }
    }
}

/// The amounts of a long write that are offered.
pub(super) fn amounts(estimates: &Estimates) -> impl Iterator<Item = u32> + '_ {
    let most = estimates.sustained_write_max_gib;
    estimates.sustained_write.iter().map(|w| w.gib).filter(move |gib| *gib <= most)
}

fn turn<T: PartialEq>(list: &mut Vec<T>, item: T) {
    match list.iter().position(|x| *x == item) {
        Some(at) => drop(list.remove(at)),
        None => list.push(item),
    }
}

impl Picked {
    /// In the order of the page.
    pub fn kinds(&self) -> Vec<BenchKind> {
        match self.preset {
            Preset::Quick => vec![BenchKind::Cpu, BenchKind::Memory, BenchKind::Disk],
            Preset::Full => BenchKind::ALL.to_vec(),
            Preset::Sustained => vec![BenchKind::Cpu],
            Preset::Custom => BenchKind::ALL.into_iter().filter(|k| self.own.contains(k)).collect(),
        }
    }

    fn has(&self, kind: BenchKind) -> bool {
        self.kinds().contains(&kind)
    }

    /// Whether the person chooses the drives. The quick run takes the system's.
    pub fn picks_drives(&self) -> bool {
        self.preset != Preset::Quick && self.has(BenchKind::Disk)
    }

    pub fn picks_adapter(&self) -> bool {
        self.has(BenchKind::Gpu)
    }

    pub fn turn_kind(&mut self, kind: BenchKind) {
        turn(&mut self.own, kind);
    }

    pub fn turn_drive(&mut self, id: &str) {
        turn(&mut self.drives, id.to_owned());
    }

    /// Without network drives none of them stays chosen.
    pub fn turn_network(&mut self, volumes: &[Volume]) {
        self.network = !self.network;
        let network = self.network;
        self.drives
            .retain(|id| volumes.iter().any(|v| v.id == *id && refusal(v, network).is_none()));
    }

    /// The system's drive is chosen from the start, so that nobody has to guess which one is meant. A drive that is gone is not chosen in
    /// secret.
    pub fn volumes_came(&mut self, volumes: &[Volume]) {
        self.drives.retain(|id| volumes.iter().any(|v| v.id == *id));
        if self.drives.is_empty() {
            self.drives.extend(system_volume(volumes).map(|v| v.id.clone()));
        }
    }

    /// An adapter that is not in the list any more is not chosen in secret.
    pub fn adapters_came(&mut self, adapters: &[GpuAdapter]) {
        self.adapter = self.adapter.take().filter(|chosen| adapters.iter().any(|a| *chosen == a.into()));
    }

    /// None where the drives are not the person's choice.
    fn long_write(&self) -> Option<LongWrite> {
        self.long_write.filter(|_| self.picks_drives())
    }

    fn mib(&self, estimates: &Estimates) -> Option<u32> {
        match self.preset {
            Preset::Quick => Some(estimates.quick_mib),
            Preset::Full => Some(DISK_DEFAULT_MIB),
            Preset::Custom => Some(self.mib),
            Preset::Sustained => None,
        }
    }

    fn minutes(&self) -> Option<u32> {
        (self.preset == Preset::Sustained).then_some(self.minutes)
    }

    /// Why nothing can start like this. `volumes`: whether the agent could name any drive.
    pub fn blocked(&self, volumes: bool) -> Option<String> {
        if self.kinds().is_empty() {
            return Some("Choose what to measure.".into());
        }
        if self.picks_drives() && volumes && self.drives.is_empty() {
            return Some("Choose at least one drive to test.".into());
        }
        let write = self.long_write().filter(|w| !w.sure)?;
        Some(format!("Tick Yes to confirm the {} GB write.", write.gib))
    }

    /// "Takes about 4 minutes. This writes up to 16 GB to Macintosh HD." None while a drive has to be chosen.
    pub fn estimate(&self, estimates: &Estimates, volumes: &[Volume]) -> Option<String> {
        let own_drives = self.picks_drives() && !volumes.is_empty();
        let request = EstimateRequest {
            kinds: self.kinds(),
            disk_mib: self.mib(estimates),
            drives: if own_drives { self.drives.len() as u32 } else { 1 },
            sustained_minutes: self.minutes(),
            sustained_write_gib: self.long_write().map(|w| w.gib),
        };
        let run = estimate_run(estimates, &request)?;
        let takes = format!("Takes {}.", about(run.seconds));
        if run.bytes_per_drive == 0 {
            return Some(takes);
        }
        let first = volumes.iter().find(|v| own_drives && self.drives.first() == Some(&v.id));
        let to = if own_drives && self.drives.len() > 1 {
            format!("each of the {} drives", self.drives.len())
        } else {
            let one = first.or_else(|| system_volume(volumes));
            one.map_or_else(|| "the system drive".into(), |v| v.name.clone())
        };
        Some(format!(
            "{takes} This writes up to {} GB to {to}.",
            budget_gb_up(run.bytes_per_drive)
        ))
    }

    /// What a long write does, before the person says yes.
    pub fn long_write_says(&self, estimates: &Estimates) -> Option<String> {
        let gib = self.long_write()?.gib;
        let drives = self.drives.len().max(1);
        let one = estimates.sustained_write.iter().find(|w| w.gib == gib).map_or(0, |w| w.seconds);
        let (to, wears) = if drives == 1 {
            ("the chosen drive".into(), "the drive")
        } else {
            let all = gib as usize * drives;
            (format!("each of the {drives} chosen drives ({all} GB in all)"), "each drive")
        };
        Some(format!(
            "This writes {gib} GB more to {to} to measure its speed after its fast cache is full, and takes {} more. It adds wear to {wears}. \
             At most {} GB, and never more than a quarter of the free space.",
            about(one * drives as u64),
            estimates.sustained_write_max_gib
        ))
    }

    /// What starts.
    pub fn start(&self, name: Name, estimates: &Estimates) -> Start {
        Start {
            kinds: self.kinds(),
            name,
            mib: self.mib(estimates),
            drives: if self.picks_drives() { self.drives.clone() } else { Vec::new() },
            network: self.network,
            folders: Vec::new(),
            adapter: self.adapter.as_ref().filter(|_| self.picks_adapter()).map(|a| a.index),
            minutes: self.minutes(),
            long_write: self.long_write().map(|w| w.gib),
            on_battery: false,
        }
    }
}

/// What a run is called, and to which change it belongs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Name {
    pub label: String,
    pub change: Option<(String, BenchPhase)>,
}

impl Name {
    pub fn of(label: &str) -> Self {
        let label = label.trim();
        Self {
            label: if label.is_empty() { "Benchmark" } else { label }.to_owned(),
            change: None,
        }
    }

    /// One of the two runs around a change.
    pub fn around(change: &str, phase: BenchPhase) -> Self {
        let change = change.trim();
        Self {
            label: format!("{change} ({})", side(phase).to_lowercase()),
            change: Some((change.to_owned(), phase)),
        }
    }
}

pub(super) fn side(phase: BenchPhase) -> &'static str {
    match phase {
        BenchPhase::Before => "Before",
        BenchPhase::After => "After",
    }
}

/// Whether the first of the two runs around this change is there.
pub(super) fn has_before(runs: &[BenchRun], change: &str) -> bool {
    let change = change.trim();
    let is = |r: &BenchRun| r.group.as_deref() == Some(change) && r.phase == Some(BenchPhase::Before);
    !change.is_empty() && runs.iter().any(is)
}

/// A run that is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Start {
    pub kinds: Vec<BenchKind>,
    pub name: Name,
    /// None is the agent's own size.
    pub mib: Option<u32>,
    /// None of them is the system's drive.
    pub drives: Vec<String>,
    pub network: bool,
    pub folders: Vec<DiskFolder>,
    pub adapter: Option<u32>,
    pub minutes: Option<u32>,
    pub long_write: Option<u32>,
    pub on_battery: bool,
}

impl Start {
    /// The run that this result comes from, as far as the result tells it.
    pub fn like(run: &BenchRun, result: &KindResult, volumes: &[Volume]) -> Self {
        let on = result.device.as_deref().and_then(|name| volumes.iter().find(|v| v.name == name));
        Self {
            kinds: vec![result.kind],
            name: Name::of(&run.label),
            drives: on.map(|v| v.id.clone()).into_iter().collect(),
            network: on.is_some_and(|v| matches!(v.location, VolumeLocation::Network { .. })),
            ..Self::default()
        }
    }

    /// One kind once more.
    pub fn retry(mut self, kind: BenchKind) -> Self {
        self.kinds = vec![kind];
        self.name = Name::of(&format!("{} (retry)", self.name.label));
        self
    }

    /// The disk test once more, in a folder that the person chose on this drive.
    pub fn in_folder(mut self, volume: &str, folder: String) -> Self {
        let last = folder.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or("folder");
        self.name = Name::of(&format!("{} ({last})", self.name.label));
        self.kinds = vec![BenchKind::Disk];
        self.drives = vec![volume.to_owned()];
        self.folders = vec![DiskFolder {
            volume: volume.to_owned(),
            folder,
        }];
        self
    }

    pub fn request(&self) -> Request {
        let (group, phase) = self.name.change.clone().unzip();
        Request::StartBenchmark {
            kinds: self.kinds.clone(),
            label: self.name.label.clone(),
            group,
            phase,
            disk_mib: self.mib,
            allow_battery: self.on_battery,
            disk_volumes: self.drives.clone(),
            allow_network_drives: self.network,
            disk_folders: self.folders.clone(),
            gpu_adapter: self.adapter,
            sustained_minutes: self.minutes,
            sustained_write_gib: self.long_write,
        }
    }
}

/// "about 30 seconds", "about 4 minutes".
pub(super) fn about(seconds: u64) -> String {
    let minutes = (seconds + 30) / 60;
    if seconds < 90 {
        format!("about {} seconds", ((seconds + 5) / 10 * 10).max(10))
    } else {
        format!("about {minutes} minutes")
    }
}

/// The drive with the system on it. The agent decides what is measured; this is only what is chosen at the start.
pub(super) fn system_volume(volumes: &[Volume]) -> Option<&Volume> {
    let at = |mounts: &[&str]| volumes.iter().find(|v| mounts.iter().any(|m| v.mount.eq_ignore_ascii_case(m)));
    at(&["/", "/System/Volumes/Data"]).or_else(|| at(&["c:", "c:\\"]))
}

/// "apfs · internal · 412 GB free · read-only".
pub(super) fn drive_facts(v: &Volume, region: &Region) -> String {
    let place = match v.location {
        VolumeLocation::Internal => "internal",
        VolumeLocation::External { .. } => "external",
        VolumeLocation::Network { .. } => "network",
    };
    let free = v.free.map_or_else(
        || "free space not known".into(),
        |free| format!("{} free", region.size(free, Thousand::Storage)),
    );
    let only = if v.read_only { " · read-only" } else { "" };
    format!("{} · {place} · {free}{only}", v.fs)
}

//! What the person chose to measure, and what the agent is asked for because of it.

use dyno_core::bench::disk::{budget_gb_up, refusal};
use dyno_core::bench::estimate::{estimate_run, EstimateRequest, Estimates};
use dyno_core::bench::gpu::GpuAdapter;
use dyno_core::bench::{cpu, BenchKind, BenchPhase, BenchRun, ChosenDrive, DiskFolder, KindResult, DISK_DEFAULT_MIB};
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

/// A drive that somebody chose, with the identity that it had then. Its id is only the place where it is mounted, and another drive may be there
/// by now, also one of the same name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Drive {
    pub id: String,
    pub name: String,
    /// The agent writes only to the volume with this one.
    pub identity: Option<String>,
}

impl From<&Volume> for Drive {
    fn from(v: &Volume) -> Self {
        Self {
            id: v.id.clone(),
            name: v.name.clone(),
            identity: v.identity.clone(),
        }
    }
}

/// The write past the fast cache of a drive. It wears the drive, so the person says yes to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LongWrite {
    pub gib: u32,
    /// The drives for which the person said yes to this amount. Any others need a yes of their own.
    pub yes: Option<Vec<Drive>>,
}

impl LongWrite {
    pub fn new(gib: u32) -> Self {
        Self { gib, yes: None }
    }

    pub fn is_sure(&self, drives: &[Drive]) -> bool {
        self.yes.as_deref() == Some(drives)
    }
}

const UNKNOWN: No = No::Unknown("Which drives are there is not known.");

/// Why nothing may start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum No {
    /// Something has to be asked for first.
    Unknown(&'static str),
    Because(String),
}

impl No {
    /// Beside a list that has a button to ask again.
    pub fn with_a_button(self) -> String {
        self.with("Press Try again above.")
    }

    /// Where the page asks again by itself.
    pub fn asked_again(self) -> String {
        self.with("Dyno looks again; try it once more in a moment.")
    }

    fn with(self, next: &str) -> String {
        match self {
            Self::Unknown(what) => format!("{what} {next}"),
            Self::Because(why) => why,
        }
    }
}

impl<T: Into<String>> From<T> for No {
    fn from(why: T) -> Self {
        Self::Because(why.into())
    }
}

/// The drive that a result is of. `volumes`: the drives that are there now, when they are known. A drive that has another name or place now is
/// found by its identity. Two network drives can be folders of one share, with one identity, so there the name counts too.
///
/// # Errors
/// It isn't there, or the result doesn't say which one it was, in words.
pub(super) fn drive_of<'a>(volumes: Option<&'a [Volume]>, result: &KindResult) -> Result<&'a Volume, No> {
    let (Some(name), Some(identity)) = (&result.device, &result.drive) else {
        return Err("The result doesn't say for sure which drive it was. Choose the drive above and run the test again.".into());
    };
    let same = |v: &&Volume| v.identity.as_ref() == Some(identity);
    let volumes = volumes.ok_or(UNKNOWN)?.iter().filter(same);
    let named = volumes.clone().find(|v| v.name == *name);
    named
        .or_else(|| volumes.clone().find(|v| !matches!(v.location, VolumeLocation::Network { .. })))
        .ok_or_else(|| format!("{name} is not there any more. Connect it and try again.").into())
}

/// The drive that somebody chose, as it is now.
///
/// # Errors
/// It isn't there, or nothing may be written to it, in words.
fn still_there<'a>(volumes: Option<&'a [Volume]>, drive: &Drive, network: bool) -> Result<&'a Volume, No> {
    let volumes = volumes.ok_or(UNKNOWN)?;
    let Drive { id, name, identity } = drive;
    let volume = volumes
        .iter()
        .find(|v| v.id == *id)
        .ok_or_else(|| format!("{name} is not there any more. Connect it and try again."))?;
    if volume.identity != *identity {
        return Err(format!(
            // now: the drives are of the agent that answers, or nothing starts.
            "Where {name} was, there is another drive now: {}. Choose the drive above and run the test again.",
            volume.name
        )
        .into());
    }
    refusal(volume, network).map_or(Ok(volume), |why| Err(why.into()))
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
    /// None until the drives are known for the first time.
    pub drives: Option<Vec<Drive>>,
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
            drives: None,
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

    pub fn chosen(&self) -> &[Drive] {
        self.drives.as_deref().unwrap_or_default()
    }

    pub fn has_drive(&self, volume: &Volume) -> bool {
        self.chosen().contains(&volume.into())
    }

    pub fn turn_drive(&mut self, volume: &Volume) {
        turn(self.drives.get_or_insert_default(), volume.into());
    }

    /// Without network drives none of them stays chosen.
    pub fn turn_network(&mut self, volumes: &[Volume]) {
        self.network = !self.network;
        let network = self.network;
        self.keep(volumes, |v| refusal(v, network).is_none());
    }

    fn keep(&mut self, volumes: &[Volume], stays: impl Fn(&Volume) -> bool) {
        if let Some(drives) = &mut self.drives {
            drives.retain(|drive| volumes.iter().any(|v| *drive == v.into() && stays(v)));
        }
    }

    /// The system's drive is chosen from the start, so that nobody has to guess which one is meant. A drive that is gone is not chosen any
    /// more, and no other takes its place.
    pub fn volumes_came(&mut self, volumes: &[Volume]) {
        if self.drives.is_none() && !volumes.is_empty() {
            self.drives = Some(system_volume(volumes).map(Drive::from).into_iter().collect());
        }
        self.keep(volumes, |_| true);
    }

    /// Yes or no to the long write on the drives that are chosen now.
    pub fn turn_yes(&mut self) {
        let drives = self.chosen().to_vec();
        if let Some(write) = &mut self.long_write {
            write.yes = if write.is_sure(&drives) { None } else { Some(drives) };
        }
    }

    pub fn is_sure(&self) -> bool {
        self.long_write.as_ref().is_some_and(|w| w.is_sure(self.chosen()))
    }

    /// An adapter that is not in the list any more is not chosen in secret.
    pub fn adapters_came(&mut self, adapters: &[GpuAdapter]) {
        self.adapter = self.adapter.take().filter(|chosen| adapters.iter().any(|a| *chosen == a.into()));
    }

    /// None where the drives are not the person's choice.
    fn long_write(&self) -> Option<&LongWrite> {
        self.long_write.as_ref().filter(|_| self.picks_drives())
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

    /// "Takes about 4 minutes. This writes up to 16 GB to Macintosh HD." None while a drive has to be chosen.
    pub fn estimate(&self, estimates: &Estimates, volumes: Option<&[Volume]>) -> Option<String> {
        if self.picks_drives() && volumes.is_none() {
            return None;
        }
        let volumes = volumes.unwrap_or_default();
        let drives = self.chosen();
        let own_drives = self.picks_drives() && !volumes.is_empty();
        let request = EstimateRequest {
            kinds: self.kinds(),
            disk_mib: self.mib(estimates),
            drives: if own_drives { drives.len() as u32 } else { 1 },
            sustained_minutes: self.minutes(),
            sustained_write_gib: self.long_write().map(|w| w.gib),
        };
        let run = estimate_run(estimates, &request)?;
        let takes = format!("Takes {}.", about(run.seconds));
        if run.bytes_per_drive == 0 {
            return Some(takes);
        }
        let to = match drives {
            [one] if own_drives => one.name.clone(),
            [_, _, ..] if own_drives => format!("each of the {} drives", drives.len()),
            _ => system_volume(volumes).map_or_else(|| "the system drive".into(), |v| v.name.clone()),
        };
        Some(format!(
            "{takes} This writes up to {} GB to {to}.",
            budget_gb_up(run.bytes_per_drive)
        ))
    }

    /// What a long write does, before the person says yes.
    pub fn long_write_says(&self, estimates: &Estimates) -> Option<String> {
        let gib = self.long_write()?.gib;
        let drives = self.chosen().len().max(1);
        let one = estimates.sustained_write.iter().find(|w| w.gib == gib).map_or(0, |w| w.seconds);
        let (to, wears) = if self.chosen().is_empty() {
            ("the system drive".into(), "the drive")
        } else if drives == 1 {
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

    /// What starts. `volumes`: the drives that are there now, when they are known.
    pub fn start(&self, name: Name, estimates: &Estimates, volumes: Option<&[Volume]>) -> Start {
        let none_is_named = volumes.is_some_and(<[Volume]>::is_empty);
        Start {
            kinds: self.kinds(),
            name,
            mib: self.mib(estimates),
            on: if self.picks_drives() && !none_is_named {
                On::Drives(self.chosen().to_vec())
            } else {
                On::System
            },
            network: self.network,
            folders: Vec::new(),
            adapter: self.adapter.clone().filter(|_| self.picks_adapter()),
            minutes: self.minutes(),
            long_write: self.long_write().cloned(),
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

/// Where a disk test writes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) enum On {
    /// The drive with the system on it, because the run says so or the system names no drive at all. The agent finds it.
    #[default]
    System,
    Drives(Vec<Drive>),
}

/// A run that is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Start {
    pub kinds: Vec<BenchKind>,
    pub name: Name,
    /// None is the agent's own size.
    pub mib: Option<u32>,
    pub on: On,
    pub network: bool,
    pub folders: Vec<DiskFolder>,
    pub adapter: Option<Adapter>,
    pub minutes: Option<u32>,
    pub long_write: Option<LongWrite>,
    pub on_battery: bool,
}

impl Start {
    /// One kind of a run once more. `last`: how that run was started, when this program did it. A disk test writes to the drive that its
    /// result names, or nowhere.
    ///
    /// # Errors
    /// That drive can't be found, in words.
    pub fn again(last: Option<&Self>, run: &BenchRun, result: &KindResult, volumes: Option<&[Volume]>) -> Result<Self, No> {
        let mut start = last.cloned().unwrap_or_else(|| Self {
            name: Name::of(&run.label),
            ..Self::default()
        });
        start.kinds = vec![result.kind];
        // Each yes was for that run.
        (start.on_battery, start.long_write) = (false, None);
        if result.kind == BenchKind::Disk {
            let volume = drive_of(volumes, result)?;
            start.folders.retain(|f| f.volume == volume.id);
            start.network = matches!(volume.location, VolumeLocation::Network { .. });
            start.on = On::Drives(vec![volume.into()]);
        }
        Ok(start)
    }

    /// Under a name that says it is the second time.
    pub fn retried(mut self) -> Self {
        self.name = Name::of(&format!("{} (retry)", self.name.label));
        self
    }

    /// In a folder that the person chose on its drive.
    pub fn in_folder(mut self, folder: String) -> Self {
        let last = folder.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or("folder");
        self.name = Name::of(&format!("{} ({last})", self.name.label));
        if let On::Drives(drives) = &self.on {
            let on = |drive: &Drive| DiskFolder {
                volume: drive.id.clone(),
                folder: folder.clone(),
            };
            self.folders = drives.iter().map(on).collect();
        }
        self
    }

    /// The drives that the disk test writes to, each with the identity that it had when it was chosen, and each of them still there.
    /// None of them is the system's drive.
    fn drives(&self, volumes: Option<&[Volume]>) -> Result<Vec<ChosenDrive>, No> {
        if !self.kinds.contains(&BenchKind::Disk) {
            return Ok(Vec::new());
        }
        let drives = match &self.on {
            On::System => &[][..],
            On::Drives(drives) => {
                // Why they can't be chosen comes before that they aren't.
                volumes.ok_or(UNKNOWN)?;
                if drives.is_empty() {
                    return Err("Choose at least one drive to test.".into());
                }
                drives
            }
        };
        if let Some(write) = self.long_write.as_ref().filter(|w| !w.is_sure(drives)) {
            return Err(format!("Tick Yes to confirm the {} GB write.", write.gib).into());
        }
        let chosen = |d: &Drive| ChosenDrive {
            volume: d.id.clone(),
            identity: d.identity.clone(),
        };
        let there = drives.iter().map(|d| still_there(volumes, d, self.network).map(|_| chosen(d)));
        there.collect()
    }

    /// The only way to ask the agent for a run, for every button that starts one. A benchmark writes gigabytes, so it names each drive that
    /// was chosen, and a long write needs the yes for exactly these drives and this amount.
    ///
    /// # Errors
    /// Why nothing may start, in words. Another drive never takes the place of the chosen one.
    pub fn request(&self, volumes: Option<&[Volume]>, adapters: Result<&[GpuAdapter], No>) -> Result<Request, No> {
        if self.kinds.is_empty() {
            return Err("Choose what to measure.".into());
        }
        let disk_volumes = self.drives(volumes)?;
        let adapter = self.adapter.as_ref().filter(|_| self.kinds.contains(&BenchKind::Gpu));
        if let Some(adapter) = adapter {
            if !adapters?.iter().any(|a| *adapter == a.into()) {
                let name = &adapter.name;
                return Err(format!("The graphics adapter {name} is not in the list. Choose one above and run the test again.").into());
            }
        }
        let (group, phase) = self.name.change.clone().unzip();
        Ok(Request::StartBenchmark {
            kinds: self.kinds.clone(),
            label: self.name.label.clone(),
            group,
            phase,
            disk_mib: self.mib,
            allow_battery: self.on_battery,
            disk_volumes,
            allow_network_drives: self.network,
            disk_folders: self.folders.clone(),
            gpu_adapter: adapter.map(|a| a.index),
            sustained_minutes: self.minutes,
            sustained_write_gib: self.long_write.as_ref().map(|w| w.gib),
        })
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

mod abi;

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

use abi::Plain;
use virtax_machine::{Bytes, HostFile};

pub const CONTROL: &str = "/dev/virtax-control";
pub const MEMORY: &str = "/dev/virtax-memory";
pub const STORAGE: &str = "/dev/virtax-storage";
pub const PAGE: u64 = 4096;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a name of the host module is 1 to 63 bytes without a zero byte: {0:?}")]
pub struct BadName(String);

macro_rules! name {
    ($($name:ident),*) => {$(
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub struct $name(String);

        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }

            fn encode(&self) -> abi::Name {
                let mut encoded = [0; abi::NAME_SIZE];
                encoded[..self.0.len()].copy_from_slice(self.0.as_bytes());
                encoded
            }
        }

        impl TryFrom<String> for $name {
            type Error = BadName;

            fn try_from(name: String) -> Result<Self, BadName> {
                match name.len() {
                    1..abi::NAME_SIZE if !name.as_bytes().contains(&0) => Ok(Self(name)),
                    _ => Err(BadName(name)),
                }
            }
        }

        impl TryFrom<&str> for $name {
            type Error = BadName;

            fn try_from(name: &str) -> Result<Self, BadName> {
                Self::try_from(name.to_owned())
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    )*};
}

name!(MemoryLayerName, RegionName, MemoryName);

fn decoded(encoded: &abi::Name) -> String {
    let end = encoded
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(encoded.len());
    String::from_utf8_lossy(&encoded[..end]).into_owned()
}

fn unknown(failure: u32) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("the host module answered an unknown failure {failure}"),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Under {
    Provided(MemoryLayerName),
    Shared(MemoryLayerName),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chain {
    pub under: Vec<Under>,
    pub own: MemoryLayerName,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region {
    pub name: RegionName,
    pub size: Bytes,
    pub chain: Chain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pages {
    pub from: Bytes,
    pub size: Bytes,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("no such layer of memory")]
pub struct NoSuchLayer {
    pub layer: MemoryLayerName,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("no such region")]
pub struct NoSuchRegion {
    pub region: RegionName,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a layer of memory has this name already")]
pub struct LayerExists {
    pub layer: MemoryLayerName,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("only a shared layer can be written out")]
pub struct NotShared {
    pub layer: MemoryLayerName,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("regions still have the layer under them")]
pub struct LayerInUse {
    pub layer: MemoryLayerName,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a vmm still has the memory the region is part of")]
pub struct RegionInUse {
    pub region: RegionName,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("no such memory")]
pub struct NoSuchMemory {
    pub memory: MemoryName,
}

#[derive(Debug, thiserror::Error)]
pub enum Error<F> {
    #[error(transparent)]
    Failed(F),
    #[error("the host module refused: {0}")]
    Host(#[from] io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExportFailure {
    #[error(transparent)]
    NoSuchLayer(NoSuchLayer),
    #[error(transparent)]
    NotShared(NotShared),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the layer's pages are not all there yet")]
pub struct LayerIncomplete {
    pub layer: MemoryLayerName,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CreateFailure {
    #[error(transparent)]
    NoSuchLayer(NoSuchLayer),
    #[error(transparent)]
    LayerIncomplete(LayerIncomplete),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RemoveFailure {
    #[error(transparent)]
    NoSuchRegion(NoSuchRegion),
    #[error(transparent)]
    RegionInUse(RegionInUse),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ForgetFailure {
    #[error(transparent)]
    NoSuchLayer(NoSuchLayer),
    #[error(transparent)]
    LayerInUse(LayerInUse),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OutgoingFailure {
    #[error(transparent)]
    NoSuchLayer(NoSuchLayer),
    #[error(transparent)]
    NotShared(NotShared),
}

#[derive(Debug, thiserror::Error)]
pub enum Unencodable {
    #[error(transparent)]
    Name(#[from] BadName),
    #[error("a path of the host module is under 4096 bytes: {0}")]
    Path(HostFile),
    #[error("a region has at most 15 layers under it")]
    Deep,
}

fn path(file: &HostFile) -> Result<abi::Path, Unencodable> {
    let bytes = file.as_path().as_os_str().as_encoded_bytes();
    let mut encoded = [0; abi::PATH_SIZE];
    match bytes.len() {
        1..abi::PATH_SIZE if !bytes.contains(&0) => {
            encoded[..bytes.len()].copy_from_slice(bytes);
            Ok(encoded)
        }
        _ => Err(Unencodable::Path(file.clone())),
    }
}

fn region(encoded: &abi::Region) -> io::Result<Region> {
    let depth = usize::try_from(encoded.depth).map_err(|_| io::ErrorKind::InvalidData)?;
    let (own, under) = encoded
        .chain
        .get(..depth)
        .and_then(<[abi::Layer]>::split_last)
        .ok_or(io::ErrorKind::InvalidData)?;
    let under = under
        .iter()
        .map(|layer| match layer.is {
            abi::OWN => Err(io::Error::from(io::ErrorKind::InvalidData)),
            abi::PROVIDED => Ok(Under::Provided(MemoryLayerName(decoded(&layer.name)))),
            abi::SHARED => Ok(Under::Shared(MemoryLayerName(decoded(&layer.name)))),
            _ => Err(io::Error::from(io::ErrorKind::InvalidData)),
        })
        .collect::<io::Result<_>>()?;
    Ok(Region {
        name: RegionName(decoded(&encoded.name)),
        size: Bytes(encoded.size),
        chain: Chain {
            under,
            own: MemoryLayerName(decoded(&own.name)),
        },
    })
}

fn pages(runs: &[abi::Pages]) -> Vec<Pages> {
    runs.iter()
        .map(|run| Pages {
            from: Bytes(run.from),
            size: Bytes(run.size),
        })
        .collect()
}

enum Listed<F> {
    Runs(Vec<Pages>),
    Failed(F),
}

fn listed<F>(
    mut ask: impl FnMut(&mut [abi::Pages]) -> io::Result<Result<u64, F>>,
) -> io::Result<Listed<F>> {
    let mut capacity = 64;
    loop {
        let mut runs = vec![abi::Pages::default(); capacity];
        let count = match ask(&mut runs)? {
            Ok(count) => usize::try_from(count).map_err(|_| io::ErrorKind::InvalidData)?,
            Err(failure) => return Ok(Listed::Failed(failure)),
        };
        if count <= capacity {
            runs.truncate(count);
            return Ok(Listed::Runs(pages(&runs)));
        }
        capacity = count + count / 8 + 1;
    }
}

fn counted(answer: nix::Result<i32>, count: u64) -> io::Result<u64> {
    match answer {
        Ok(_) | Err(nix::errno::Errno::ENOSPC) => Ok(count),
        Err(other) => Err(other.into()),
    }
}

pub struct Control(File);

impl Control {
    pub fn open() -> io::Result<Self> {
        Self::open_at(Path::new(CONTROL))
    }

    pub fn open_at(device: &Path) -> io::Result<Self> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .open(device)
            .map(Self)
    }

    pub fn import(
        &self,
        layer: &MemoryLayerName,
        from: &HostFile,
    ) -> Result<Result<MemoryLayerName, LayerExists>, Error<Unencodable>> {
        let mut argument = abi::Import::zeroed();
        argument.layer = layer.encode();
        argument.from = path(from).map_err(Error::Failed)?;
        // SAFETY: the argument is the struct this ioctl takes, and lives through the call.
        unsafe { abi::import(self.0.as_raw_fd(), &mut *argument) }.map_err(io::Error::from)?;
        Ok(match argument.failure {
            abi::NONE => Ok(layer.clone()),
            abi::LAYER_EXISTS => Err(LayerExists {
                layer: layer.clone(),
            }),
            other => return Err(unknown(other).into()),
        })
    }

    pub fn create(
        &self,
        size: Bytes,
        over: &[MemoryLayerName],
    ) -> Result<Result<Region, CreateFailure>, Error<Unencodable>> {
        let mut argument = abi::Create::zeroed();
        if over.len() >= abi::MOST_LAYERS {
            return Err(Error::Failed(Unencodable::Deep));
        }
        argument.size = size.0;
        argument.depth = u32::try_from(over.len()).map_err(|_| Error::Failed(Unencodable::Deep))?;
        for (slot, layer) in argument.over.iter_mut().zip(over) {
            *slot = layer.encode();
        }
        // SAFETY: the argument is the struct this ioctl takes, and lives through the call.
        unsafe { abi::create(self.0.as_raw_fd(), &mut *argument) }.map_err(io::Error::from)?;
        Ok(match argument.failure {
            abi::NONE => Ok(region(&argument.region)?),
            abi::NO_SUCH_LAYER => Err(CreateFailure::NoSuchLayer(NoSuchLayer {
                layer: MemoryLayerName(decoded(&argument.missing)),
            })),
            abi::LAYER_INCOMPLETE => Err(CreateFailure::LayerIncomplete(LayerIncomplete {
                layer: MemoryLayerName(decoded(&argument.missing)),
            })),
            other => return Err(unknown(other).into()),
        })
    }

    pub fn export(
        &self,
        layer: &MemoryLayerName,
        to: &HostFile,
    ) -> Result<Result<MemoryLayerName, ExportFailure>, Error<Unencodable>> {
        let mut argument = abi::Export::zeroed();
        argument.layer = layer.encode();
        argument.to = path(to).map_err(Error::Failed)?;
        // SAFETY: the argument is the struct this ioctl takes, and lives through the call.
        unsafe { abi::export(self.0.as_raw_fd(), &mut *argument) }.map_err(io::Error::from)?;
        let layer = layer.clone();
        Ok(match argument.failure {
            abi::NONE => Ok(layer),
            abi::NOT_SHARED => Err(ExportFailure::NotShared(NotShared { layer })),
            abi::NO_SUCH_LAYER => Err(ExportFailure::NoSuchLayer(NoSuchLayer { layer })),
            other => return Err(unknown(other).into()),
        })
    }

    pub fn map(
        &self,
        region: &RegionName,
        into: &MemoryName,
        at: Bytes,
    ) -> io::Result<Result<RegionName, NoSuchRegion>> {
        let mut argument = abi::Map::zeroed();
        argument.region = region.encode();
        argument.into = into.encode();
        argument.at = at.0;
        // SAFETY: the argument is the struct this ioctl takes, and lives through the call.
        unsafe { abi::map(self.0.as_raw_fd(), &mut *argument) }?;
        Ok(match argument.failure {
            abi::NONE => Ok(region.clone()),
            abi::NO_SUCH_REGION => Err(NoSuchRegion {
                region: region.clone(),
            }),
            other => return Err(unknown(other)),
        })
    }

    pub fn freeze(&self, region: &RegionName) -> io::Result<Result<Region, NoSuchRegion>> {
        let mut argument = abi::Freeze::zeroed();
        argument.region.name = region.encode();
        // SAFETY: the argument is the struct this ioctl takes, and lives through the call.
        unsafe { abi::freeze(self.0.as_raw_fd(), &mut *argument) }?;
        Ok(match argument.failure {
            abi::NONE => Ok(self::region(&argument.region)?),
            abi::NO_SUCH_REGION => Err(NoSuchRegion {
                region: region.clone(),
            }),
            other => return Err(unknown(other)),
        })
    }

    pub fn written(
        &self,
        region: &RegionName,
        size: Bytes,
    ) -> io::Result<Result<Vec<Pages>, NoSuchRegion>> {
        let capacity = usize::try_from(size.0.div_ceil(PAGE).div_ceil(2) + 1)
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        let mut runs = vec![abi::Pages::default(); capacity];
        let mut argument = abi::Written::zeroed();
        argument.region = region.encode();
        argument.runs = runs.as_mut_ptr().addr() as u64;
        argument.capacity = capacity as u64;
        // SAFETY: the argument is the struct this ioctl takes and points at runs, which has room for capacity runs; both live through the call.
        unsafe { abi::written(self.0.as_raw_fd(), &mut *argument) }?;
        match argument.failure {
            abi::NONE => {}
            abi::NO_SUCH_REGION => {
                return Ok(Err(NoSuchRegion {
                    region: region.clone(),
                }));
            }
            other => return Err(unknown(other)),
        }
        runs.truncate(usize::try_from(argument.count).map_err(|_| io::ErrorKind::InvalidData)?);
        Ok(Ok(pages(&runs)))
    }

    pub fn receive(
        &self,
        layer: &MemoryLayerName,
        size: Bytes,
    ) -> io::Result<Result<MemoryLayerName, LayerExists>> {
        let mut argument = abi::Receive::zeroed();
        argument.layer = layer.encode();
        argument.size = size.0;
        // SAFETY: the argument is the struct this ioctl takes, and lives through the call.
        unsafe { abi::receive(self.0.as_raw_fd(), &mut *argument) }?;
        Ok(match argument.failure {
            abi::NONE => Ok(layer.clone()),
            abi::LAYER_EXISTS => Err(LayerExists {
                layer: layer.clone(),
            }),
            other => return Err(unknown(other)),
        })
    }

    pub fn holds(&self, layer: &MemoryLayerName) -> io::Result<Result<Vec<Pages>, NoSuchLayer>> {
        let answer = listed(|runs| {
            let mut argument = abi::Holds::zeroed();
            argument.layer = layer.encode();
            argument.runs = runs.as_mut_ptr().addr() as u64;
            argument.capacity = runs.len() as u64;
            // SAFETY: the argument is the struct this ioctl takes and points at runs, which has room for capacity runs; both live through the call.
            let answer = unsafe { abi::holds(self.0.as_raw_fd(), &mut *argument) };
            let count = counted(answer, argument.count)?;
            match argument.failure {
                abi::NONE => Ok(Ok(count)),
                abi::NO_SUCH_LAYER => Ok(Err(NoSuchLayer {
                    layer: layer.clone(),
                })),
                other => Err(unknown(other)),
            }
        })?;
        Ok(match answer {
            Listed::Runs(runs) => Ok(runs),
            Listed::Failed(failure) => Err(failure),
        })
    }

    pub fn remove(&self, region: &RegionName) -> io::Result<Result<RegionName, RemoveFailure>> {
        let mut argument = abi::Remove::zeroed();
        argument.region = region.encode();
        // SAFETY: the argument is the struct this ioctl takes, and lives through the call.
        unsafe { abi::remove(self.0.as_raw_fd(), &mut *argument) }?;
        let region = region.clone();
        Ok(match argument.failure {
            abi::NONE => Ok(region),
            abi::NO_SUCH_REGION => Err(RemoveFailure::NoSuchRegion(NoSuchRegion { region })),
            abi::REGION_IN_USE => Err(RemoveFailure::RegionInUse(RegionInUse { region })),
            other => return Err(unknown(other)),
        })
    }

    pub fn forget(
        &self,
        layer: &MemoryLayerName,
    ) -> io::Result<Result<MemoryLayerName, ForgetFailure>> {
        let mut argument = abi::Forget::zeroed();
        argument.layer = layer.encode();
        // SAFETY: the argument is the struct this ioctl takes, and lives through the call.
        unsafe { abi::forget(self.0.as_raw_fd(), &mut *argument) }?;
        let layer = layer.clone();
        Ok(match argument.failure {
            abi::NONE => Ok(layer),
            abi::NO_SUCH_LAYER => Err(ForgetFailure::NoSuchLayer(NoSuchLayer { layer })),
            abi::LAYER_IN_USE => Err(ForgetFailure::LayerInUse(LayerInUse { layer })),
            other => return Err(unknown(other)),
        })
    }
}

pub struct Storage {
    device: PathBuf,
}

impl Storage {
    pub fn open() -> io::Result<Self> {
        Self::open_at(Path::new(STORAGE))
    }

    pub fn open_at(device: &Path) -> io::Result<Self> {
        Self::device(device)?;
        Ok(Self {
            device: device.to_path_buf(),
        })
    }

    fn device(device: &Path) -> io::Result<File> {
        OpenOptions::new().read(true).write(true).open(device)
    }

    fn bind(
        &self,
        layer: &MemoryLayerName,
        how: unsafe fn(i32, *mut abi::Open) -> nix::Result<i32>,
    ) -> io::Result<(File, Box<abi::Open>)> {
        let file = Self::device(&self.device)?;
        let mut argument = abi::Open::zeroed();
        argument.layer = layer.encode();
        // SAFETY: how is one of the storage device's open ioctls, which take this struct; it lives through the call.
        unsafe { how(file.as_raw_fd(), &mut *argument) }?;
        Ok((file, argument))
    }

    pub fn outgoing(
        &self,
        layer: &MemoryLayerName,
    ) -> io::Result<Result<Outgoing, OutgoingFailure>> {
        let (file, argument) = self.bind(layer, abi::outgoing)?;
        let layer = layer.clone();
        Ok(match argument.failure {
            abi::NONE => Ok(Outgoing { file, layer }),
            abi::NO_SUCH_LAYER => Err(OutgoingFailure::NoSuchLayer(NoSuchLayer { layer })),
            abi::NOT_SHARED => Err(OutgoingFailure::NotShared(NotShared { layer })),
            other => return Err(unknown(other)),
        })
    }

    pub fn incoming(&self, layer: &MemoryLayerName) -> io::Result<Result<Incoming, NoSuchLayer>> {
        let (file, argument) = self.bind(layer, abi::incoming)?;
        Ok(match argument.failure {
            abi::NONE => Ok(Incoming {
                file,
                layer: layer.clone(),
                size: Bytes(argument.size),
            }),
            abi::NO_SUCH_LAYER => Err(NoSuchLayer {
                layer: layer.clone(),
            }),
            other => return Err(unknown(other)),
        })
    }
}

pub struct Outgoing {
    file: File,
    layer: MemoryLayerName,
}

impl Outgoing {
    pub fn layer(&self) -> &MemoryLayerName {
        &self.layer
    }

    pub fn pages(&self) -> io::Result<Vec<Pages>> {
        let answer = listed(|runs| {
            let mut argument = abi::Runs {
                runs: runs.as_mut_ptr().addr() as u64,
                capacity: runs.len() as u64,
                count: 0,
            };
            // SAFETY: the argument is the struct this ioctl takes and points at runs, which has room for capacity runs; both live through the call.
            let answer = unsafe { abi::pages(self.file.as_raw_fd(), &raw mut argument) };
            counted(answer, argument.count).map(Ok::<u64, std::convert::Infallible>)
        })?;
        match answer {
            Listed::Runs(runs) => Ok(runs),
        }
    }

    pub fn read(&self, from: u64, into: &mut [u8]) -> io::Result<()> {
        self.file.read_exact_at(into, from)
    }
}

pub struct Incoming {
    file: File,
    layer: MemoryLayerName,
    size: Bytes,
}

impl Incoming {
    pub fn layer(&self) -> &MemoryLayerName {
        &self.layer
    }

    pub fn size(&self) -> u64 {
        self.size.0
    }

    pub fn write(&self, from: u64, data: &[u8]) -> io::Result<()> {
        self.file.write_all_at(data, from)
    }

    pub fn finish(self) -> io::Result<()> {
        // SAFETY: finish takes no argument.
        unsafe { abi::finish(self.file.as_raw_fd()) }?;
        Ok(())
    }
}

pub struct Memory {
    file: File,
    size: Bytes,
}

impl Memory {
    pub fn take(memory: &MemoryName) -> io::Result<Result<Self, NoSuchMemory>> {
        Self::take_at(Path::new(MEMORY), memory)
    }

    pub fn take_at(device: &Path, memory: &MemoryName) -> io::Result<Result<Self, NoSuchMemory>> {
        let file = OpenOptions::new().read(true).write(true).open(device)?;
        let mut argument = abi::Take::zeroed();
        argument.memory = memory.encode();
        // SAFETY: the argument is the struct this ioctl takes, and lives through the call.
        unsafe { abi::take(file.as_raw_fd(), &mut *argument) }?;
        Ok(match argument.failure {
            abi::NONE => Ok(Self {
                file,
                size: Bytes(argument.size),
            }),
            abi::NO_SUCH_MEMORY => Err(NoSuchMemory {
                memory: memory.clone(),
            }),
            other => return Err(unknown(other)),
        })
    }

    pub fn size(&self) -> Bytes {
        self.size
    }

    pub fn file(&self) -> &File {
        &self.file
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_module_is_built_from_the_c_and_the_zig() {
        let module = std::fs::read(concat!(env!("OUT_DIR"), "/module/virtax_host.ko")).unwrap();
        assert!(module.starts_with(b"\x7fELF"));
        for wanted in [
            &b"license=GPL"[..],
            b"vermagic=",
            b"virtax-control",
            b"virtax-memory",
            b"virtax-storage",
        ] {
            assert!(module.windows(wanted.len()).any(|window| window == wanted));
        }
    }

    #[test]
    fn names_are_short_and_have_no_zero_byte() {
        assert!(MemoryLayerName::try_from("base").is_ok());
        assert!(MemoryLayerName::try_from("").is_err());
        assert!(MemoryLayerName::try_from("a\0b").is_err());
        assert!(MemoryLayerName::try_from("x".repeat(64)).is_err());
        let name = RegionName::try_from("x".repeat(63)).unwrap();
        assert_eq!(RegionName(decoded(&name.encode())), name);
    }

    #[test]
    fn the_arguments_have_the_sizes_the_module_reads() {
        assert_eq!(size_of::<abi::Layer>(), 72);
        assert_eq!(size_of::<abi::Region>(), 80 + 16 * 72);
        assert_eq!(size_of::<abi::Import>(), 64 + 4096 + 8);
        assert_eq!(
            size_of::<abi::Create>(),
            16 + 16 * 64 + 64 + size_of::<abi::Region>()
        );
        assert_eq!(size_of::<abi::Map>(), 64 + 64 + 8 + 8);
        assert_eq!(size_of::<abi::Written>(), 64 + 24 + 8);
        assert_eq!(size_of::<abi::Take>(), 64 + 16);
        assert_eq!(size_of::<abi::Receive>(), 64 + 16);
        assert_eq!(size_of::<abi::Holds>(), 64 + 24 + 8);
        assert_eq!(size_of::<abi::Remove>(), 64 + 8);
        assert_eq!(size_of::<abi::Forget>(), 64 + 8);
        assert_eq!(size_of::<abi::Open>(), 64 + 16);
        assert_eq!(size_of::<abi::Runs>(), 24);
    }
}

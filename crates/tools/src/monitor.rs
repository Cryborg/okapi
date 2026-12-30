//! What the dashboard and the monitor show of the system, read off the
//! interface's thread: the mounted volumes and their space, the memory and
//! the applications holding it, the processor, the disks, what each
//! application uses, the system. [`Sampler`] runs one thread that reads what
//! is due and sends [`Sample`]s; nothing here waits on a
//! filesystem that stopped answering, nor makes its caller wait.

#[cfg(feature = "disk-health")]
mod by_disk;
mod memory;
mod processor;
mod round;
mod sampler;
mod schedule;
mod system;
mod usage;
mod volumes;

#[cfg(feature = "disk-health")]
pub(crate) use by_disk::volumes_by_disk;
pub use memory::{
    ApplicationMemory, ApplicationName, ApplicationUse, Applications, MemoryReading, ProcessUse,
    ProcessesReading,
};
pub use okapi_platform::{MemoryStatus, Space};
pub use processor::ProcessorReading;
pub use sampler::{Command, Sample, Sampler, Unavailable};
pub use schedule::Source;
pub use system::SystemReading;
pub use usage::{DisksReading, Throughput};
pub use volumes::{Volume, VolumeKind, VolumeName, VolumeSpace, nearly_full};

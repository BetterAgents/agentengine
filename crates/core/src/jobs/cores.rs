//! How many fast cores this computer has.
//!
//! The parts of one step wait for each other, so the slowest core that takes part decides how long it takes. A core
//! made to save power, or the second thread of a core that is busy, makes the step longer and not shorter.

/// The threads of a [`Team`](super::Team) for the whole program.
pub(super) fn team() -> usize {
    let available = std::thread::available_parallelism().map_or(1, |n| n.get());
    size(fast(), available, std::env::var("RAYON_NUM_THREADS").ok().as_deref())
}

/// The other work of a frame wants cores too, also on a computer with many.
const MOST: usize = 8;

/// A third of the fast cores stays free for the sound, the drawing and other programs. A step waits for the last of its
/// threads, so one that finds no core free costs more than it does. Measured with 1,000 boxes on six fast cores: beside
/// two busy threads four took 0.41 ms and six 0.59 ms, and alone 0.41 ms and 0.35 ms.
///
/// A small computer has less to spare. With up to 4 processors the drawing, the sound and the system fill the others.
fn part(fast: usize, available: usize) -> usize {
    match available {
        0..=4 => 1,
        5..=8 => 2,
        _ => fast - fast / 3,
    }
}

fn size(fast: Option<usize>, available: usize, asked: Option<&str>) -> usize {
    // Without an answer from the system suppose that two threads share each core, as on most desktop processors.
    let fast = fast.filter(|&n| n > 0).unwrap_or(available / 2);
    // 0 leaves the choice to the program, as in Rayon.
    let asked = asked.and_then(|text| text.trim().parse().ok()).filter(|&n| n > 0).unwrap_or(MOST);
    part(fast, available).min(available).min(asked).clamp(1, MOST)
}

#[cfg(target_os = "macos")]
fn fast() -> Option<usize> {
    let mut number = [0; 8];
    let mut size = number.len();
    // SAFETY: the name ends with 0. The system writes at most `size` bytes and then says how many.
    #[allow(unsafe_code)]
    let failed = unsafe {
        let name = c"hw.perflevel0.physicalcpu".as_ptr();
        libc::sysctlbyname(name, number.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0)
    };
    // An Intel Mac does not know the name.
    (failed == 0).then(|| mac(number.get(..size)?)).flatten()
}
#[cfg(target_os = "linux")]
fn fast() -> Option<usize> {
    linux(&processors(std::path::Path::new("/sys/devices/system/cpu")))
}
#[cfg(windows)]
fn fast() -> Option<usize> {
    use windows_sys::Win32::System::SystemInformation::{GetLogicalProcessorInformationEx, RelationProcessorCore};

    let mut size = 0;
    // SAFETY: without room it only says how many bytes it needs. Then it gets that much, aligned as its records are.
    #[allow(unsafe_code)]
    unsafe {
        GetLogicalProcessorInformationEx(RelationProcessorCore, std::ptr::null_mut(), &mut size);
        let mut room = vec![0u64; (size as usize).div_ceil(8)];
        if GetLogicalProcessorInformationEx(RelationProcessorCore, room.as_mut_ptr().cast(), &mut size) == 0 {
            return None;
        }
        let bytes: Vec<u8> = room.into_iter().flat_map(u64::to_ne_bytes).collect();
        windows(bytes.get(..size as usize)?)
    }
}
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn fast() -> Option<usize> {
    None
}

/// The number that `sysctl` has written, in 4 or in 8 bytes.
#[cfg(any(target_os = "macos", test))]
fn mac(bytes: &[u8]) -> Option<usize> {
    let number = match bytes.len() {
        4 => i32::from_ne_bytes(bytes.try_into().ok()?).into(),
        _ => i64::from_ne_bytes(bytes.try_into().ok()?),
    };
    usize::try_from(number).ok()
}

/// What Linux tells of one logical processor.
#[cfg(any(target_os = "linux", test))]
struct Processor {
    /// All logical processors of its core, such as `0,8`.
    core: String,
    /// How fast it is beside the fastest, which has 1024. Not every system tells.
    capacity: Option<u32>,
}

#[cfg(any(target_os = "linux", test))]
fn processors(folder: &std::path::Path) -> Vec<Processor> {
    let read = |path| std::fs::read_to_string(path).ok().map(|text| text.trim().to_owned());
    let mut all = Vec::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        // Others in this folder are `cpufreq` and `cpuidle`. One that is switched off has no topology.
        let name = entry.file_name();
        let number = name.to_str().and_then(|name| name.strip_prefix("cpu"));
        if number.is_some_and(|number| number.parse::<u32>().is_ok())
            && let Some(core) = read(entry.path().join("topology/thread_siblings_list"))
        {
            let capacity = read(entry.path().join("cpu_capacity")).and_then(|text| text.parse().ok());
            all.push(Processor { core, capacity });
        }
    }
    all
}

/// The cores of the fastest kind, or all where the system knows no kinds.
#[cfg(any(target_os = "linux", test))]
fn linux(all: &[Processor]) -> Option<usize> {
    let most = all.iter().filter_map(|one| one.capacity).max().unwrap_or(0);
    // The best cores of one kind may run a few hundredths faster than the others.
    let fast = all.iter().filter(|one| one.capacity.unwrap_or(0) * 10 >= most * 9);
    let cores: std::collections::BTreeSet<_> = fast.map(|one| &one.core).collect();
    (!cores.is_empty()).then_some(cores.len())
}

/// Reads the records of `GetLogicalProcessorInformationEx`, one for each core. They start with the kind and the size
/// of the record, 4 bytes each. A byte of flags follows, and then the class: a higher one is faster.
#[cfg(any(windows, test))]
fn windows(mut bytes: &[u8]) -> Option<usize> {
    const CORE: u32 = 0;
    let mut classes = Vec::new();
    while let Some((kind, rest)) = bytes.split_first_chunk() {
        let size = u32::from_ne_bytes(*rest.first_chunk()?) as usize;
        if u32::from_ne_bytes(*kind) == CORE {
            classes.push(*bytes.get(..size)?.get(9)?);
        }
        bytes = bytes.get(size.max(8)..)?;
    }
    let best = classes.iter().max()?;
    Some(classes.iter().filter(|class| *class == best).count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_team_leaves_fast_cores_free_and_has_no_more_than_the_program_may_use() {
        for (fast, available, asked, threads) in [
            (Some(6), 18, None, 4),
            (Some(4), 8, None, 2),
            (Some(16), 32, None, 8),
            (Some(4), 6, None, 2),
            (Some(6), 12, None, 4),
            (Some(8), 16, None, 6),
            (Some(4), 4, None, 1),
            (Some(8), 2, None, 1),
            (Some(8), 16, Some("1"), 1),
            (Some(8), 16, Some("2"), 2),
            (Some(8), 16, Some("32"), 6),
            (Some(8), 16, Some("0"), 6),
            (Some(4), 8, Some("many"), 2),
            (None, 12, None, 4),
            (None, 1, None, 1),
            (Some(0), 12, None, 4),
        ] {
            assert_eq!(size(fast, available, asked), threads, "{fast:?} fast of {available}, asked for {asked:?}");
        }
        assert!((1..=MOST).contains(&team()));
    }

    #[test]
    fn a_mac_answers_in_four_or_eight_bytes() {
        assert_eq!(mac(&6i32.to_ne_bytes()), Some(6));
        assert_eq!(mac(&12i64.to_ne_bytes()), Some(12));
        assert_eq!([&[][..], &[1, 0], &(-1i32).to_ne_bytes()].map(mac), [None; 3]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn this_mac_tells_its_fast_cores() {
        let all = std::thread::available_parallelism().unwrap().get();
        // An Intel Mac, also a pretended one, knows no fast cores.
        assert!(fast().map_or(cfg!(target_arch = "x86_64"), |fast| (1..=all).contains(&fast)));
    }

    #[test]
    fn linux_counts_cores_and_not_their_threads() {
        let count = |all: &[(&str, Option<u32>)]| {
            linux(&all.iter().map(|&(core, capacity)| Processor { core: core.into(), capacity }).collect::<Vec<_>>())
        };
        // Four cores with two threads each, on a system that knows no kinds.
        assert_eq!(count(&["0,4", "1,5", "2,6", "3,7", "0,4", "1,5", "2,6", "3,7"].map(|core| (core, None))), Some(4));
        // Two fast cores with two threads each, one of them a little faster, beside four slow ones.
        let mut all = vec![("0-1", Some(1024)), ("0-1", Some(1024)), ("2-3", Some(990)), ("2-3", Some(990))];
        all.extend(["4", "5", "6", "7"].map(|core| (core, Some(620))));
        assert_eq!(count(&all), Some(2));
        // Four slow cores before four fast ones, as on many ARM computers.
        let all =
            ["0", "1", "2", "3", "4", "5", "6", "7"].map(|core| (core, Some(if core < "4" { 414 } else { 1024 })));
        assert_eq!(count(&all), Some(4));
        assert_eq!(count(&[]), None);
    }

    #[test]
    fn linux_is_read_from_its_folder() {
        let folder = std::env::temp_dir().join(format!("agentengine-cores-{}", std::process::id()));
        let write = |path: &str, text: &str| {
            let path = folder.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        for (cpu, core, capacity) in [(0, "0,2", "1024"), (2, "0,2", "1024"), (10, "10", "446")] {
            write(&format!("cpu{cpu}/topology/thread_siblings_list"), &format!("{core}\n"));
            write(&format!("cpu{cpu}/cpu_capacity"), &format!("{capacity}\n"));
        }
        // Switched off, and no processor.
        write("cpu3/online", "0\n");
        write("cpufreq/boost", "1\n");
        let all = processors(&folder);
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!((all.len(), linux(&all)), (3, Some(1)));
        assert_eq!(linux(&processors(&folder)), None);
    }

    #[test]
    fn windows_counts_the_cores_of_the_highest_class() {
        let record = |kind: u32, class: u8, size: usize| {
            let mut bytes = vec![0; size];
            bytes[..4].copy_from_slice(&kind.to_ne_bytes());
            bytes[4..8].copy_from_slice(&(size as u32).to_ne_bytes());
            bytes[9] = class;
            bytes
        };
        // A core has 48 bytes, or 16 more for each further group of processors.
        let mixed = [record(0, 1, 48), record(0, 0, 48), record(0, 1, 64), record(3, 7, 48), record(0, 0, 48)].concat();
        assert_eq!(windows(&mixed), Some(2));
        assert_eq!(windows(&record(0, 0, 48).repeat(6)), Some(6));
        // Cut off, empty, or with a size that leads nowhere.
        assert_eq!([&mixed[..60], &[], &[0; 48]].map(windows), [None; 3]);
    }
}

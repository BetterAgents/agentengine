//! The mods of a room. The host puts their list before the first state, and a guest with other files reads no further.
use super::{Wire, malformed};
use agentengine_core::{Fault, Result};
use agentengine_net::take;
use std::path::Path;

/// With the longest names and versions so many still leave place for the largest first state.
const MOST: usize = 256;
/// So many names or differences are shown at once.
const SHOWN: usize = 6;
/// So many names at most stand in the order to choose. They come from the host.
const ORDER: usize = 32;
/// Stands before each mod: it has files, which both sides need, or code, which runs at the host, or both. A guest refuses
/// any other.
const FILES: u8 = 1;
const CODE: u8 = 2;

/// One mod of a side, in the order in which they apply.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Shared {
    pub name: String,
    pub version: String,
    /// Of its files.
    pub digest: [u8; 32],
    /// Whether it has files.
    pub files: bool,
    /// Whether it has code that its player has allowed.
    pub code: bool,
}

pub(super) fn write(list: &[Shared], out: &mut Vec<u8>) -> Result {
    (list.len() as u16).write(out)?;
    for one in list {
        ((u8::from(one.files) * FILES) | (u8::from(one.code) * CODE)).write(out)?;
        for text in [&one.name, &one.version] {
            (text.len() as u8).write(out)?;
            out.extend_from_slice(text.as_bytes());
        }
        out.extend_from_slice(&one.digest);
    }
    Ok(())
}

pub(super) fn read(bytes: &mut &[u8]) -> Result<Vec<Shared>> {
    let count = usize::from(u16::read(bytes)?);
    if !(1..=MOST).contains(&count) {
        return Err(malformed());
    }
    let mut list = Vec::new();
    for _ in 0..count {
        let has = u8::read(bytes)?;
        if !(FILES..=FILES | CODE).contains(&has) {
            return Err(malformed());
        }
        let (name, version) = (word(bytes, 64, b"-_")?, word(bytes, 128, b".-+")?);
        let mut digest = [0; 32];
        digest.copy_from_slice(take(bytes, 32)?);
        list.push(Shared { name, version, digest, files: has & FILES != 0, code: has & CODE != 0 });
    }
    Ok(list)
}

/// It is shown to the player, so it has nothing but letters, digits and these.
fn word(bytes: &mut &[u8], most: usize, others: &[u8]) -> Result<String> {
    let count = usize::from(u8::read(bytes)?);
    let text = take(bytes, count)?;
    if !(1..=most).contains(&count) || !text.iter().all(|c| c.is_ascii_alphanumeric() || others.contains(c)) {
        return Err(malformed());
    }
    Ok(String::from_utf8_lossy(text).into_owned())
}

fn some(all: &[String], most: usize) -> String {
    let shown = all[..all.len().min(most)].join(", ");
    if all.len() > most { format!("{shown} and {} more", all.len() - most) } else { shown }
}

fn quoted<'a>(all: impl Iterator<Item = &'a Shared>) -> Vec<String> {
    all.map(|one| format!("`{}`", one.name)).collect()
}

/// Whether both have the same files in the same order. Code alone does not count. `folder` is where the mods of this
/// player lie.
pub(super) fn compare(host: &[Shared], own: &[Shared], folder: &Path) -> Result {
    let [host, own] = [host, own].map(|list| list.iter().filter(|one| one.files).collect::<Vec<_>>());
    let (mut other, mut wanted, mut replaces) = (Vec::new(), Vec::new(), false);
    for Shared { name, version, digest, .. } in host.iter().copied() {
        let known = own.iter().find(|one| one.name == *name);
        other.push(match known {
            None => format!("`{name}` {version} is not on here"),
            Some(one) if one.version != *version => format!("`{name}` is {} here and {version} there", one.version),
            Some(one) if one.digest != *digest => format!("`{name}` {version} has other files"),
            Some(_) => continue,
        });
        wanted.push(format!("`{name}`"));
        replaces |= known.is_some();
    }
    let only_here = own.iter().filter(|one| !host.iter().any(|there| there.name == one.name));
    other.extend(only_here.map(|one| format!("`{}` {} is on only here", one.name, one.version)));
    if other.is_empty() {
        let mut places = own.iter().zip(&host).enumerate();
        other.push(match places.find(|(_, (here, there))| here.name != there.name) {
            Some((at, (here, there))) => {
                format!("the order differs at place {}: `{}` is here and `{}` there", at + 1, here.name, there.name)
            }
            None if host.len() == own.len() => return Ok(()),
            // The host has named one twice.
            None => return Err(malformed()),
        });
    }
    let names = some(&host.iter().map(|one| one.name.clone()).collect::<Vec<_>>(), ORDER);
    let fix = if !cfg!(feature = "mods") {
        "this build of the game takes no mods, so join a host without them or use a build that takes them".into()
    } else {
        let mut first = String::new();
        if !wanted.is_empty() {
            let place = if replaces { " in place of your own" } else { "" };
            // A player has neither a folder of a mod nor `assets`.
            let copies = if cfg!(feature = "packaged") {
                ""
            } else {
                "remove other copies and folders of them, also beside `assets`, "
            };
            let wanted = some(&wanted, ORDER);
            first = format!(
                "ask the host for its .mod files of {wanted}, put them into {}{place}, {copies}",
                folder.display()
            );
        }
        format!(
            "{first}switch on just these in this order: {names}. Then start the game again and ask for a new invitation"
        )
    };
    Err(Fault::new(format!("the host plays with other mods: {}", some(&other, SHOWN))).fix(fix))
}

/// What a host reads about its mods.
pub(super) fn for_host(list: &[Shared]) -> Result<Option<String>> {
    if list.len() > MOST {
        return Err(Fault::new(format!("a room has at most {MOST} mods, and {} are on", list.len()))
            .fix("switch some of them off and start the game again"));
    }
    let names = quoted(list.iter().filter(|one| one.files));
    Ok((!names.is_empty()).then(|| format!("Guests need the same files of {}.", some(&names, SHOWN))))
}

/// What a guest reads about the mods of the host.
pub(super) fn for_guest(list: &[Shared]) -> Option<String> {
    let names = quoted(list.iter().filter(|one| one.code));
    (!names.is_empty()).then(|| {
        let names = some(&names, SHOWN);
        format!("The host's mods {names} run code on the host's computer. None of it runs on yours.")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(name: &str, version: &str, digest: u8) -> Shared {
        Shared { name: name.into(), version: version.into(), digest: [digest; 32], files: true, code: false }
    }
    fn bytes(list: &[Shared]) -> Vec<u8> {
        let mut out = Vec::new();
        write(list, &mut out).unwrap();
        out
    }

    #[test]
    fn a_list_is_read_whole_or_not_at_all() {
        let list = [
            one("lamps", "1.2.0-a.1+b", 1),
            Shared { files: false, code: true, ..one("d-i_m", "1.0.0", 2) },
            Shared { code: true, ..one("both", "1.0.0", 3) },
        ];
        let sent = bytes(&list);
        assert_eq!(read(&mut sent.as_slice()).unwrap(), list);
        for cut in 0..sent.len() {
            assert!(read(&mut &sent[..cut]).is_err(), "{cut}");
        }
        let longest = one(&"n".repeat(64), &"1".repeat(128), 3);
        let most = bytes(&vec![longest.clone(); MOST]);
        assert_eq!(read(&mut most.as_slice()).unwrap().len(), MOST);
        assert!(most.len() < 60 << 10, "{}", most.len());
        assert!(for_host(&vec![longest.clone(); MOST + 1]).is_err());
        for wrong in [
            vec![],
            vec![longest; MOST + 1],
            vec![Shared { files: false, ..one("lamps", "1.0.0", 1) }],
            vec![one("", "1.0.0", 1)],
            vec![one("lamps", "", 1)],
            vec![one("see example.com", "1.0.0", 1)],
            vec![one("lämps", "1.0.0", 1)],
            vec![one("lamps", "1.0.0\n", 1)],
            vec![one(&"n".repeat(65), "1.0.0", 1)],
            vec![one("lamps", &"1".repeat(129), 1)],
        ] {
            assert!(read(&mut bytes(&wrong).as_slice()).is_err(), "{:?}", wrong.first());
        }
        // A list of files alone has the bytes that it always had.
        let mut other = bytes(&[one("lamps", "1.0.0", 1)]);
        let before = [&[1, 0, 1, 5][..], b"lamps", &[5], b"1.0.0", &[1; 32]].concat();
        assert_eq!(other, before);
        for flag in [0, 4, 5, 255] {
            other[2] = flag;
            assert!(read(&mut other.as_slice()).is_err(), "{flag}");
        }
    }

    #[test]
    fn each_difference_is_named() {
        let folder = Path::new("home/mods");
        let host = [one("lamps", "1.2.0", 1), one("dim", "1.1.0", 2), one("fox", "2.0.0", 3)];
        let own = [one("dim", "1.0.0", 2), one("fox", "2.0.0", 4), one("old", "1.0.0", 5)];
        let fault = compare(&host, &own, folder).unwrap_err();
        assert_eq!(
            fault.cause,
            "the host plays with other mods: `lamps` 1.2.0 is not on here, `dim` is 1.0.0 here and 1.1.0 there, \
             `fox` 2.0.0 has other files, `old` 1.0.0 is on only here"
        );
        if cfg!(feature = "mods") {
            let wanted = "of `lamps`, `dim`, `fox`, put them into home/mods in place of your own, ";
            assert!(fault.fix.contains(wanted), "{fault}");
            assert!(fault.fix.contains("switch on just these in this order: lamps, dim, fox."), "{fault}");
            // Whoever lacks them has nothing to replace, and whoever has too many needs none.
            let fix = |own: &[Shared]| compare(&host[..1], own, folder).unwrap_err().fix;
            assert!(fix(&[]).contains("of `lamps`, put them into home/mods, "));
            assert!(fix(&[host[0].clone(), host[1].clone()]).starts_with("switch on just these"));
        } else {
            assert!(fault.fix.contains("takes no mods"));
        }
        let many: Vec<_> = (0..40).map(|n| one(&format!("m{n}"), "1.0.0", 1)).collect();
        let fault = compare(&many, &[], folder).unwrap_err();
        assert!(fault.cause.ends_with("`m5` 1.0.0 is not on here and 34 more"), "{fault}");
        assert_eq!(fault.fix.contains("m31 and 8 more. Then"), cfg!(feature = "mods"), "{fault}");
    }

    #[test]
    fn the_order_counts() {
        let folder = Path::new("mods");
        let [a, b] = [one("a", "1.0.0", 1), one("b", "1.0.0", 2)];
        compare(&[a.clone(), b.clone()], &[a.clone(), b.clone()], folder).unwrap();
        let first: Vec<_> = (0..7).map(|n| one(&format!("m{n}"), "1.0.0", 3)).collect();
        let [host, own] = [[&a, &b], [&b, &a]].map(|last| [&first[..], &last.map(Clone::clone)].concat());
        let fault = compare(&host, &own, folder).unwrap_err();
        assert!(fault.cause.ends_with("the order differs at place 8: `b` is here and `a` there"), "{fault}");
        assert!(!fault.fix.contains("ask the host for its .mod"), "{fault}");
        assert!(compare(&[a.clone(), a.clone()], std::slice::from_ref(&a), folder).is_err());
        assert_eq!(for_host(&[]).unwrap(), None);
        assert_eq!(for_host(&[a]).unwrap().unwrap(), "Guests need the same files of `a`.");
    }

    #[test]
    fn code_alone_needs_nothing_from_a_guest_who_reads_of_it() {
        let folder = Path::new("mods");
        let [a, b] = [one("a", "1.0.0", 1), one("b", "1.0.0", 2)];
        let code = Shared { files: false, code: true, ..one("dim", "1.0.0", 3) };
        let runs = Shared { code: true, ..b.clone() };
        compare(&[a.clone(), code.clone(), runs.clone()], &[a.clone(), b.clone()], folder).unwrap();
        compare(std::slice::from_ref(&code), &[], folder).unwrap();
        // The own code of a guest does not count either.
        compare(&[a.clone(), b], &[code.clone(), a.clone(), runs.clone()], folder).unwrap();
        assert_eq!(for_guest(std::slice::from_ref(&a)), None);
        assert_eq!(for_host(std::slice::from_ref(&code)).unwrap(), None);
        assert_eq!(for_host(&[code.clone(), a]).unwrap().unwrap(), "Guests need the same files of `a`.");
        let line = "The host's mods `dim`, `b` run code on the host's computer. None of it runs on yours.";
        assert_eq!(for_guest(&[code, runs]).unwrap(), line);
    }
}

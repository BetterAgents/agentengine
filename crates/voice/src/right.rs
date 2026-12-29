//! Whether the system lets this program use the microphone, without opening one.
use agentengine_core::{Fault, Result};

/// What the system says about the microphone before its first use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Right {
    /// Nobody has been asked yet. A microphone gives silence until there is an answer.
    Unknown,
    Allowed,
    Denied,
    /// A rule of this computer forbids it. The player may not be able to change that.
    Restricted,
    /// Only the microphone itself can tell, with an error or with silence. So it is on Windows and Linux.
    Untold,
}

impl Right {
    /// This asks nobody and opens nothing.
    pub fn now() -> Self {
        system::now()
    }

    /// Whether capture may begin, or a fault with the place to change a refusal. False is an open question.
    pub fn check(self) -> Result<bool> {
        self.allows(|| ())
    }

    fn allows(self, ask: impl FnOnce()) -> Result<bool> {
        match self {
            Self::Allowed | Self::Untold => Ok(true),
            Self::Unknown => {
                ask();
                Ok(false)
            }
            Self::Denied => Err(Fault::new("the system does not let this program use the microphone").fix(CHANGE)),
            Self::Restricted => Err(Fault::new("a rule of this computer forbids the microphone")
                .fix("ask who manages this computer, or look at the limits of Screen Time")),
        }
    }
}

/// Where a player changes a refusal.
pub(crate) const CHANGE: &str = if cfg!(target_os = "macos") {
    "allow it in the privacy settings (System Settings > Privacy & Security > Microphone) and turn voice on again. A \
     program that was started from a terminal or an editor has the right of that one"
} else if cfg!(windows) {
    "it is probably the privacy settings: allow it there (Settings > Privacy & security > Microphone), also for \
     desktop apps, and turn voice on again"
} else {
    "let this user read the devices in /dev/snd, mostly by the group `audio` and a new login, and turn voice on again. \
     In a sandbox such as Flatpak the game needs access to sound"
};

/// Whether capture may begin. If nobody has been asked, the system asks the player now, and this gives false until
/// there is an answer. It never waits. Call it only after the player wanted to talk.
pub fn allowed() -> Result<bool> {
    Right::now().allows(system::ask)
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod system {
    use super::Right;
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
    use std::sync::atomic::{AtomicBool, Ordering};

    pub fn now() -> Right {
        // SAFETY: a constant of the framework, which is there as long as the program.
        let Some(audio) = (unsafe { AVMediaTypeAudio }) else { return Right::Untold };
        // SAFETY: audio is one of the two media types that this accepts.
        match unsafe { AVCaptureDevice::authorizationStatusForMediaType(audio) } {
            AVAuthorizationStatus::NotDetermined => Right::Unknown,
            AVAuthorizationStatus::Authorized => Right::Allowed,
            AVAuthorizationStatus::Denied => Right::Denied,
            AVAuthorizationStatus::Restricted => Right::Restricted,
            _ => Right::Untold,
        }
    }

    pub fn ask() {
        static ASKING: AtomicBool = AtomicBool::new(false);
        // SAFETY: as above.
        let Some(audio) = (unsafe { AVMediaTypeAudio }) else { return };
        if ASKING.swap(true, Ordering::AcqRel) {
            return;
        }
        // The answer is read with `now`. The handler runs on a thread of the system and holds nothing.
        let answered = RcBlock::new(|_: Bool| ASKING.store(false, Ordering::Release));
        // SAFETY: a valid media type, and the framework keeps its own copy of the block.
        unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(audio, &answered) };
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    pub fn now() -> super::Right {
        super::Right::Untold
    }
    pub fn ask() {}
}

#[test]
fn only_an_open_question_is_asked_and_a_refusal_says_where_to_change_it() {
    let never = || panic!("asked without need");
    assert_eq!(Right::Allowed.allows(never), Ok(true));
    assert_eq!(Right::Untold.allows(never), Ok(true));
    assert!(Right::Denied.allows(never).unwrap_err().fix.contains("Microphone"));
    assert!(Right::Restricted.allows(never).unwrap_err().fix.contains("manages"));
    let mut asked = 0;
    assert_eq!(Right::Unknown.allows(|| asked += 1), Ok(false));
    assert_eq!(asked, 1);
}

#[test]
fn reading_the_right_needs_no_microphone() {
    assert_eq!(Right::now() == Right::Untold, cfg!(not(target_os = "macos")));
}

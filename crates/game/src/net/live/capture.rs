//! Only window events can request capture. Commands, held controls, menu
//! actions, test scripts, joins and replays never come through this path.
use crate::{
    controls::Source,
    voice::{Consent, Cpal, How, Mic, Voice},
};
use agentengine_audio::Tap;
use agentengine_core::{Fault, Result};
use agentengine_platform::{Input, KEY_ESCAPE, KEY_N, KEY_Y};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

/// Report an input failure separately from bad incoming packets. A fresh
/// press can then construct a new source after the user fixes permission.
struct SourceMic {
    input: Box<dyn Mic>,
    failed: SyncSender<Fault>,
}

impl Mic for SourceMic {
    fn device(&self) -> &str {
        self.input.device()
    }
    fn read(&mut self, mono: &mut [f32]) -> Result<usize> {
        self.read_block(mono, false).map(|(count, _)| count)
    }
    fn read_block(&mut self, mono: &mut [f32], missed: bool) -> Result<(usize, bool)> {
        self.input.read_block(mono, missed).inspect_err(|fault| {
            let _ = self.failed.try_send(fault.clone());
        })
    }
    fn close(&mut self) {
        self.input.close();
    }
}

pub(super) struct Capture {
    pub consent: Consent,
    pub fault: Option<Fault>,
    key: Option<u32>,
    open: bool,
    from: Option<fn() -> Result<Box<dyn Mic>>>,
    permission: Option<fn() -> Result<bool>>,
    notice: Option<fn(Consent) -> &'static str>,
    named: Option<String>,
    focused: bool,
    held: bool,
    shown: bool,
    installed: Option<Receiver<Fault>>,
}

impl Capture {
    pub fn new(settings: &crate::Voice) -> Self {
        let (key, fault) = match Source::find(settings.talk) {
            Some(Source::Key(code)) => (Some(code), None),
            _ if settings.talk.is_empty() => (None, None),
            _ => (
                None,
                Some(
                    Fault::new("the talk key is not a keyboard key")
                        .fix("set voice.talk to a key such as v, or leave it empty to listen only"),
                ),
            ),
        };
        Self {
            consent: Consent::Idle,
            fault,
            key,
            open: settings.open,
            from: settings.from,
            permission: settings.permission,
            notice: settings.notice,
            named: None,
            focused: true,
            held: false,
            shown: false,
            installed: None,
        }
    }

    pub fn notice(&self) -> Option<&'static str> {
        let text = match self.consent {
            Consent::Asking if self.open => {
                "Allow automatic voice chat? The host can hear everything sent.\nAfter you press talk, speech will be sent automatically until you leave or switch windows.\nY to allow, N to listen only."
            }
            Consent::Asking => {
                "Allow voice chat? The host can hear everything sent.\nYour microphone sends while you hold talk and for 0.2 seconds afterwards.\nY to allow, N to listen only."
            }
            Consent::Pending => "Waiting for microphone permission. Release the talk key to cancel.",
            Consent::Denied => {
                "Microphone off. You can keep listening.\nCheck microphone access in system settings. Press Esc to dismiss or talk to try again."
            }
            _ => return None,
        };
        Some(self.notice.map(|notice| notice(self.consent)).filter(|s| !s.trim().is_empty()).unwrap_or(text))
    }

    pub fn presented(&mut self) {
        self.shown = self.consent == Consent::Asking;
    }

    pub fn device(&mut self, worker: &Voice, name: Option<String>) {
        self.stop(worker);
        self.named = name;
        self.from = None;
        self.consent = Consent::Idle;
        self.fault = None;
    }

    pub fn stop(&mut self, worker: &Voice) {
        self.held = false;
        self.shown = false;
        self.installed = None;
        worker.input(None, None, How::default());
        if matches!(self.consent, Consent::Asking | Consent::Pending) {
            self.consent = Consent::Idle;
        }
    }

    fn deny(&mut self, fault: Fault) {
        self.consent = Consent::Denied;
        self.fault = Some(fault);
        self.held = false;
    }

    /// This notice is above the menu. Claim just its displayed shortcuts,
    /// using the player's keyboard layout. Talk itself remains a physical key.
    pub fn answer(&mut self, input: &Input) -> bool {
        let Input::Key { label, down: true, repeat: false, .. } = *input else { return false };
        if !self.focused {
            return false;
        }
        match (self.consent, label) {
            (Consent::Asking, KEY_Y) if self.shown => {
                self.consent = if self.held { Consent::Pending } else { Consent::Allowed };
                self.fault = None;
            }
            (Consent::Asking, KEY_N | KEY_ESCAPE) if self.shown => self.deny(
                Fault::new("microphone use was declined")
                    .fix("press the talk key again to allow voice chat in this room"),
            ),
            (Consent::Denied, KEY_ESCAPE) => self.consent = Consent::Idle,
            _ => return false,
        }
        self.shown = false;
        true
    }

    /// Never let a menu swallow release or focus loss. Only a fresh
    /// unconsumed physical key-down may start a new request.
    pub fn event(&mut self, worker: &Voice, input: &Input, used: bool) -> bool {
        if let Input::Focus(focused) = input {
            self.focused = *focused;
        }
        if matches!(input, Input::Focus(false) | Input::Quit) {
            self.stop(worker);
            return false;
        }
        if !self.focused {
            return false;
        }
        let Input::Key { code, down, repeat: false, .. } = *input else { return false };
        if !down && Some(code) == self.key {
            self.held = false;
            if self.consent == Consent::Pending {
                self.consent = Consent::Allowed;
            }
            worker.talk(false);
            return false;
        }
        if !down {
            return false;
        }
        if !used && self.answer(input) {
            return true;
        }
        if Some(code) != self.key || used || self.held {
            return false;
        }
        self.held = true;
        if self.installed.is_some() {
            worker.talk(true);
        } else if self.consent == Consent::Allowed {
            self.consent = Consent::Pending;
        } else {
            self.consent = Consent::Asking;
            self.shown = false;
        }
        false
    }

    /// Poll only the current, still-held request. The source and echo
    /// reference are constructed exactly once, after both permissions.
    pub fn poll(&mut self, worker: &Voice, tap: impl FnOnce() -> Option<Tap>) {
        if let Some(fault) = self.installed.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.stop(worker);
            return self.deny(fault);
        }
        if !self.held || self.consent != Consent::Pending {
            return;
        }
        let permission = self
            .permission
            .map_or_else(|| if self.from.is_some() { Ok(true) } else { platform_permission() }, |check| check());
        match permission {
            Ok(false) => return,
            Err(fault) => return self.deny(fault),
            Ok(true) => {}
        }
        let mic: Box<dyn Mic> = match self.from {
            Some(make) => match make() {
                Ok(mic) => mic,
                Err(fault) => return self.deny(fault),
            },
            None => Box::new(self.named.clone().map_or_else(Cpal::default, Cpal::named)),
        };
        let (failed, receiver) = sync_channel(1);
        self.installed = Some(receiver);
        self.consent = Consent::Allowed;
        worker.input(Some(Box::new(SourceMic { input: mic, failed })), tap(), How { open: self.open });
        worker.talk(true);
    }
}

// Platform checks run only after the player grants this room permission.
// On systems without a preflight API, the device reports access errors.
fn platform_permission() -> Result<bool> {
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::voice::Output;
    use agentengine_platform::KEY_V;
    use agentengine_voice::{Line, Packet, Tone};
    use std::sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    };

    struct Silent;
    impl Line for Silent {
        fn send(&self, _: &Packet) -> bool {
            true
        }
        fn next(&self) -> Option<Packet> {
            None
        }
        fn loss(&self) -> f32 {
            0.
        }
    }
    fn key(code: u32, down: bool) -> Input {
        Input::Key { code, label: code, down, repeat: false }
    }
    fn worker() -> Result<Voice> {
        Voice::start(None, Arc::new(Silent), Box::new(Output::device()), None, How::default())
    }

    #[test]
    fn only_the_printed_shortcut_answers_the_visible_question_before_the_menu() -> Result {
        use agentengine_platform::KEY_Z;
        let worker = worker()?;
        let mut capture = Capture::new(&crate::Voice {
            on: true,
            from: Some(|| panic!("answering alone cannot open input")),
            ..crate::Voice::off()
        });
        let labelled = |code, label, repeat| Input::Key { code, label, down: true, repeat };
        capture.event(&worker, &key(KEY_V, true), false);
        assert!(!capture.answer(&labelled(KEY_Z, KEY_Y, false)));
        capture.presented();
        assert!(!capture.answer(&labelled(KEY_Y, KEY_Z, false)));
        assert!(!capture.answer(&labelled(KEY_Z, KEY_Y, true)));
        assert_eq!(capture.consent, Consent::Asking);
        assert!(capture.answer(&labelled(KEY_Z, KEY_Y, false)));
        assert_eq!(capture.consent, Consent::Pending);
        capture.event(&worker, &key(KEY_V, false), true);
        capture.poll(&worker, || panic!("no tap on release"));
        Ok(())
    }

    #[test]
    fn a_stale_grant_cannot_open_capture_and_focus_loss_cancels_automatic_input() -> Result {
        static STARTS: AtomicU32 = AtomicU32::new(0);
        let worker = worker()?;
        let settings = crate::Voice {
            on: true,
            open: true,
            permission: Some(|| Ok(false)),
            from: Some(|| {
                STARTS.fetch_add(1, Ordering::SeqCst);
                Ok(Box::new(Tone::new(211., 0.25)?))
            }),
            ..crate::Voice::off()
        };
        let mut capture = Capture::new(&settings);
        capture.poll(&worker, || panic!("a join requested an echo reference"));
        capture.event(&worker, &key(KEY_V, true), true);
        assert_eq!(capture.consent, Consent::Idle);
        capture.event(&worker, &key(KEY_V, true), false);
        assert!(!capture.event(&worker, &key(KEY_Y, true), false));
        assert_eq!(capture.consent, Consent::Asking);
        assert!(capture.notice().unwrap().contains("automatically"));
        capture.presented();
        assert!(!capture.event(&worker, &key(KEY_Y, true), true));
        assert!(capture.event(&worker, &key(KEY_Y, true), false));
        capture.poll(&worker, || panic!("permission pending"));
        capture.event(&worker, &key(KEY_V, false), true);
        capture.permission = Some(|| Ok(true));
        capture.poll(&worker, || panic!("key was released"));
        assert_eq!(STARTS.load(Ordering::SeqCst), 0);
        capture.event(&worker, &key(KEY_V, true), false);
        capture.poll(&worker, || None);
        capture.poll(&worker, || panic!("already installed"));
        assert_eq!(STARTS.load(Ordering::SeqCst), 1);
        capture.event(&worker, &Input::Focus(false), true);
        assert!(!capture.held && capture.installed.is_none());
        assert_eq!(worker.state().level, 0.);
        capture.event(&worker, &key(KEY_V, true), false);
        capture.event(&worker, &Input::Focus(true), false);
        capture.poll(&worker, || panic!("focus does not restore capture"));
        assert_eq!(STARTS.load(Ordering::SeqCst), 1);
        Ok(())
    }

    #[test]
    fn denial_and_listen_only_do_not_construct_a_source() -> Result {
        let worker = worker()?;
        let mut settings = crate::Voice {
            on: true,
            from: Some(|| panic!("must not construct input")),
            permission: Some(|| Err(Fault::new("access denied").fix("grant microphone access in system settings"))),
            ..crate::Voice::off()
        };
        let mut capture = Capture::new(&settings);
        for code in [KEY_N, KEY_Y] {
            capture.event(&worker, &key(KEY_V, true), false);
            assert!(capture.notice().is_some());
            capture.presented();
            assert!(capture.event(&worker, &key(code, true), false));
            capture.poll(&worker, || panic!("no tap before permission"));
            assert_eq!(capture.consent, Consent::Denied);
            assert!(capture.fault.is_some());
            capture.event(&worker, &key(KEY_V, false), false);
        }
        settings.talk = "";
        let mut capture = Capture::new(&settings);
        capture.event(&worker, &key(KEY_V, true), false);
        assert_eq!(capture.consent, Consent::Idle);
        assert!(capture.notice().is_none());
        Ok(())
    }
}

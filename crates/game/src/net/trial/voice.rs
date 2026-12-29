//! The steps `speak` and `hears`.
use super::{Multiplayer, NetPlay, PeerId};
use agentengine_core::{Fault, Result};
use serde_json::Value;

/// A generated voice with a pitch of its own for each player, and the talk key with it.
#[cfg(feature = "voice")]
pub(super) fn speak<G: Multiplayer>(room: &mut NetPlay<G>, peer: PeerId, enabled: bool) -> Result {
    let talk = room.peer(peer)?.host.session.settings.voice.talk;
    if enabled {
        let voice = crate::voice::Tone::new(180. + 40. * (peer % 8) as f32, 0.6)?;
        room.speak(peer, Box::new(voice))?.hold(peer, talk)?;
    } else {
        room.release(peer, talk)?;
    }
    Ok(())
}

/// What a player heard of another in the last 200 ms, or a fault if that is not as expected.
#[cfg(feature = "voice")]
pub(super) fn hears<G: Multiplayer>(
    room: &NetPlay<G>,
    peer: PeerId,
    speaker: PeerId,
    not: bool,
) -> Result<(String, Value)> {
    if peer == speaker {
        return Err(Fault::new(format!("peer {peer} never hears itself")).fix("name another player after hears"));
    }
    let tick = room.tick().0;
    let heard = room.heard(peer, speaker)?;
    let audible = heard.level > 0.;
    let world = room.peer(peer)?.game().world();
    let via: Vec<&str> = heard.via.iter().flatten().filter_map(|&door| world?.name(door)).collect();
    let way = match (via.is_empty(), heard.direct) {
        _ if !audible => String::new(),
        (false, _) => format!(" through {}", via.join(" and ")),
        (true, true) => " with nothing between them".into(),
        (true, false) => String::new(),
    };
    let what = format!(
        "{} {speaker}{way}: {} packets sent on and {} arrived in {} ms",
        if audible { "hears" } else { "does not hear" },
        heard.forwarded,
        heard.packets,
        heard.ms
    );
    // Silence is only known after a whole window.
    if audible == not || (not && heard.ms < 200) {
        let fix = if not && audible {
            "look at Multiplayer::hears and settings.voice.range. The end of speech is heard for a while, so step first \
             or give --max 60"
        } else if not {
            "step 12 or more before it, or give --max 60"
        } else if heard.forwarded == 0 {
            "the host sent nothing on. Let the other one speak and step 30, then look at Multiplayer::hears, \
             settings.voice.range and the link of the speaker"
        } else if heard.packets == 0 {
            "the packets are lost or still on the way. Step longer, or look at the link of the listener"
        } else {
            "the packets came without a sound. Step longer, or look at settings.voice.gain and the walls between them"
        };
        return Err(Fault::new(format!("peer {peer} {what}")).fix(fix));
    }
    Ok((
        format!("peer {peer} at tick {tick}  {what}"),
        serde_json::json!({"peer":peer,"tick":tick,"speaker":speaker,"hears":audible,"level":heard.level,"direct":heard.direct,"via":via,
            "packets":heard.packets,"forwarded":heard.forwarded,"ms":heard.ms}),
    ))
}

#[cfg(not(feature = "voice"))]
fn missing() -> Fault {
    Fault::new("this build of the game has no voice")
        .fix("add \"voice\" to the features of agentengine-game and turn on settings.voice.on")
}

#[cfg(not(feature = "voice"))]
pub(super) fn speak<G: Multiplayer>(_: &mut NetPlay<G>, _: PeerId, _: bool) -> Result {
    Err(missing())
}

#[cfg(not(feature = "voice"))]
pub(super) fn hears<G: Multiplayer>(_: &NetPlay<G>, _: PeerId, _: PeerId, _: bool) -> Result<(String, Value)> {
    Err(missing())
}

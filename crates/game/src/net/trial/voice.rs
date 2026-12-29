//! The steps `speak` and `hears`.
use super::{Multiplayer, NetPlay, PeerId};
use agentengine_core::{Fault, Result};
use serde_json::Value;

/// Nobody notices speech with a lower peak than this beside a game, in dB below the loudest.
#[cfg(feature = "voice")]
const FAINT: f32 = -50.;

/// A generated voice with a pitch of its own for each player, and the talk key with it. Without a source there is
/// silence in the automatic mode too, where the key alone ends nothing.
#[cfg(feature = "voice")]
pub(super) fn speak<G: Multiplayer>(room: &mut NetPlay<G>, peer: PeerId, enabled: bool) -> Result {
    let talk = room.peer(peer)?.host.session.settings.voice.talk;
    if enabled {
        let voice = crate::net::voice::trial::Babble::new(110. + 18. * (peer % 8) as f32);
        room.speak(peer, Box::new(voice))?.hold(peer, talk)?;
    } else {
        room.release(peer, talk)?.hush(peer)?;
    }
    Ok(())
}

/// What a player heard of another in the last 200 ms. The inner fault can still change with time, the outer one cannot.
#[cfg(feature = "voice")]
pub(super) fn hears<G: Multiplayer>(
    room: &NetPlay<G>,
    peer: PeerId,
    speaker: PeerId,
    not: bool,
) -> Result<Result<(String, Value)>> {
    if peer == speaker {
        return Err(Fault::new(format!("peer {peer} never hears itself")).fix("name another player after hears"));
    }
    let speech = room.speech(peer, speaker)?;
    if !speech.spoke {
        return Err(Fault::new(format!("peer {speaker} has not spoken, so this says nothing"))
            .fix(format!("give `peer {speaker} speak` before it")));
    }
    let heard = match room.heard(peer, speaker) {
        Ok(heard) => heard,
        Err(fault) => return Ok(Err(fault)),
    };
    let tick = room.tick().0;
    let audible = heard.level > 0.;
    let db = 20. * heard.level.log10();
    let world = room.peer(peer)?.game().world();
    let via: Vec<&str> = heard.via.iter().flatten().filter_map(|&door| world?.name(door)).collect();
    let way = match (via.is_empty(), heard.direct) {
        _ if !audible => String::new(),
        (false, _) => format!(" at {db:.0} dB through {}", via.join(" and ")),
        (true, true) => format!(" at {db:.0} dB with nothing between them"),
        (true, false) => format!(" at {db:.0} dB"),
    };
    let what = format!(
        "{} {speaker}{way}: {} packets sent on and {} arrived in {} ms",
        if audible { "hears" } else { "does not hear" },
        heard.forwarded,
        heard.packets,
        heard.ms
    );
    let problem = if not {
        if speech.speaks && speech.open && heard.forwarded == 0 && !audible {
            // Also for the fifth who speaks: it takes only one of the others to stop.
            Some(
                "the host would send it on: it is still on its way, or four others are louder just now. Look at \
                 Multiplayer::hears and settings.voice.range",
            )
        } else if audible || speech.speaks && (speech.open || heard.forwarded > 0) {
            Some("look at Multiplayer::hears and settings.voice.range. After a change or `speak off` give --max 60")
        } else if !speech.reached || speech.speaks && speech.reaches_ms < 200 {
            // Silence says something only if there was speech to hear, for a whole window.
            Some(
                "the host has not had the speech for 200 ms yet, so silence says nothing. Give --max 60, and more on a \
                 slow link",
            )
        } else if speech.in_flight || heard.forwarded + heard.packets > 0 || heard.ms < 200 {
            Some("the last of it is on the way or was heard just now. Give --max 60, and more on a slow link")
        } else {
            None
        }
    } else if audible {
        None
    } else if heard.forwarded == 0 {
        Some(
            "the host sent nothing on. Give --max 60, then look at Multiplayer::hears, settings.voice.range, \
             settings.voice.gain, the volume of the listener and the link of the speaker. Of more than four who speak \
             at once the quietest are left out",
        )
    } else if heard.packets == 0 {
        Some("the packets are lost or still on the way. Give --max 60, or look at the link of the listener")
    } else {
        Some("the packets came without a sound. Give --max 60, or look at the walls between them")
    };
    if let Some(fix) = problem {
        return Ok(Err(Fault::new(format!("peer {peer} {what}")).fix(fix)));
    }
    let faint = audible && db < FAINT;
    let warning = if faint { "  Warning: too quiet for anybody to notice" } else { "" };
    Ok(Ok((
        format!("peer {peer} at tick {tick}  {what}{warning}"),
        serde_json::json!({"peer":peer,"tick":tick,"speaker":speaker,"hears":audible,"faint":faint,"level":heard.level,
            "db":audible.then_some(db),"direct":heard.direct,"via":via,"packets":heard.packets,
            "forwarded":heard.forwarded,"ms":heard.ms}),
    )))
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
pub(super) fn hears<G: Multiplayer>(_: &NetPlay<G>, _: PeerId, _: PeerId, _: bool) -> Result<Result<(String, Value)>> {
    Err(missing())
}

//! A client-local menu. The engine owns the connection and keeps invitations out of game state.
use agentengine_game::net::{Lobby, LobbyAction as Action, LobbyStage as Stage, PLAYERS, SavedRoom};
use agentengine_game::prelude::*;
use agentengine_game::ui::{Align, Icon};

pub fn draw(ui: &mut Ui, room: &Lobby) -> Option<Action> {
    let mut next = None;
    if matches!(room.stage, Stage::Menu | Stage::Joining) {
        let width = (ui.size().x - 32.).clamp(220., 384.);
        ui.anchor(Anchor::Center).id("room").width(width).gap(10).padding(22).panel(|ui| {
            if room.stage == Stage::Joining {
                ui.heading("Joining the host");
                ui.caption(&room.route);
                if ui.id("cancel").button("Cancel").clicked() || ui.back() {
                    next = Some(Action::Leave);
                }
                return;
            }
            ui.text_align(Align::Center).heading("Play together");
            ui.icon_before(Icon::Right).disabled(!room.other_routes);
            if ui.id("route").button(&room.route).clicked() {
                next = Some(Action::NextRoute);
            }
            if room.shares_address {
                ui.paragraph("Direct paths let other players see your network address.");
            }
            if ui.id("host").primary().icon_before(Icon::Plus).button("Host a room").clicked() {
                next = Some(Action::Host);
            }
            if !room.saves.is_empty() {
                ui.caption("Go on with a saved game:");
                ui.id("saves").max_height(132).gap(6).scroll(|ui| {
                    for (place, one) in room.saves.iter().enumerate() {
                        ui.id(place).disabled(!one.saved.fault.is_empty()).icon_before(Icon::Right);
                        if ui.button(title(one)).clicked() {
                            next = Some(Action::Continue(place));
                        }
                    }
                });
            }
            if ui.id("join").icon_before(Icon::Key).button("Join from clipboard").clicked() {
                next = Some(Action::Join);
            }
            if room.notice.is_empty() {
                ui.caption("Each guest needs a fresh invitation from the host.");
            } else {
                ui.paragraph(&room.notice);
            }
            ui.space(4);
            ui.row(|ui| {
                if ui.id("solo").grow(2).icon_before(Icon::Play).button("Play solo").clicked() {
                    next = Some(Action::Solo);
                }
                if ui.id("quit").grow(1).button("Quit").clicked() {
                    next = Some(Action::Quit);
                }
            });
        });
        return next;
    }

    // Escape or the gamepad's back button moves focus between the game and the room.
    if ui.back() {
        next = Some(Action::Controls);
    }
    if !room.controls {
        ui.no_focus();
    }
    ui.anchor(Anchor::TopRight).id("session").gap(6).align(Align::End).column(|ui| {
        ui.row(|ui| {
            if let Some(id) = room.local {
                ui.label(format!("P{id}   ·   {} / {PLAYERS}", room.players.len()));
            }
            if room.controls && ui.id("back").button("Resume").clicked() {
                next = Some(Action::Controls);
            }
            if room.stage == Stage::Hosting {
                if ui.id("copy").disabled(!room.can_invite).primary().button("Copy invite").clicked() {
                    next = Some(Action::Copy);
                }
                if ui.id("revoke").button("Revoke").clicked() {
                    next = Some(Action::Revoke);
                }
            }
            if ui.id("leave").button("Leave").clicked() {
                next = Some(Action::Leave);
            }
        });
        if let Some(ms) = room.latency_ms {
            let path = if room.relayed { "Relay" } else { "Direct" };
            ui.caption(format!("{path}   ·   {ms} ms"));
        } else if room.stage == Stage::Hosting && !room.can_invite && room.players.len() < PLAYERS {
            ui.max_width(320).caption("Waiting for the network before inviting players.");
        } else if !room.notice.is_empty() {
            ui.max_width(320).caption(&room.notice);
        }
        // Whoever wants it quieter opens the room. Alone the game waits for that, and with others it goes on.
        if room.controls {
            ui.id("sound").width(340).padding(16).panel(|ui| {
                ui.preferences(&[Preference::Volume, Preference::Music, Preference::Interface]);
            });
        }
    });
    next
}

/// `The ridge, 12 min ago`. The level is what the game has saved with `step.save_with`, else it is the name.
fn title(one: &SavedRoom) -> String {
    let level = one.saved.about["level"].as_str().unwrap_or(&one.saved.name);
    let ago = match one.saved.ago / 60. {
        _ if one.saved.when <= 0. => String::new(),
        minutes if minutes < 1. => ", just now".into(),
        minutes if minutes < 60. => format!(", {minutes:.0} min ago"),
        minutes if minutes < 1440. => format!(", {:.0} h ago", minutes / 60.),
        minutes => format!(", {:.0} d ago", minutes / 1440.),
    };
    format!("{level}{}{ago}", if one.solo { " (solo)" } else { "" })
}
